//! The capture lifecycle that `spyglass` (CLI/TUI) and `spyglass-gui` share (M7 S2).
//!
//! [`Capture::start`] does, in this order: start the real-time session with the providers the
//! requested ops need, seed the process table from a Toolhelp snapshot (AFTER the session is live,
//! so anything that started in the gap is still in the queue and overrides the snapshot), then spawn
//! the decode thread that feeds a [`Sink`]. [`Capture::stop`] (or dropping the value) stops the
//! session first and then lets the decode thread drain what is already queued. The session is always
//! stopped by name when a panic starts ([`install_panic_hook`]); sessions left by killed processes are
//! stopped (only those) at the next start and by [`cleanup_stale`].
#![forbid(unsafe_code)]

use etw_core::consumer::{Counters, EventStream};
use etw_core::handles::open_objects;
use etw_core::provider::{
    DNS_CLIENT, FILE_EVENT_IDS_NO_STATUS, KERNEL_FILE, KERNEL_NETWORK, KERNEL_PROCESS,
    KERNEL_REGISTRY, Provider, process_kw,
};
use etw_core::session::{
    EtwStats, SessionConfig, list_session_names, query_session_by_name, stop_session_by_name,
};
use etw_core::trace::{LiveTrace, ShutdownReport};
use etw_core::winutil::{DosDevices, process_alive, snapshot_processes};
use etw_core::{GUID, elevation};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tracer_engine::filter::{PathFilter, ProcFilter, ProcessScope};
use tracer_engine::model::Kind;
use tracer_engine::pipeline::{ScopeUpdates, Sink, Worker, WorkerConfig, WorkerStats, run};
use tracer_engine::state::State;

/// Every Spyglass session is called `Spyglass-Trace-<pid>`: one session per process, so a second
/// instance (the GUI next to the CLI, two CLIs) never mistakes a live session for a stale one. The
/// bare `Spyglass-Trace` is the name older versions used for everything.
pub const SESSION_PREFIX: &str = "Spyglass-Trace";

/// The name of this process' session.
pub fn session_name() -> String {
    format!("{SESSION_PREFIX}-{}", std::process::id())
}

/// `true` if `name` is a Spyglass session whose owner is gone: the legacy fixed name, or
/// `Spyglass-Trace-<pid>` for a PID that no longer exists. Our own session and sessions of live
/// processes are never stale.
pub fn is_stale(name: &str, own_pid: u32, alive: impl Fn(u32) -> bool) -> bool {
    if name == SESSION_PREFIX {
        return true;
    }
    name.strip_prefix(SESSION_PREFIX)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|pid| pid.parse::<u32>().ok())
        .is_some_and(|pid| pid != own_pid && !alive(pid))
}
/// Default queue budget in MB (see `etw_core::queue`).
pub const DEFAULT_QUEUE_MB: usize = 32;
/// Default queue budget with `stacks` (an explicit other budget is kept): the frames make events bigger, and bursts that fit in
/// 32 MB without them peak near 47 MB with them (BENCHMARKS 33). A cap, not an allocation.
const STACKS_QUEUE_MB: usize = 128;

/// What to observe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Proc,
    Image,
    File,
    Reg,
    /// Network metadata (Kernel-Network + DNS-Client).
    Net,
}

/// How Kernel-File is enabled (see CLAUDE.md section 0: FILEIO always comes with an id filter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileFilter {
    #[default]
    Full,
    NoStatus,
    None,
}

/// Providers (with narrowed keyword masks) for the requested ops.
pub fn providers_for(ops: &[OpKind], file_filter: FileFilter) -> Vec<Provider> {
    let has = |k| ops.contains(&k);
    let mut v = Vec::new();
    // Kernel-Process (PROCESS) is always enabled: its Start/Stop events feed the process table
    // that names the process of every file/image event. Image loads only on request.
    let mut proc_kw = process_kw::PROCESS;
    if has(OpKind::Image) {
        proc_kw |= process_kw::IMAGE;
    }
    v.push(Provider {
        keywords: proc_kw,
        ..KERNEL_PROCESS
    });
    if has(OpKind::File) {
        v.push(match file_filter {
            FileFilter::Full => KERNEL_FILE,
            FileFilter::NoStatus => Provider {
                event_ids: FILE_EVENT_IDS_NO_STATUS,
                ..KERNEL_FILE
            },
            FileFilter::None => Provider {
                event_ids: &[],
                ..KERNEL_FILE
            },
        });
    }
    if has(OpKind::Reg) {
        v.push(KERNEL_REGISTRY);
    }
    if has(OpKind::Net) {
        v.push(KERNEL_NETWORK);
        v.push(DNS_CLIENT);
    }
    v
}

#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub ops: Vec<OpKind>,
    pub file_filter: FileFilter,
    /// Process selection (empty = everything).
    pub procs: ProcFilter,
    pub children: bool,
    pub path: PathFilter,
    /// Emit raw TDH dumps instead of normalized events (debug).
    pub raw: bool,
    pub queue_mb: usize,
    pub reg_data: bool,
    /// Compact the process heap once a second (see BENCHMARKS section 10).
    pub heap_compaction: bool,
    /// State learning: decode the name-bearing events of unselected processes to feed the path tables
    /// (never shown). See `tracer_engine::pipeline::Worker::set_learn_all`.
    pub learn_all: bool,
    /// Experiment: flush the ETW buffers every this many milliseconds (`ControlTraceW` FLUSH) so
    /// events arrive sooner than the session's 1 s flush timer. `None` = off.
    pub flush_ms: Option<u64>,
    /// Measure the arrival lag of events (`WorkerStats::lag`); costs a clock read per event.
    pub measure_lag: bool,
    /// Record the call stack of file and registry events (more data per event).
    pub stacks: bool,
    /// Name the keys and files already open (handle snapshot) also when no process is selected.
    /// With a selection it always runs. Without one it costs about 360 ms at start and a name
    /// query usually hangs, keeping a duplicate of another program's handle (BENCHMARKS 33).
    pub rundown: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        CaptureConfig {
            ops: vec![
                OpKind::Proc,
                OpKind::Image,
                OpKind::File,
                OpKind::Reg,
                OpKind::Net,
            ],
            file_filter: FileFilter::Full,
            procs: ProcFilter::default(),
            children: false,
            path: PathFilter::default(),
            raw: false,
            queue_mb: DEFAULT_QUEUE_MB,
            reg_data: false,
            heap_compaction: true,
            learn_all: false,
            flush_ms: None,
            measure_lag: false,
            stacks: false,
            rundown: false,
        }
    }
}

type TuneWorker = Box<dyn FnOnce(&mut Worker, Arc<Counters>) + Send>;

/// Optional extras for measurement and the CLI's diagnostics.
#[derive(Default)]
pub struct Hooks {
    /// Hold the decode thread this long before it reads (`--debug-stall`).
    pub decode_delay: Option<Duration>,
    /// Called on the decode thread with the new worker and the session counters, before it runs
    /// (monitors, attribution).
    pub tune_worker: Option<TuneWorker>,
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error(transparent)]
    Etw(#[from] etw_core::Error),
    #[error("process snapshot failed: {0}")]
    Snapshot(etw_core::Error),
    #[error("could not spawn the decode thread: {0}")]
    Spawn(std::io::Error),
    #[error("the decode thread panicked")]
    DecodePanicked,
    #[error("the capture was already stopped")]
    AlreadyStopped,
}

/// Tables hold this many entries of each kind: naming more would only evict them again.
const RUNDOWN_LIMIT: usize = 50_000;
/// Events queue up while the snapshot runs, so it may not take long.
const RUNDOWN_BUDGET: Duration = Duration::from_secs(2);

fn now_filetime() -> i64 {
    let unix = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |d| (d.as_nanos() / 100) as i64);
    unix + 116_444_736_000_000_000
}

/// Where the time went before events could flow (measured from the call to [`Capture::start`]).
#[derive(Debug, Clone, Copy)]
pub struct StartTimings {
    pub started: Instant,
    pub session_ready: Duration,
    pub snapshot_done: Duration,
    /// Keys and files already open that were named, and when that finished.
    pub named_at_start: usize,
    pub rundown_done: Duration,
    /// Name queries that hung (see `etw_core::handles::OpenObjects::stuck`).
    pub stuck_queries: usize,
}

/// What a finished capture leaves behind.
pub struct StopReport<T> {
    pub shutdown: ShutdownReport,
    pub worker: WorkerStats,
    /// Whatever the sink factory returned next to the sink.
    pub sink_extra: T,
}

/// A running capture. Dropping it stops it.
pub struct Capture<T: Send + 'static = ()> {
    trace: LiveTrace,
    decode: Option<JoinHandle<(WorkerStats, T)>>,
    counters: Arc<Counters>,
    session: String,
    scope: Arc<ScopeUpdates>,
    flusher_stop: Arc<AtomicBool>,
    pub timings: StartTimings,
}

impl<T: Send + 'static> Capture<T> {
    /// Starts the session, seeds the process table and spawns the decode thread. Blocks for a few
    /// tens of milliseconds (a GUI calls it from a background thread). `make_sink` runs ON the decode
    /// thread, so the sink need not be `Send`; whatever it returns next to the sink comes back in
    /// [`StopReport::sink_extra`].
    pub fn start(
        cfg: CaptureConfig,
        hooks: Hooks,
        make_sink: impl FnOnce() -> (Box<dyn Sink>, T) + Send + 'static,
    ) -> Result<Self, CaptureError> {
        let started = Instant::now();
        let mut ops = cfg.ops.clone();
        ops.dedup();
        let mut providers = providers_for(&ops, cfg.file_filter);
        if cfg.stacks {
            // Module loads name the frames, whether or not image events are shown.
            for p in providers
                .iter_mut()
                .filter(|p| p.guid == KERNEL_PROCESS.guid)
            {
                p.keywords |= process_kw::IMAGE;
            }
        }
        // Every enabled provider is forwarded to the decode thread.
        let forward: Vec<GUID> = providers.iter().map(|p| p.guid).collect();
        let queue_mb = if cfg.stacks && cfg.queue_mb == DEFAULT_QUEUE_MB {
            STACKS_QUEUE_MB
        } else {
            cfg.queue_mb
        };
        let stream = EventStream {
            budget_bytes: queue_mb.saturating_mul(1024 * 1024),
            forward,
            exclude_pid: std::process::id(),
        };
        // Sessions of killed processes would keep running forever: stop those (and only those).
        if let Ok(stopped) = recover_stale()
            && !stopped.is_empty()
        {
            tracing::warn!(sessions = ?stopped.iter().map(|s| &s.name).collect::<Vec<_>>(), "stopped leftover sessions of dead processes");
        }
        let name = session_name();
        let mut session_cfg = SessionConfig::new(name.clone());
        if cfg.stacks {
            session_cfg.stack_providers = vec![KERNEL_FILE.guid, KERNEL_REGISTRY.guid];
        }
        let (trace, rx) = LiveTrace::start_streaming(&session_cfg, &providers, &stream)?;
        let session_ready = started.elapsed();
        let counters = trace.counters();

        let mut state = State::new(DosDevices::load()).with_reg_data(cfg.reg_data);
        match elevation::current_user_sid() {
            Ok(sid) => state = state.with_user_sid(sid),
            Err(e) => {
                tracing::warn!(error = %e, "could not read the user SID; HKCU paths will show as HKU")
            }
        }
        // On error `trace` drops here and stops the session.
        state
            .processes
            .seed(snapshot_processes().map_err(CaptureError::Snapshot)?);
        let snapshot_done = started.elapsed();

        // Name what the watched processes already have open. The session is live, so anything that
        // changes from here on is in the queue and overrides what the snapshot says.
        let wanted = (cfg.rundown || !cfg.procs.is_empty()) && !cfg.raw;
        let keys = wanted && ops.contains(&OpKind::Reg);
        let files = wanted && ops.contains(&OpKind::File);
        let (mut named, mut stuck) = (0, 0);
        state.modules.enabled = cfg.stacks;
        if keys || files {
            let mut scope = ProcessScope::new(cfg.procs.clone(), cfg.children);
            scope.seed(&state.processes);
            // A program that is not running yet has nothing open: skip the handle scan.
            if state
                .processes
                .iter()
                .any(|p| scope.selects(p.pid, Some(&p.name)))
            {
                let taken = now_filetime();
                let found = open_objects(
                    |pid| {
                        let name = state.processes.lookup(pid).map(|p| &*p.name);
                        scope.selects(pid, name)
                    },
                    keys,
                    files,
                    RUNDOWN_LIMIT,
                    RUNDOWN_BUDGET,
                );
                (named, stuck) = (found.objects.len(), found.stuck);
                state.seed_open_objects(found.objects, taken);
            }
        }
        let rundown_done = started.elapsed();
        tracing::debug!(
            named,
            stuck,
            ?rundown_done,
            "named objects opened before the trace"
        );
        if stuck > 0 {
            tracing::warn!(
                stuck,
                "name queries hung; their handles stay duplicated until they return"
            );
        }

        let kinds: Vec<Kind> = [
            (OpKind::Proc, Kind::Process),
            (OpKind::Image, Kind::Image),
            (OpKind::File, Kind::File),
            (OpKind::Reg, Kind::Registry),
            (OpKind::Net, Kind::Network),
        ]
        .into_iter()
        .filter(|(op, _)| ops.contains(op))
        .map(|(_, k)| k)
        .collect();
        let worker_cfg = WorkerConfig {
            raw: cfg.raw,
            filter: cfg.procs,
            children: cfg.children,
            path: cfg.path,
            kinds,
        };
        let heap_compaction = cfg.heap_compaction;
        let learn_all = cfg.learn_all;
        let measure_lag = cfg.measure_lag;
        let flusher_stop = Arc::new(AtomicBool::new(false));
        if let Some(ms) = cfg.flush_ms.filter(|ms| *ms > 0) {
            let (stop, session) = (Arc::clone(&flusher_stop), name.clone());
            std::thread::Builder::new()
                .name("spyglass-flush".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(ms));
                        // Only a vanished session ends the loop; a failed call is retried.
                        if matches!(
                            etw_core::session::flush_session_by_name(&session),
                            Ok(false)
                        ) {
                            break;
                        }
                    }
                })
                .map_err(CaptureError::Spawn)?;
        }
        let scope = Arc::new(ScopeUpdates::default());
        let thread_scope = Arc::clone(&scope);
        let thread_counters = Arc::clone(&counters);
        let decode = std::thread::Builder::new()
            .name("spyglass-decode".into())
            .spawn(move || {
                if let Some(d) = hooks.decode_delay {
                    std::thread::sleep(d);
                }
                let mut worker = Worker::new(worker_cfg, state);
                worker.set_heap_compaction(heap_compaction);
                worker.set_learn_all(learn_all);
                if measure_lag {
                    worker.enable_lag();
                }
                worker.set_scope_updates(thread_scope);
                if let Some(tune) = hooks.tune_worker {
                    tune(&mut worker, thread_counters);
                }
                let (mut sink, extra) = make_sink();
                run(&rx, &mut worker, sink.as_mut());
                (worker.stats, extra)
            })
            .map_err(CaptureError::Spawn)?;

        Ok(Capture {
            trace,
            decode: Some(decode),
            counters,
            session: name,
            scope,
            flusher_stop,
            timings: StartTimings {
                started,
                session_ready,
                snapshot_done,
                named_at_start: named,
                stuck_queries: stuck,
                rundown_done,
            },
        })
    }

    /// The ETW session this capture runs (`Spyglass-Trace-<pid>`).
    pub fn session_name(&self) -> &str {
        &self.session
    }

    /// Changes which processes are captured, without restarting anything: the session keeps
    /// running and the decode thread applies the new selection between two events, so no event
    /// is missed in a gap. Events of a process that was not selected before are seen from now on.
    pub fn set_procs(&self, procs: ProcFilter, children: bool) {
        self.scope.set(procs, children);
    }

    /// ETW-side and queue counters of the running session (cheap, lock-free).
    pub fn counters(&self) -> Arc<Counters> {
        Arc::clone(&self.counters)
    }

    /// The session ended without our asking (someone ran `logman stop`).
    pub fn session_ended(&self) -> bool {
        self.trace.is_finished()
    }

    /// The decode thread is gone (it panicked, or the queue closed).
    pub fn decode_ended(&self) -> bool {
        self.decode.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stops the session, then waits for the decode thread to drain what is queued.
    pub fn stop(&mut self) -> Result<StopReport<T>, CaptureError> {
        let handle = self.decode.take().ok_or(CaptureError::AlreadyStopped)?;
        self.flusher_stop.store(true, Ordering::Relaxed);
        // The session must stop even if joining fails; `trace` also stops it on drop.
        let shutdown = self.trace.shutdown();
        let joined = handle.join();
        let shutdown = shutdown?;
        let (worker, sink_extra) = joined.map_err(|_| CaptureError::DecodePanicked)?;
        Ok(StopReport {
            shutdown,
            worker,
            sink_extra,
        })
    }
}

impl<T: Send + 'static> Drop for Capture<T> {
    fn drop(&mut self) {
        if self.decode.is_some() {
            let _ = self.stop();
        }
    }
}

/// Stops the session by name before the default hook prints a panic message (unwinding then also
/// runs `Drop`; stopping twice is harmless). A panic on the consumer thread is caught by the
/// callback's backstop and must not kill the session.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() != Some("etw-consumer") {
            let _ = stop_session_by_name(&session_name());
        }
        previous(info);
    }));
}

/// A leftover session that was stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedSession {
    pub name: String,
    /// ETW counters at the moment it was stopped.
    pub stats: EtwStats,
}

/// What [`cleanup_stale`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CleanupReport {
    pub stopped: Vec<StoppedSession>,
    /// Spyglass sessions of processes that are still running: left alone.
    pub left_running: Vec<String>,
}

/// Stops the sessions left behind by killed Spyglass processes (the legacy fixed name, or
/// `Spyglass-Trace-<pid>` with a PID that no longer exists) and reports what it did. Sessions of
/// live processes (another CLI, the GUI) are never touched. Needs the rights to control ETW
/// sessions: without them the error is `AccessDenied`.
pub fn cleanup_stale() -> Result<CleanupReport, etw_core::Error> {
    let own = std::process::id();
    let mut report = CleanupReport::default();
    for name in list_session_names()? {
        if !name.starts_with(SESSION_PREFIX) {
            continue;
        }
        if is_stale(&name, own, process_alive) {
            let stats = query_session_by_name(&name)?.unwrap_or_default();
            stop_session_by_name(&name)?;
            report.stopped.push(StoppedSession { name, stats });
        } else if name != session_name() {
            report.left_running.push(name);
        }
    }
    Ok(report)
}

/// [`cleanup_stale`] for startup: a failure only means nothing was recovered.
pub fn recover_stale() -> Result<Vec<StoppedSession>, etw_core::Error> {
    cleanup_stale().map(|r| r.stopped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ops_enable_every_provider() {
        let p = providers_for(&CaptureConfig::default().ops, FileFilter::Full);
        let names: Vec<_> = p.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                KERNEL_PROCESS.name,
                KERNEL_FILE.name,
                KERNEL_REGISTRY.name,
                KERNEL_NETWORK.name,
                DNS_CLIENT.name
            ]
        );
    }

    #[test]
    fn process_provider_is_always_on_for_the_process_table() {
        let p = providers_for(&[OpKind::Proc], FileFilter::Full);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].keywords, process_kw::PROCESS);
        // `-o file` alone still needs process starts to name the processes of file events.
        let p = providers_for(&[OpKind::File], FileFilter::Full);
        assert_eq!(p[0].name, KERNEL_PROCESS.name);
        assert_eq!(
            p[0].keywords,
            process_kw::PROCESS,
            "no image loads unless requested"
        );
        assert_eq!(p.len(), 2);
        let p = providers_for(&[OpKind::Image], FileFilter::Full);
        assert_eq!(p[0].keywords, process_kw::PROCESS | process_kw::IMAGE);
        let p = providers_for(&[OpKind::Proc, OpKind::Image], FileFilter::Full);
        assert_eq!(p[0].keywords, process_kw::PROCESS | process_kw::IMAGE);
    }

    #[test]
    fn file_provider_filters_ids_and_status_is_optional() {
        let file_of = |f| {
            providers_for(&[OpKind::File], f)
                .into_iter()
                .find(|p| p.guid == KERNEL_FILE.guid)
                .unwrap()
        };
        let with = file_of(FileFilter::Full);
        assert!(with.event_ids.contains(&24) && with.event_ids.contains(&14));
        let without = file_of(FileFilter::NoStatus);
        assert!(!without.event_ids.contains(&24) && without.event_ids.contains(&14));
        assert!(file_of(FileFilter::None).event_ids.is_empty());
    }

    #[test]
    fn registry_provider_only_when_reg_is_requested() {
        let names = |ops: &[OpKind]| -> Vec<&'static str> {
            providers_for(ops, FileFilter::Full)
                .iter()
                .map(|p| p.name)
                .collect()
        };
        assert!(!names(&[OpKind::Proc]).contains(&KERNEL_REGISTRY.name));
        assert!(!names(&[OpKind::File]).contains(&KERNEL_REGISTRY.name));
        assert!(names(&[OpKind::Reg]).contains(&KERNEL_REGISTRY.name));
        assert!(!names(&[OpKind::Reg]).contains(&KERNEL_FILE.name));
        assert!(
            names(&[OpKind::Reg]).contains(&KERNEL_PROCESS.name),
            "process names always available"
        );
    }

    #[test]
    fn only_dead_spyglass_sessions_are_stale() {
        let alive = |pid: u32| pid == 100;
        assert!(
            is_stale("Spyglass-Trace", 1, alive),
            "the legacy fixed name"
        );
        assert!(is_stale("Spyglass-Trace-200", 1, alive), "dead pid");
        assert!(!is_stale("Spyglass-Trace-100", 1, alive), "live pid");
        assert!(
            !is_stale("Spyglass-Trace-1", 1, |_| false),
            "our own session"
        );
        assert!(!is_stale("Spyglass-Trace-abc", 1, alive), "not a pid");
        assert!(!is_stale("Spyglass-TraceX-200", 1, alive));
        assert!(
            !is_stale("Spyglass-M3-raw-200", 1, alive),
            "test sessions are not ours to stop"
        );
        assert!(!is_stale("NT Kernel Logger", 1, alive));
        assert_eq!(
            session_name(),
            format!("Spyglass-Trace-{}", std::process::id())
        );
    }

    fn null_sink() -> (Box<dyn Sink>, ()) {
        struct Null;
        impl Sink for Null {
            fn emit(&mut self, _: tracer_engine::pipeline::Output) {}
            fn idle(&mut self) {}
        }
        (Box::new(Null), ())
    }

    /// Needs an elevated shell: `cargo test -p tracer-capture -- --ignored`.
    #[test]
    #[ignore]
    fn cleanup_leaves_live_sessions_alone_and_stops_dead_ones() {
        // Our own live session is not touched by cleanup.
        let mut cap: Capture =
            Capture::start(CaptureConfig::default(), Hooks::default(), null_sink).unwrap();
        let r = cleanup_stale().unwrap();
        assert!(r.stopped.is_empty(), "{r:?}");
        assert!(query_session_by_name(cap.session_name()).unwrap().is_some());
        cap.stop().unwrap();
        // A session named after a PID that does not exist is stale.
        let dead = format!("{SESSION_PREFIX}-4294967290");
        let _t = etw_core::trace::LiveTrace::start(&SessionConfig::new(dead.clone()), &[]).unwrap();
        let r = cleanup_stale().unwrap();
        assert_eq!(r.stopped.len(), 1);
        assert_eq!(r.stopped[0].name, dead);
        assert!(cleanup_stale().unwrap().stopped.is_empty());
    }

    /// Needs an elevated shell: `cargo test -p tracer-capture -- --ignored`.
    /// Two copies of cmd.exe under different names keep reading a file; the selection switches
    /// from one to the other while ONE session keeps running (same name, never restarted).
    #[test]
    #[ignore]
    fn the_selection_changes_on_a_running_capture_without_a_restart() {
        use std::collections::BTreeSet;
        use std::process::Command;
        use std::sync::Mutex;
        use tracer_engine::pipeline::Output;

        struct Seen(Arc<Mutex<Vec<(Instant, String)>>>);
        impl Sink for Seen {
            fn emit(&mut self, out: Output) {
                if let Output::Event(e) = out
                    && e.kind == Kind::File
                    && let Some(p) = e.process
                {
                    self.0.lock().unwrap().push((Instant::now(), p));
                }
            }
            fn idle(&mut self) {}
        }

        let dir = std::env::temp_dir().join(format!("spyglass-scope-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cmd =
            std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
        // Started through PowerShell with a hidden console, which is how a normal program runs
        // (a child that inherits the test harness' handles produced no file events here).
        let spawn = |name: &str| {
            let exe = dir.join(name);
            std::fs::copy(&cmd, &exe).unwrap();
            Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!(
                        "Start-Process '{}' -ArgumentList '/c for /l %i in (1,1,200000) do @type %windir%\\win.ini >nul' -WindowStyle Hidden",
                        exe.display()
                    ),
                ])
                .status()
                .unwrap();
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let mut cap: Capture = Capture::start(
            CaptureConfig {
                ops: vec![OpKind::File],
                procs: ProcFilter::new(&["spyglass-scope-a.exe"]),
                ..CaptureConfig::default()
            },
            Hooks::default(),
            move || (Box::new(Seen(sink)), ()),
        )
        .unwrap();
        let session = cap.session_name().to_owned();
        spawn("spyglass-scope-a.exe");
        spawn("spyglass-scope-b.exe");

        std::thread::sleep(Duration::from_secs(4));
        let switched = Instant::now();
        cap.set_procs(ProcFilter::new(&["spyglass-scope-b.exe"]), false);
        std::thread::sleep(Duration::from_secs(5));
        let still_running = !cap.session_ended() && !cap.decode_ended();
        let same_session = query_session_by_name(&session).unwrap().is_some();
        let _ = cap.stop();
        for name in ["spyglass-scope-a.exe", "spyglass-scope-b.exe"] {
            let _ = Command::new("taskkill").args(["/F", "/IM", name]).output();
        }
        let _ = std::fs::remove_dir_all(&dir);

        let seen = seen.lock().unwrap();
        let mut names: std::collections::BTreeMap<String, usize> = Default::default();
        for (_, p) in seen.iter() {
            *names.entry(p.clone()).or_default() += 1;
        }
        let mut top: Vec<_> = names.into_iter().collect();
        top.sort_by_key(|x| std::cmp::Reverse(x.1));
        eprintln!(
            "events seen: {}; cmd-like: {:?}",
            seen.len(),
            top.iter()
                .filter(|(n, _)| {
                    let n = n.to_lowercase();
                    n.contains("cmd") || n.contains("spy") || n.contains("scope")
                })
                .collect::<Vec<_>>()
        );
        let before: BTreeSet<_> = seen
            .iter()
            .filter(|(t, _)| *t < switched)
            .map(|(_, p)| p.to_lowercase())
            .collect();
        // ETW delivers about a second late: judge events well after the switch.
        let after: BTreeSet<_> = seen
            .iter()
            .filter(|(t, _)| *t > switched + Duration::from_secs(2))
            .map(|(_, p)| p.to_lowercase())
            .collect();
        assert!(still_running && same_session, "one session kept running");
        assert_eq!(
            before,
            BTreeSet::from(["spyglass-scope-a.exe".to_owned()]),
            "{before:?}"
        );
        assert_eq!(
            after,
            BTreeSet::from(["spyglass-scope-b.exe".to_owned()]),
            "{after:?}"
        );
    }
}
