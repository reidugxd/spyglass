//! Everything that is not drawing: the shared view state, the capture (real or synthetic) running on
//! background threads, the targets, filters, budget and export. The UI thread only reads and asks.
//!
//! Repaint policy: nothing repaints continuously. A frame is requested (1) by input, which egui
//! handles itself, (2) when events reached the view state, at most once per 16.7 ms (60 fps cap,
//! spaced from the START of the previous frame, whatever caused it), once per second while paused,
//! (3) when a background step finishes, and (4) by the window itself for the thermal strip's 250 ms
//! steps and the recording timer while there is something to show.

use crate::bench::Bench;
use crate::synth::{DISCORD, Gen, STEAM};
use etw_core::winutil::ProcessEntry;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tracer_capture::{Capture, CaptureConfig, Hooks};
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::{Kind, SCHEMA_VERSION};
use tracer_view::heat::LaneSpec;
use tracer_view::{Shared, ViewConfig, ViewSink, ViewState, edit_filter_async, lock, shared};

/// Smallest gap between the starts of two data-driven frames (60 fps).
const FRAME_GAP: Duration = Duration::from_micros(16_667);
/// While paused the view is frozen: only the status bar's counters move.
const PAUSED_GAP: Duration = Duration::from_secs(1);
/// FILETIME ticks per second.
const TICKS_PER_SEC: i64 = 10_000_000;

/// The current time as a FILETIME (100 ns ticks since 1601, UTC).
pub fn now_filetime() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_nanos() / 100) as i64)
        + 116_444_736_000_000_000
}

/// Turns "new data is available" notifications from any thread into at most one frame request per
/// 16.7 ms (60 fps). It only ever issues immediate `request_repaint()` calls, from one pacer thread
/// that sleeps on a condition variable while nothing happens: mixing in delayed requests made egui
/// draw some frames twice.
pub struct Repainter {
    ctx: OnceLock<eframe::egui::Context>,
    base: Instant,
    /// Start of the latest frame, in microseconds since `base`.
    last_frame_us: AtomicU64,
    paused: AtomicBool,
    dirty: Mutex<bool>,
    wake: Condvar,
}

impl Repainter {
    fn new() -> Self {
        Repainter {
            ctx: OnceLock::new(),
            base: Instant::now(),
            last_frame_us: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            dirty: Mutex::new(false),
            wake: Condvar::new(),
        }
    }

    /// Starts the pacer thread.
    fn spawn_pacer(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("repaint-pacer".into())
            .spawn(move || {
                loop {
                    {
                        let mut d = me.dirty.lock().unwrap_or_else(|e| e.into_inner());
                        while !*d {
                            d = me.wake.wait(d).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                    let Some(ctx) = me.ctx.get() else {
                        // The window is not there yet: stay dirty, ask again shortly.
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    };
                    let gap = if me.paused.load(Relaxed) {
                        PAUSED_GAP
                    } else {
                        FRAME_GAP
                    };
                    let since = Duration::from_micros(
                        (me.base.elapsed().as_micros() as u64)
                            .saturating_sub(me.last_frame_us.load(Relaxed)),
                    );
                    if since < gap {
                        std::thread::sleep(gap - since);
                    }
                    // Cleared after the wait, so everything that arrived meanwhile is one frame.
                    *me.dirty.lock().unwrap_or_else(|e| e.into_inner()) = false;
                    // A short delay, not `request_repaint()`: eframe honours an immediate request
                    // once for the request and once more for the frame it caused (two frames 0.7 ms
                    // apart); a delayed one gives exactly one.
                    ctx.request_repaint_after(Duration::from_millis(1));
                }
            });
    }

    pub fn set_ctx(&self, ctx: eframe::egui::Context) {
        let _ = self.ctx.set(ctx);
        self.request();
    }

    pub fn ctx(&self) -> Option<&eframe::egui::Context> {
        self.ctx.get()
    }

    pub fn set_paused(&self, p: bool) {
        self.paused.store(p, Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Relaxed)
    }

    /// The UI calls this at the start of every frame.
    pub fn frame_started(&self) {
        self.last_frame_us
            .store(self.base.elapsed().as_micros() as u64, Relaxed);
    }

    /// New data is available (callable from any thread, cheap): a frame will follow, no sooner than
    /// the gap after the previous one started.
    pub fn request(&self) {
        *self.dirty.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_one();
    }
}

/// What the capture side tells the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    /// Session and process snapshot are being set up in the background.
    Starting,
    /// Waiting for the UAC prompt of the elevated relaunch.
    WaitingForUac,
    Running,
    Failed(String),
    DeclinedUac,
    Stopped,
    Synthetic(u64),
    Preloading {
        done: usize,
        total: usize,
    },
}

/// Counters refreshed once a second.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveStats {
    pub drops: u64,
    pub etw_lost: u64,
}

/// Called by whoever pushes events (the decode thread, the synthetic feed).
pub struct Notifier {
    repaint: Arc<Repainter>,
    bench: Option<Arc<Bench>>,
    first: AtomicBool,
}

impl Notifier {
    pub fn call(&self) {
        if !self.first.swap(true, Relaxed)
            && let Some(b) = &self.bench
        {
            b.milestone("first_event", "");
        }
        self.repaint.request();
    }
}

pub struct Settings {
    pub store_bytes: usize,
    pub capture: CaptureConfig,
    pub targets: Vec<String>,
    pub demo: bool,
}

pub struct Engine {
    pub shared: Shared,
    pub repaint: Arc<Repainter>,
    pub bench: Option<Arc<Bench>>,
    pub elevated: bool,
    pub demo: bool,
    pub phase: Mutex<Phase>,
    pub stats: Mutex<LiveStats>,
    pub targets: Mutex<Vec<String>>,
    /// Set while events are being recorded (real capture) or fed (synthetic).
    pub recording_since: Mutex<Option<Instant>>,
    pub store_mb: AtomicUsize,
    /// The strip has heat in view (set by the window each frame): the clock steps it.
    pub strip_active: AtomicBool,
    /// A one-line result of the last export (or its error).
    pub notice: Mutex<String>,
    /// The running processes, loaded for the picker.
    pub processes: Mutex<Option<Vec<ProcessEntry>>>,
    user_query: Mutex<String>,
    notifier: Arc<Notifier>,
    capture: Mutex<Option<Capture<()>>>,
    capture_cfg: Mutex<CaptureConfig>,
    stop_feed: Arc<AtomicBool>,
    /// Bumped for every session watcher, so an old watcher stops when a newer one exists.
    watch_gen: std::sync::atomic::AtomicU64,
}

impl Engine {
    pub fn new(settings: Settings, bench: Option<Arc<Bench>>) -> Arc<Self> {
        let shared = shared(ViewState::new(ViewConfig {
            store_bytes: settings.store_bytes,
            ..ViewConfig::default()
        }));
        let repaint = Arc::new(Repainter::new());
        repaint.spawn_pacer();
        let mut capture = settings.capture;
        capture.procs = ProcFilter::new(&settings.targets);
        let engine = Arc::new(Engine {
            shared,
            notifier: Arc::new(Notifier {
                repaint: Arc::clone(&repaint),
                bench: bench.clone(),
                first: AtomicBool::new(false),
            }),
            repaint,
            bench,
            elevated: etw_core::elevation::is_elevated().unwrap_or(false),
            demo: settings.demo,
            phase: Mutex::new(Phase::Idle),
            stats: Mutex::new(LiveStats::default()),
            targets: Mutex::new(settings.targets.clone()),
            recording_since: Mutex::new(None),
            store_mb: AtomicUsize::new(settings.store_bytes / (1024 * 1024)),
            strip_active: AtomicBool::new(false),
            notice: Mutex::new(String::new()),
            processes: Mutex::new(None),
            user_query: Mutex::new(String::new()),
            capture: Mutex::new(None),
            capture_cfg: Mutex::new(capture),
            stop_feed: Arc::new(AtomicBool::new(false)),
            watch_gen: std::sync::atomic::AtomicU64::new(0),
        });
        engine.apply_targets(&settings.targets);
        // Paging I/O (the memory manager moving pages) is noise by default; the filter row can show it.
        lock(&engine.shared).edit_filter(|f| f.show_paging = false);
        engine
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().map(|p| p.clone()).unwrap_or(Phase::Idle)
    }

    fn set_phase(&self, p: Phase) {
        if let Ok(mut g) = self.phase.lock() {
            *g = p;
        }
        self.repaint.request();
    }

    fn set_recording(&self, on: bool) {
        if let Ok(mut r) = self.recording_since.lock() {
            *r = if on { r.or(Some(Instant::now())) } else { None };
        }
    }

    pub fn recording_for(&self) -> Option<Duration> {
        self.recording_since
            .lock()
            .ok()
            .and_then(|r| r.map(|t| t.elapsed()))
    }

    // ---- targets, filters, budget --------------------------------------------------------

    fn full_query(&self) -> String {
        let mut q: Vec<String> = self
            .targets
            .lock()
            .map(|t| {
                t.iter()
                    .map(|t| tracer_view::filter::proc_term(t))
                    .collect()
            })
            .unwrap_or_default();
        if let Ok(u) = self.user_query.lock() {
            q.push(u.clone());
        }
        q.join(" ")
    }

    fn refilter(&self) {
        let q = self.full_query();
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(&self.shared, |f| f.set_query(&q), move || repaint.request());
    }

    /// Sets the lanes of the thermal strip and the view filter for `targets`.
    fn apply_targets(&self, targets: &[String]) {
        let lanes: Vec<LaneSpec> = if targets.is_empty() {
            vec![LaneSpec::all("All processes")]
        } else {
            targets.iter().map(|t| LaneSpec::target(t)).collect()
        };
        lock(&self.shared).set_lanes(lanes, now_filetime());
        self.refilter();
    }

    /// Changes the monitored targets (process names or PIDs). A running capture keeps running: the
    /// decode thread switches to the new selection between two events, so there is no gap. Files and
    /// keys a newly added target opened BEFORE this moment are unresolved, as for any process that
    /// started before the trace.
    pub fn set_targets(self: &Arc<Self>, targets: Vec<String>) {
        if let Ok(mut t) = self.targets.lock() {
            if *t == targets {
                return;
            }
            t.clone_from(&targets);
        }
        let children = self.capture_cfg.lock().is_ok_and(|mut c| {
            c.procs = ProcFilter::new(&targets);
            c.children
        });
        self.apply_targets(&targets);
        if let Ok(g) = self.capture.lock()
            && let Some(c) = g.as_ref()
        {
            c.set_procs(ProcFilter::new(&targets), children);
        }
    }

    /// The text of the "Path contains" box (the filter query syntax is accepted).
    pub fn set_query(&self, text: &str) {
        if let Ok(mut u) = self.user_query.lock() {
            if *u == text {
                return;
            }
            *u = text.to_owned();
        }
        self.refilter();
    }

    /// Applies any edit to the view filter (rules, time range) off the UI thread.
    pub fn edit_filter(&self, f: impl FnOnce(&mut tracer_view::ViewFilter)) {
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(&self.shared, f, move || repaint.request());
    }

    /// Also watch the descendants of the targets.
    pub fn children(&self) -> bool {
        self.capture_cfg.lock().is_ok_and(|c| c.children)
    }

    pub fn set_children(&self, on: bool) {
        let targets = self.targets.lock().map(|t| t.clone()).unwrap_or_default();
        if let Ok(mut c) = self.capture_cfg.lock() {
            c.children = on;
        }
        if let Ok(g) = self.capture.lock()
            && let Some(c) = g.as_ref()
        {
            c.set_procs(ProcFilter::new(&targets), on);
        }
    }

    pub fn toggle_kind(&self, kind: Kind) {
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(
            &self.shared,
            |f| f.kinds.toggle(kind),
            move || repaint.request(),
        );
    }

    pub fn set_failures_only(&self, on: bool) {
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(
            &self.shared,
            |f| f.failures_only = on,
            move || repaint.request(),
        );
    }

    pub fn set_hide_unresolved(&self, on: bool) {
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(
            &self.shared,
            |f| f.hide_unresolved = on,
            move || repaint.request(),
        );
    }

    pub fn set_show_paging(&self, on: bool) {
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(
            &self.shared,
            |f| f.show_paging = on,
            move || repaint.request(),
        );
    }

    /// How much of the newest strip may still be incomplete: ETW delivers in batches about a second
    /// apart, so with a real capture running the last second and a half is drawn as "pending".
    /// Synthetic feeds stamp events with the moment they are made and have no such delay.
    pub fn strip_pending_secs(&self) -> f32 {
        if self.phase() == Phase::Running {
            1.5
        } else {
            0.0
        }
    }

    pub fn set_show_ok_open_key(&self, on: bool) {
        let repaint = Arc::clone(&self.repaint);
        edit_filter_async(
            &self.shared,
            |f| f.show_ok_open_key = on,
            move || repaint.request(),
        );
    }

    /// The store budget in MB (a user setting; the oldest events go at once if it shrinks).
    pub fn set_store_mb(&self, mb: usize) {
        self.store_mb.store(mb, Relaxed);
        lock(&self.shared).set_store_budget(mb * 1024 * 1024);
        self.repaint.request();
    }

    // ---- capture -------------------------------------------------------------------------

    /// Starts the real capture on a background thread (the window never waits for it).
    pub fn start_capture(self: &Arc<Self>) {
        if matches!(self.phase(), Phase::Starting | Phase::Running) {
            return;
        }
        self.set_phase(Phase::Starting);
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("capture-start".into())
            .spawn(move || {
                let (shared, notifier) = (Arc::clone(&me.shared), Arc::clone(&me.notifier));
                let cfg = me.capture_cfg.lock().map(|c| c.clone()).unwrap_or_default();
                let cfg_children = cfg.children;
                let result = Capture::start(cfg, Hooks::default(), move || {
                    let n = Arc::clone(&notifier);
                    let sink = ViewSink::with_notify(shared, Arc::new(move || n.call()));
                    (Box::new(sink), ())
                });
                match result {
                    Ok(c) => {
                        if let Some(b) = &me.bench {
                            b.milestone(
                                "capture_ready",
                                &format!(
                                    "\"session_ms\":{:.1},\"snapshot_ms\":{:.1}",
                                    c.timings.session_ready.as_secs_f64() * 1000.0,
                                    c.timings.snapshot_done.as_secs_f64() * 1000.0
                                ),
                            );
                        }
                        // Events can carry a time a little before this moment: count from the call.
                        let began =
                            now_filetime() - (c.timings.started.elapsed().as_nanos() / 100) as i64;
                        lock(&me.shared).mark_recording(began);
                        // The targets may have changed while the session was being set up. Publish the
                        // capture first, under its lock, THEN read the targets: a `set_targets` either
                        // ran before (we read its result) or sees the capture and forwards its change.
                        if let Ok(mut g) = me.capture.lock() {
                            let current = me.targets.lock().map(|t| t.clone()).unwrap_or_default();
                            c.set_procs(ProcFilter::new(&current), cfg_children);
                            *g = Some(c);
                        }
                        me.set_recording(true);
                        me.set_phase(Phase::Running);
                        me.watch_for_external_stop();
                    }
                    Err(tracer_capture::CaptureError::Etw(etw_core::Error::AccessDenied {
                        ..
                    })) => me.set_phase(Phase::Failed(
                        "Capturing needs administrator rights.".to_owned(),
                    )),
                    Err(e) => me.set_phase(Phase::Failed(e.to_string())),
                }
            });
    }

    /// A session that ends without our asking (someone ran `logman stop`: the ETW-blinding attack)
    /// raises a high alert. Our own stop takes the capture out first, so it never trips this.
    fn watch_for_external_stop(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let mine = self.watch_gen.fetch_add(1, Relaxed) + 1;
        let _ = std::thread::Builder::new()
            .name("session-watch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    if me.watch_gen.load(Relaxed) != mine {
                        return;
                    }
                    let ended = match me.capture.lock() {
                        Ok(g) => match g.as_ref() {
                            None => return,
                            Some(c) => c.session_ended(),
                        },
                        Err(_) => return,
                    };
                    if ended {
                        lock(&me.shared).insights.external_stop(now_filetime());
                        me.set_phase(Phase::Failed(
                            "The recording session was stopped by another program.".to_owned(),
                        ));
                        me.notifier.call();
                        return;
                    }
                }
            });
    }

    /// Stops the real capture. `wait` blocks until the session is stopped (used on exit).
    pub fn stop_capture(self: &Arc<Self>, wait: bool) {
        let taken = self.capture.lock().ok().and_then(|mut g| g.take());
        let Some(mut c) = taken else { return };
        let me = Arc::clone(self);
        let mut job = move || {
            let _ = c.stop();
            lock(&me.shared).mark_stopped(now_filetime());
            me.set_recording(false);
            if me.phase() == Phase::Running {
                me.set_phase(Phase::Stopped);
            }
        };
        if wait {
            job();
        } else {
            let _ = std::thread::Builder::new()
                .name("capture-stop".into())
                .spawn(job);
        }
    }

    /// Relaunches this program elevated (the shell shows the UAC prompt) with `--autostart`;
    /// closes this window once the elevated one is on its way.
    pub fn relaunch_elevated(self: &Arc<Self>) {
        self.relaunch_elevated_with(Vec::new());
    }

    /// Same, with extra flags for the new window (the wizard's state).
    pub fn relaunch_elevated_with(self: &Arc<Self>, extra: Vec<String>) {
        self.set_phase(Phase::WaitingForUac);
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("uac".into())
            .spawn(move || {
                let exe = std::env::current_exe().unwrap_or_default();
                let targets = me.targets.lock().map(|t| t.clone()).unwrap_or_default();
                let args = elevated_args(std::env::args().skip(1).collect(), targets, extra);
                match etw_core::elevation::relaunch_elevated(&exe, &args) {
                    Ok(etw_core::elevation::Relaunch::Started) => {
                        if let Some(ctx) = me.repaint.ctx() {
                            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
                        }
                    }
                    Ok(etw_core::elevation::Relaunch::Declined) => me.set_phase(Phase::DeclinedUac),
                    Err(e) => {
                        me.set_phase(Phase::Failed(format!("Could not restart elevated: {e}")))
                    }
                }
            });
    }

    /// Loads the running processes for the picker (background).
    pub fn load_processes(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("processes".into())
            .spawn(move || {
                let mut list = etw_core::winutil::snapshot_processes().unwrap_or_default();
                list.sort_by_key(|p| (p.name.to_ascii_lowercase(), p.pid));
                if let Ok(mut g) = me.processes.lock() {
                    *g = Some(list);
                }
                me.repaint.request();
            });
    }

    // ---- export --------------------------------------------------------------------------

    /// Writes the filtered view (`filtered`) or every stored event to `path` as JSONL, in the CLI's
    /// schema, on a background thread; `notice` reports the result.
    pub fn export(self: &Arc<Self>, filtered: bool, path: PathBuf) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("export".into())
            .spawn(move || {
                let job = lock(&me.shared).export_job(filtered);
                let header = format!(
                    "{{\"schema_version\":{SCHEMA_VERSION},\"tool\":\"spyglass\",\"version\":\"{}\"}}",
                    env!("CARGO_PKG_VERSION")
                );
                let result = std::fs::File::create(&path).and_then(|f| {
                    let mut w = std::io::BufWriter::new(f);
                    job.write_jsonl(&mut w, &header, &AtomicBool::new(false))
                });
                if let Ok(mut n) = me.notice.lock() {
                    *n = match result {
                        Ok(count) => format!("Exported {count} events to {}", path.display()),
                        Err(e) => format!("Export failed: {e}"),
                    };
                }
                me.repaint.request();
            });
    }

    // ---- synthetic and demo feeds --------------------------------------------------------

    /// Fills the store with `preload` synthetic events spread over the last minute, in the
    /// background, then (if `eps > 0`) keeps feeding `eps` events per second at the current time.
    pub fn start_synthetic(self: &Arc<Self>, preload: usize, eps: u64) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("synthetic".into())
            .spawn(move || {
                let mut g = Gen::new(0x5EED);
                let mut done = 0;
                let mut last_note = Instant::now();
                let t_end = now_filetime();
                let span = 60 * TICKS_PER_SEC;
                lock(&me.shared).mark_recording(if preload > 0 { t_end - span } else { t_end });
                while done < preload && !me.stop_feed.load(Relaxed) {
                    let n = (preload - done).min(4096);
                    let batch: Vec<_> = (0..n)
                        .map(|i| {
                            let ts = t_end - span + ((done + i) as i64 * span) / preload as i64;
                            g.next_event_at(ts)
                        })
                        .collect();
                    lock(&me.shared).push_batch(batch);
                    done += n;
                    if last_note.elapsed() > Duration::from_millis(100) || done == preload {
                        last_note = Instant::now();
                        if done < preload {
                            me.set_phase(Phase::Preloading {
                                done,
                                total: preload,
                            });
                        }
                        me.notifier.call();
                    }
                }
                if preload > 0
                    && let Some(b) = &me.bench
                {
                    b.milestone("preload_done", &format!("\"events\":{preload}"));
                }
                if eps == 0 {
                    me.set_phase(Phase::Idle);
                    return;
                }
                me.set_recording(true);
                me.set_phase(Phase::Synthetic(eps));
                let start = Instant::now();
                let mut produced = 0u64;
                while !me.stop_feed.load(Relaxed) {
                    let due = (start.elapsed().as_secs_f64() * eps as f64) as u64;
                    let n = due.saturating_sub(produced).min(eps);
                    if n > 0 {
                        let now = now_filetime();
                        let batch: Vec<_> = (0..n)
                            .map(|i| {
                                g.next_event_at(now - 100_000 + (i as i64 * 100_000) / n as i64)
                            })
                            .collect();
                        lock(&me.shared).push_batch(batch);
                        produced += n;
                        if let Some(b) = &me.bench {
                            b.events(n);
                        }
                        me.notifier.call();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
    }

    /// A screenshot-ready scenario: the last minute is already there (a long burst on the first
    /// target, a shorter one on the second) and the feed goes on with a new burst every 40 s.
    pub fn start_demo(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("demo".into())
            .spawn(move || {
                let mut g = Gen::new(0xDE30);
                // History: 240 cells of 250 ms ending now.
                let t_end = now_filetime();
                lock(&me.shared).mark_recording(t_end - 60 * TICKS_PER_SEC);
                let cell = 2_500_000i64;
                let mut batch = Vec::new();
                for b in 0..240i64 {
                    let t = -60.0 + (b as f64 + 0.5) * 0.25;
                    for (p, n) in demo_counts(t) {
                        for i in 0..n {
                            let ts = t_end - (240 - b) * cell + (i as i64 * cell) / n.max(1) as i64;
                            let p = if p == usize::MAX {
                                g.other_process()
                            } else {
                                p
                            };
                            batch.push(g.event_at(ts, p));
                        }
                    }
                    if batch.len() > 4096 {
                        lock(&me.shared).push_batch(std::mem::take(&mut batch));
                    }
                }
                lock(&me.shared)
                    .insights
                    .digest_start(t_end - 60 * TICKS_PER_SEC, &[]);
                batch.extend(demo_network_events(t_end));
                lock(&me.shared)
                    .insights
                    .set_consent_history(demo_consent(t_end));
                lock(&me.shared).push_batch(batch);
                me.set_recording(true);
                me.set_phase(Phase::Synthetic(0));
                me.notifier.call();
                // Live: every 20 ms the events the profile says happened in that slice.
                let start = Instant::now();
                let mut carry = [0.0f64; 3];
                let mut last_t = 0.0f64;
                while !me.stop_feed.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                    let t = start.elapsed().as_secs_f64();
                    let dt = t - last_t;
                    last_t = t;
                    let now = now_filetime();
                    let mut batch = Vec::new();
                    for (k, (p, rate)) in demo_rates(t).into_iter().enumerate() {
                        carry[k] += rate * dt;
                        let n = carry[k] as usize;
                        carry[k] -= n as f64;
                        for i in 0..n {
                            let ts = now - 200_000 + (i as i64 * 200_000) / n.max(1) as i64;
                            let p = if p == usize::MAX {
                                g.other_process()
                            } else {
                                p
                            };
                            batch.push(g.event_at(ts, p));
                        }
                    }
                    if !batch.is_empty() {
                        if let Some(b) = &me.bench {
                            b.events(batch.len() as u64);
                        }
                        lock(&me.shared).push_batch(batch);
                        me.notifier.call();
                    }
                }
            });
    }

    /// The once-a-second work: closes the events/s sample and refreshes the counters. Asks for a
    /// frame only when something visible changed.
    pub fn spawn_ticker(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("ticker".into())
            .spawn(move || {
                let mut last_gen = 0;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let generation = {
                        let mut g = lock(&me.shared);
                        g.tick();
                        if let Some(b) = &me.bench {
                            b.set_store_bytes(g.stats().store_bytes);
                        }
                        g.generation()
                    };
                    let mut changed = generation != last_gen;
                    last_gen = generation;
                    // The recording timer shows seconds.
                    changed |= me.recording_for().is_some() && !me.repaint.is_paused();
                    if let Ok(g) = me.capture.lock()
                        && let Some(c) = g.as_ref()
                    {
                        let new = LiveStats {
                            drops: c.counters().snapshot().channel_drops,
                            etw_lost: etw_core::session::query_session_by_name(c.session_name())
                                .ok()
                                .flatten()
                                .map_or(0, |e| u64::from(e.events_lost)),
                        };
                        if let Ok(mut s) = me.stats.lock() {
                            changed |= (s.drops, s.etw_lost) != (new.drops, new.etw_lost);
                            s.drops = new.drops;
                            s.etw_lost = new.etw_lost;
                            if let Some(b) = &me.bench {
                                b.set_losses(new.drops, new.etw_lost);
                            }
                        }
                    }
                    if changed {
                        me.repaint.request();
                    }
                }
            });
    }

    /// Steps the thermal strip: one frame at each 250 ms boundary while it has heat in view and the
    /// view is not paused. Idle, it only checks twice a second. (Asking for these frames from inside
    /// `ui()` made egui draw each frame twice, so the window never does.)
    pub fn spawn_strip_clock(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("strip-clock".into())
            .spawn(move || {
                loop {
                    if me.strip_active.load(Relaxed) && !me.repaint.is_paused() {
                        std::thread::sleep(
                            crate::strip::Strip::next_step(now_filetime())
                                + Duration::from_millis(1),
                        );
                        if me.strip_active.load(Relaxed) && !me.repaint.is_paused() {
                            me.repaint.request();
                        }
                    } else {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            });
    }

    /// Stops everything (window closed). Blocks until the ETW session is stopped.
    pub fn shutdown(self: &Arc<Self>) {
        let first = !self.stop_feed.swap(true, Relaxed);
        self.stop_capture(true);
        if first && let Some(b) = &self.bench {
            b.finish();
        }
    }
}

/// Events per second of the demo for the two targets and "everything else" at `t` seconds from
/// the moment the demo started (negative = the minute that is already on the strip).
fn demo_rates(t: f64) -> [(usize, f64); 3] {
    let burst = |centre: f64, width: f64, peak: f64| peak * (-((t - centre) / width).powi(2)).exp();
    // History bursts, then a new pair every 40 s.
    let mut discord = 150.0 * (1.0 + 0.3 * (t * 0.9).sin())
        + burst(-33.0, 4.5, 7_000.0)
        + burst(-48.0, 1.5, 1_400.0);
    let mut steam = 55.0 * (1.0 + 0.4 * (t * 0.6).cos()) + burst(-12.0, 2.5, 2_800.0);
    for k in 0..1000 {
        let c = 14.0 + 40.0 * f64::from(k);
        if c > t + 12.0 {
            break;
        }
        if k % 2 == 0 {
            steam += burst(c, 2.5, 2_800.0);
            discord += burst(c + 20.0, 4.0, 6_000.0);
        } else {
            discord += burst(c, 4.0, 6_000.0);
            steam += burst(c + 20.0, 2.5, 2_800.0);
        }
    }
    [(DISCORD, discord), (STEAM, steam), (usize::MAX, 40.0)]
}

/// [`demo_rates`] as event counts of one 250 ms cell.
fn demo_counts(t: f64) -> [(usize, usize); 3] {
    let r = demo_rates(t);
    [
        (r[0].0, (r[0].1 * 0.25) as usize),
        (r[1].0, (r[1].1 * 0.25) as usize),
        (r[2].0, (r[2].1 * 0.25) as usize),
    ]
}

/// A few made-up connections for the demo (the Internet and Alerts views have something to show).
/// Fake names and documentation-range addresses only.
fn demo_network_events(t_end: i64) -> Vec<tracer_engine::model::Event> {
    use serde_json::{Map, json};
    use tracer_engine::model::{Event, Kind, Op};
    let hosts = [
        (
            "Discord.exe",
            "gateway.example.com",
            "203.0.113.10",
            "US",
            "Example Cloud",
            40_000u64,
            900_000u64,
        ),
        (
            "Discord.exe",
            "cdn.example.net",
            "203.0.113.22",
            "DE",
            "Example CDN",
            12_000,
            4_800_000,
        ),
        (
            "Discord.exe",
            "media.example.org",
            "198.51.100.7",
            "RO",
            "Example Telecom",
            3_000,
            250_000,
        ),
        (
            "Updater.exe",
            "updates.example.com",
            "198.51.100.40",
            "NL",
            "Example Hosting",
            2_000,
            31_000_000,
        ),
    ];
    let mut out = Vec::new();
    for (k, (proc_name, domain, ip, country, org, up, down)) in hosts.into_iter().enumerate() {
        let ts = t_end - (50 - 9 * k as i64) * TICKS_PER_SEC;
        for (op, bytes) in [(Op::Connect, 0), (Op::Send, up), (Op::Recv, down)] {
            let mut detail = Map::new();
            detail.insert("remote_ip".into(), json!(ip));
            detail.insert("remote_port".into(), json!(443));
            detail.insert("domain".into(), json!(domain));
            detail.insert("country".into(), json!(country));
            detail.insert("org".into(), json!(org));
            if bytes > 0 {
                detail.insert("bytes".into(), json!(bytes));
            }
            out.push(Event {
                ts: ts + 1_000_000,
                pid: 4000 + k as u32,
                tid: 0,
                process: Some(proc_name.to_owned()),
                kind: Kind::Network,
                op,
                path: Some(format!("{domain}:443")),
                detail,
                unresolved: false,
            });
        }
    }
    // A made-up LIVE microphone use: a start written during the session.
    {
        let mut detail = Map::new();
        detail.insert("value".into(), json!("LastUsedTimeStart"));
        out.push(Event {
            ts: t_end - 3 * TICKS_PER_SEC,
            pid: 900,
            tid: 0,
            process: Some("svchost.exe".into()),
            kind: Kind::Registry,
            op: Op::SetValue,
            path: Some("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged\\C:#Apps#VoiceChat.exe".into()),
            detail,
            unresolved: false,
        });
    }
    // Two made-up rule hits for the Alerts view.
    for (k, (proc_name, path, value)) in [
        (
            "Updater.exe",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            "UpdaterService",
        ),
        (
            "tweak-tool.exe",
            "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Exclusions\\Paths",
            "C:\\Tools",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut detail = Map::new();
        detail.insert("value".into(), json!(value));
        out.push(Event {
            ts: t_end - (20 - 5 * k as i64) * TICKS_PER_SEC,
            pid: 5000 + k as u32,
            tid: 0,
            process: Some(proc_name.to_owned()),
            kind: Kind::Registry,
            op: Op::SetValue,
            path: Some(path.to_owned()),
            detail,
            unresolved: false,
        });
    }
    out
}

/// Made-up Windows camera/microphone history for the demo (fake app names).
fn demo_consent(t_end: i64) -> Vec<tracer_engine::consent::Recent> {
    use tracer_engine::consent::{Device, Recent};
    let t = t_end as u64;
    let min = 600_000_000u64;
    vec![
        Recent {
            device: Device::Microphone,
            app: "VoiceChat.exe".into(),
            subkey: "C:#Apps#VoiceChat.exe".into(),
            start: t - 3 * min,
            stop: 0,
        },
        Recent {
            device: Device::Camera,
            app: "Microsoft.WindowsCamera".into(),
            subkey: "Microsoft.WindowsCamera_8wekyb3d8bbwe".into(),
            start: t - 600 * min,
            stop: t - 590 * min,
        },
        Recent {
            device: Device::Location,
            app: "Maps.exe".into(),
            subkey: "C:#Apps#Maps.exe".into(),
            start: t - 3000 * min,
            stop: t - 2990 * min,
        },
    ]
}

/// The command line of the elevated window: the current one, `--autostart`, the targets chosen in
/// the window and `extra` (a repeated flag wins over the old one, so nothing is duplicated).
fn elevated_args(mut args: Vec<String>, targets: Vec<String>, extra: Vec<String>) -> Vec<String> {
    if !args.iter().any(|a| a == "--autostart") {
        args.push("--autostart".to_owned());
    }
    // What the window shows now wins over what it was started with.
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-p" || args[i] == "--proc" {
            args.drain(i..(i + 2).min(args.len()));
        } else if args[i].starts_with("--proc=")
            || (args[i].starts_with("-p") && !args[i].starts_with("--"))
        {
            args.remove(i);
        } else {
            i += 1;
        }
    }
    for t in targets {
        args.push("--proc".to_owned());
        args.push(t);
    }
    if let Some(flag) = extra.first()
        && let Some(i) = args.iter().position(|a| a == flag)
    {
        args.drain(i..(i + 2).min(args.len()));
    }
    args.extend(extra);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_has_a_visible_burst_in_the_history() {
        let cells: Vec<_> = (0..240)
            .map(|b| demo_counts(-60.0 + (b as f64 + 0.5) * 0.25))
            .collect();
        let discord_peak = cells.iter().map(|c| c[0].1).max().unwrap();
        let discord_quiet = cells.iter().map(|c| c[0].1).min().unwrap();
        // A peak of about 7000/s is 1750 events per cell, the quiet level a few tens.
        assert!(
            discord_peak > 1_500 && discord_quiet < 60,
            "{discord_peak} {discord_quiet}"
        );
        let steam_peak = cells.iter().map(|c| c[1].1).max().unwrap();
        assert!(steam_peak > 500, "{steam_peak}");
        // The burst sits in the middle of the minute, not at its edge.
        let at = cells.iter().position(|c| c[0].1 == discord_peak).unwrap();
        assert!((60..110).contains(&at), "{at}");
    }

    #[test]
    fn the_filetime_clock_is_sane() {
        let a = now_filetime();
        assert!(a > 133_000_000_000_000_000, "{a}");
        assert!(now_filetime() >= a);
    }
}

#[cfg(test)]
mod relaunch_tests {
    use super::elevated_args;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn elevated_window_keeps_targets_and_the_wizard_once() {
        let first = elevated_args(v(&[]), v(&["a.exe"]), v(&["--resume-check", "120"]));
        assert_eq!(
            first,
            v(&["--autostart", "--proc", "a.exe", "--resume-check", "120"])
        );
        assert_eq!(
            elevated_args(
                v(&["--proc=old", "-p", "x", "-pz.exe"]),
                v(&["b.exe"]),
                Vec::new()
            ),
            v(&["--autostart", "--proc", "b.exe"])
        );
        let again = elevated_args(first, v(&["a.exe"]), v(&["--resume-check", "30"]));
        assert_eq!(
            again,
            v(&["--autostart", "--proc", "a.exe", "--resume-check", "30"])
        );
    }
}
