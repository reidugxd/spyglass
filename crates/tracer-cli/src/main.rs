mod heap;
mod memlog;
mod output;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use etw_core::consumer::EventStream;
use etw_core::provider::{
    FILE_EVENT_IDS_NO_STATUS, KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY, Provider, process_kw,
};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::time::filetime_to_rfc3339;
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use etw_core::{GUID, console, elevation};
use output::{Format, StdoutSink, Style};
use std::fs::File;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tracer_engine::filter::{PathFilter, ProcFilter};
use tracer_engine::model::Kind;
use tracer_engine::pipeline::{Sink, Worker, WorkerConfig, WorkerStats, run};
use tracer_engine::state::State;
use tracer_view::{Status, ViewConfig, ViewSink, ViewState, shared};

const SESSION_NAME: &str = "Spyglass-Trace";
/// Default queue budget in MB (see `etw_core::queue`).
const DEFAULT_QUEUE_MB: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OpKind {
    Proc,
    Image,
    File,
    #[value(alias = "registry")]
    Reg,
}

/// 1..=4096 MB: 0 would drop every event and a huge budget defeats the point of a budget.
fn parse_queue_mb(s: &str) -> Result<usize, String> {
    let mb: usize = s
        .parse()
        .map_err(|_| format!("'{s}' is not a number of MB"))?;
    if (1..=4096).contains(&mb) {
        Ok(mb)
    } else {
        Err("the queue budget must be between 1 and 4096 MB".into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FileFilter {
    Full,
    NoStatus,
    None,
}

/// Spyglass: a driverless ETW system tracer for Windows: processes, images, files and registry.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// Only this process (name, case-insensitive, or PID). Repeatable.
    #[arg(short = 'p', long = "proc", value_name = "NAME|PID")]
    procs: Vec<String>,

    /// Also include the child processes (and their descendants) of the processes selected with -p.
    #[arg(long)]
    children: bool,

    /// Only events whose path contains this text (case-insensitive); registry paths are the
    /// normalized HKLM\\... / HKCU\\... ones.
    #[arg(long, value_name = "SUBSTR")]
    path: Option<String>,

    /// Which providers to trace; a provider is enabled in the ETW session only if its op is listed
    /// (Kernel-Process is always on: its Start events name the processes of file/registry events).
    #[arg(short, long, value_delimiter = ',', default_values = ["proc", "image", "file", "reg"])]
    ops: Vec<OpKind>,

    /// JSONL output (default when stdout is not a terminal).
    #[arg(long)]
    json: bool,

    /// Debug: dump every received event with its decoded TDH properties.
    #[arg(long)]
    raw: bool,

    /// Write JSONL to this file instead of standard output.
    #[arg(long, value_name = "FILE")]
    output: Option<PathBuf>,

    /// Pretty output only: also show events that are hidden by default (successful OpenKey).
    /// JSON output is always complete.
    #[arg(long)]
    all: bool,

    /// Live terminal view (ratatui): colored stream, top processes/paths, events/s sparkline,
    /// pause/scroll, inline filter box. Press ? inside for the keys. Needs a terminal.
    #[arg(long, conflicts_with_all = ["json", "raw", "output"])]
    tui: bool,

    /// Measurement aid: feed the same `ViewSink` as `--tui` and read the view state like a
    /// renderer would (a snapshot at 30 Hz, a tick per second), without a terminal. Output is
    /// discarded; use with `--stats`.
    #[arg(long, hide = true, conflicts_with_all = ["tui", "json", "raw", "output"])]
    debug_view_sink: bool,

    /// Measurement aid: byte budget of the TUI's event store, in MB.
    #[arg(long, hide = true, default_value_t = 32, value_name = "MB")]
    tui_store: usize,

    /// Stop automatically after this many seconds.
    #[arg(short, long, value_name = "SECS")]
    duration: Option<u64>,

    /// Print event counts and loss/decode counters at exit.
    #[arg(long)]
    stats: bool,

    /// Measurement aid: byte budget of the queue between the ETW callback and the decode thread,
    /// in MB of copied events in flight (beyond it events are dropped and counted).
    #[arg(long, hide = true, default_value_t = DEFAULT_QUEUE_MB, value_name = "MB", value_parser = parse_queue_mb)]
    channel_capacity: usize,

    /// Measurement aid: the decode thread sleeps this many seconds before it takes its first
    /// event, so real ETW traffic fills the queue up to its byte budget (the burst gate).
    #[arg(long, hide = true, value_name = "SECS")]
    debug_stall: Option<u64>,

    /// Measurement aid: stop gracefully (stats printed) as soon as this file exists. The benchmark
    /// scripts use it instead of injecting Ctrl+C into a hidden console.
    #[arg(long, hide = true, value_name = "FILE")]
    stop_file: Option<PathBuf>,

    /// Measurement aid: write one JSON line per second to FILE (working set, private bytes, heap,
    /// queue, container sizes, events/s per provider, the busiest processes). See memlog.rs.
    #[arg(long, hide = true, value_name = "FILE")]
    mem_log: Option<PathBuf>,

    /// Measurement aid: do not compact the process heap once a second (on by default: the allocator
    /// otherwise keeps the memory of event bursts committed, 8-11 MB in the M5.1 measurements).
    #[arg(long, hide = true)]
    no_heap_compact: bool,

    /// Hidden: decode registry value data. The kernel supplies no value data on this Windows build,
    /// so using it only prints a warning (the decoder is kept for builds that do supply data).
    /// Data would be opt-in anyway: traces and screen recordings can leak secrets.
    #[arg(long, hide = true)]
    reg_data: bool,

    /// Measurement aid for the Kernel-File event-id filter: `full` (default), `no-status`
    /// (without OperationEnd: creates are reported with `status: null` after a timeout) or
    /// `none` (FILEIO with no id filter at all: floods, only for comparison).
    #[arg(long, hide = true, value_enum, default_value = "full")]
    file_filter: FileFilter,

    /// Debug: panic right after the session starts, to verify cleanup on panic.
    #[arg(long, hide = true)]
    debug_panic: bool,
}

/// Signals the console handler that cleanup is over, on every exit path.
struct CleanupGuard;

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        console::signal_cleanup_done();
    }
}

fn main() -> ExitCode {
    match run_cli() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("spyglass: error: {e:#}");
            ExitCode::from(1)
        }
    }
}

/// Providers (with narrowed keyword masks) for the requested ops.
fn providers_for(ops: &[OpKind], file_filter: FileFilter) -> Vec<Provider> {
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
    v
}

fn run_cli() -> Result<ExitCode> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let t_main = Instant::now();

    if !elevation::is_elevated()? {
        eprintln!(
            "Spyglass needs an elevated (Administrator) terminal to start kernel ETW providers"
        );
        return Ok(ExitCode::from(2));
    }

    console::install_ctrl_handler()?;

    // Panic hook: stop the session by name before the default hook prints the message.
    // (Unwinding then also runs Drop; stopping twice is harmless.) A panic on the consumer
    // thread is caught by the callback's backstop and must not kill the session.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() != Some("etw-consumer") {
            let _ = stop_session_by_name(SESSION_NAME);
        }
        previous(info);
    }));

    if cli.reg_data {
        eprintln!("spyglass: warning: registry value data is not provided by this Windows build");
    }
    let mut ops = cli.ops.clone();
    ops.dedup();
    let providers = providers_for(&ops, cli.file_filter);
    // Every enabled provider is forwarded to the decode thread.
    let forward: Vec<GUID> = providers.iter().map(|p| p.guid).collect();

    // Open the output file BEFORE the session starts so a bad path fails fast (exit 1) and no
    // session has to be torn down for it.
    let out_file = match &cli.output {
        Some(path) => Some(
            File::create(path)
                .with_context(|| format!("cannot create the output file {}", path.display()))?,
        ),
        None => None,
    };

    let mem_log_file = match &cli.mem_log {
        Some(path) => Some(
            File::create(path)
                .with_context(|| format!("cannot create the --mem-log file {}", path.display()))?,
        ),
        None => None,
    };

    let _cleanup = CleanupGuard; // declared before `trace` so it drops after it
    let cfg = SessionConfig::new(SESSION_NAME);
    let stream = EventStream {
        budget_bytes: cli.channel_capacity.saturating_mul(1024 * 1024),
        forward,
        exclude_pid: std::process::id(),
    };
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &providers, &stream)?;
    let mem_log =
        mem_log_file.map(|f| memlog::MemLog::new(f, trace.counters(), cli.output.clone()));
    let started = Instant::now();
    let session_ready = started.duration_since(t_main);
    eprintln!("spyglass: session '{SESSION_NAME}' running (Ctrl+C to stop)");

    if cli.debug_panic {
        panic!("--debug-panic: forced panic to verify session cleanup");
    }

    // Seed the process table AFTER the session is live: anything that started in the gap is
    // still in the channel and overrides the snapshot.
    let mut state = State::new(DosDevices::load()).with_reg_data(cli.reg_data);
    match elevation::current_user_sid() {
        Ok(sid) => state = state.with_user_sid(sid),
        Err(e) => {
            tracing::warn!(error = %e, "could not read the user SID; HKCU paths will show as HKU")
        }
    }
    state
        .processes
        .seed(snapshot_processes().context("process snapshot")?);

    let stdout_is_tty = std::io::stdout().is_terminal();
    if cli.tui && !stdout_is_tty {
        anyhow::bail!("--tui needs a terminal on standard output (use --json for pipes)");
    }
    let view = (cli.tui || cli.debug_view_sink).then(|| {
        shared(ViewState::new(ViewConfig {
            store_bytes: cli.tui_store.saturating_mul(1024 * 1024),
            ..ViewConfig::default()
        }))
    });
    let queue_gauge = Arc::new(AtomicUsize::new(0));
    let snapshot_done = t_main.elapsed();
    let format = if cli.json || cli.output.is_some() || !stdout_is_tty {
        Format::Json
    } else {
        Format::Pretty
    };
    let style = Style {
        color: stdout_is_tty && cli.output.is_none(),
        width: if stdout_is_tty && cli.output.is_none() {
            terminal_size::terminal_size().map(|(w, _)| usize::from(w.0))
        } else {
            None
        },
        all: cli.all,
    };
    let mut kinds = Vec::new();
    for (op, kind) in [
        (OpKind::Proc, Kind::Process),
        (OpKind::Image, Kind::Image),
        (OpKind::File, Kind::File),
        (OpKind::Reg, Kind::Registry),
    ] {
        if ops.contains(&op) {
            kinds.push(kind);
        }
    }
    let worker_cfg = WorkerConfig {
        raw: cli.raw,
        filter: ProcFilter::new(&cli.procs),
        children: cli.children,
        path: PathFilter::new(cli.path.as_deref()),
        kinds,
    };
    let raw = cli.raw;
    let want_stats = cli.stats;
    let heap_compact = !cli.no_heap_compact;
    let stall = cli.debug_stall.map(std::time::Duration::from_secs);
    let view_for_decode = view.clone();
    let gauge = Arc::clone(&queue_gauge);
    let tui_mode = cli.tui || cli.debug_view_sink;
    let decode = std::thread::Builder::new()
        .name("spyglass-decode".into())
        .spawn(move || -> (WorkerStats, u64, bool) {
            if let Some(d) = stall {
                std::thread::sleep(d);
            }
            let mut worker = Worker::new(worker_cfg, state);
            worker.set_heap_compaction(heap_compact);
            match mem_log {
                Some(mut log) => worker.set_monitor(move |t| {
                    gauge.store(t.queue_bytes, Ordering::Relaxed);
                    log.log(t);
                }),
                None if tui_mode => {
                    worker.set_monitor(move |t| {
                        gauge.store(t.queue_bytes, Ordering::Relaxed);
                    });
                    if want_stats {
                        worker.enable_attribution();
                    }
                }
                // --stats names the busiest second: that needs the per-event attribution.
                None if want_stats => worker.enable_attribution(),
                None => {}
            }
            let (mut sink, hidden, failed): (Box<dyn Sink>, Arc<AtomicU64>, Arc<AtomicBool>) =
                match view_for_decode {
                    Some(v) => (Box::new(ViewSink::new(v)), Arc::default(), Arc::default()),
                    None => make_sink(out_file, format, style, raw),
                };
            run(&rx, &mut worker, sink.as_mut());
            (
                worker.stats,
                hidden.load(Ordering::Relaxed),
                failed.load(Ordering::Relaxed),
            )
        })
        .context("spawning the decode thread")?;

    let deadline = cli.duration.map(|s| started + Duration::from_secs(s));
    if let Some(shared_view) = view.as_ref().filter(|_| cli.tui) {
        let counters = trace.counters();
        let gauge = Arc::clone(&queue_gauge);
        let budget = cli.channel_capacity.saturating_mul(1024 * 1024);
        let status = move || Status {
            session: SESSION_NAME.to_owned(),
            drops: counters.snapshot().channel_drops,
            etw_lost: etw_core::session::query_session_by_name(SESSION_NAME)
                .ok()
                .flatten()
                .map_or(0, |e| u64::from(e.events_lost)),
            queue_bytes: gauge.load(Ordering::Relaxed),
            queue_budget: budget,
            ram_mb: etw_core::winutil::memory_info()
                .map_or(0.0, |m| m.working_set as f64 / (1024.0 * 1024.0)),
        };
        let result = tracer_tui::run(shared_view, status, || {
            !console::shutdown_requested()
                && deadline.is_none_or(|d| Instant::now() < d)
                && !cli.stop_file.as_deref().is_some_and(|f| f.exists())
                && !decode.is_finished()
                && !trace.is_finished()
        });
        // The terminal is restored by now, so these messages are readable.
        result.context("the terminal UI failed")?;
        if decode.is_finished() {
            anyhow::bail!("the decode thread stopped unexpectedly (see the panic message above)");
        }
        if trace.is_finished() {
            anyhow::bail!(
                "the ETW session '{SESSION_NAME}' was stopped by another process (a second spyglass or `logman stop`?)"
            );
        }
    } else {
        let mut last_tick = Instant::now();
        while !console::shutdown_requested()
            && deadline.is_none_or(|d| Instant::now() < d)
            && !cli.stop_file.as_deref().is_some_and(|f| f.exists())
        {
            if let Some(v) = &view {
                // What a renderer does: one snapshot per frame, one tick per second.
                let mut g = tracer_view::lock(v);
                if last_tick.elapsed() >= Duration::from_secs(1) {
                    g.tick();
                    last_tick = Instant::now();
                }
                std::hint::black_box(g.snapshot(50));
            }
            if decode.is_finished() {
                anyhow::bail!(
                    "the decode thread stopped unexpectedly (see the panic message above)"
                );
            }
            if trace.is_finished() {
                anyhow::bail!(
                    "the ETW session '{SESSION_NAME}' was stopped by another process (a second spyglass or `logman stop`?)"
                );
            }
            std::thread::sleep(Duration::from_millis(if view.is_some() { 33 } else { 25 }));
        }
    }

    // Stop the session, then let the decode thread drain what is already queued: the channel
    // disconnects when the consumer releases the callback context.
    let report = trace.shutdown()?;
    let (worker_stats, hidden, output_failed) = decode
        .join()
        .map_err(|_| anyhow::anyhow!("the decode thread panicked"))?;
    let elapsed = started.elapsed().as_secs_f64();

    if cli.stats {
        let first_event = worker_stats
            .first_event_at
            .map(|t| t.duration_since(t_main));
        eprintln!(
            "startup (from main): session_ready={:.1} ms snapshot_done={:.1} ms first_event={}",
            session_ready.as_secs_f64() * 1000.0,
            snapshot_done.as_secs_f64() * 1000.0,
            first_event.map_or("none".to_owned(), |d| format!(
                "{:.1} ms",
                d.as_secs_f64() * 1000.0
            ))
        );
        print_stats(&report.counts, report.etw, &worker_stats, hidden, elapsed);
    }
    if output_failed {
        // The error itself was printed when it happened; the data written is incomplete.
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// The output sink (stdout or the `--output` file) and the counter of events it hid.
fn make_sink(
    file: Option<File>,
    format: Format,
    style: Style,
    raw: bool,
) -> (Box<dyn Sink>, Arc<AtomicU64>, Arc<AtomicBool>) {
    match file {
        Some(f) => {
            let s = StdoutSink::new(f, Format::Json, Style::default(), raw);
            let (hidden, failed) = (s.hidden_counter(), s.failed_flag());
            (Box::new(s), hidden, failed)
        }
        None => {
            let s = StdoutSink::stdout(format, style, raw);
            let (hidden, failed) = (s.hidden_counter(), s.failed_flag());
            (Box::new(s), hidden, failed)
        }
    }
}

fn print_stats(
    c: &etw_core::consumer::CounterSnapshot,
    etw: Option<etw_core::session::EtwStats>,
    w: &WorkerStats,
    hidden: u64,
    elapsed: f64,
) {
    let total = c.total();
    eprintln!("--- stats ({elapsed:.1} s) ---");
    eprintln!("Kernel-Process  {:>10}", c.process);
    eprintln!("Kernel-File     {:>10}", c.file);
    eprintln!("Kernel-Registry {:>10}", c.registry);
    eprintln!("other           {:>10}", c.other);
    eprintln!(
        "total           {:>10}  ({:.0} events/s)",
        total,
        total as f64 / elapsed.max(f64::EPSILON)
    );
    match etw {
        Some(e) => eprintln!(
            "ETW lost: events={} realtime_buffers={} log_buffers={}",
            e.events_lost, e.realtime_buffers_lost, e.log_buffers_lost
        ),
        None => eprintln!("ETW lost: n/a (session was already stopped)"),
    }
    eprintln!(
        "channel: forwarded={} dropped={} self-excluded={} peak_queue={} peak_queue_mb={:.1}",
        c.forwarded,
        c.channel_drops,
        c.excluded_self,
        w.peak_queue,
        w.peak_queue_bytes as f64 / (1024.0 * 1024.0)
    );
    eprintln!(
        "decode: received={} skipped_prefilter={} fast_closes={} decoded={} no_schema={} errors={} undecoded_trailing={} emitted={} filtered_out={} hidden_by_default={} busy={:.2}s ({:.2} us/event)",
        w.received,
        w.skipped_prefilter,
        w.fast_closes,
        w.decoded,
        w.no_schema,
        w.decode_errors,
        w.trailing_bytes_events,
        w.emitted,
        w.filtered_out,
        hidden,
        w.busy_ns as f64 / 1e9,
        w.busy_us_per_event()
    );
    eprintln!(
        "file: op_end_skipped={} objects: added={} closed={} forgotten={} | tables: objects={} (peak {}) keys={} tombstones={} pending={} interned={} evictions={}",
        w.op_end_skipped,
        w.tables.added,
        w.tables.closed,
        w.tables.forgotten,
        w.tables.objects,
        w.tables.peak_objects,
        w.tables.keys,
        w.tables.tombstones,
        w.tables.pending,
        w.tables.interned,
        w.tables.evictions
    );
    let k = &w.tables.key_stats;
    eprintln!(
        "filekey: lookups={} by_object={} by_key_fallback={} unresolved_with_key={} unresolved_no_key={} | fallback_age(inserts since learned) <1k={} <4k={} <16k={} >=16k={} | key_inserts: name_create={} learn={} rename={} | name_delete: hit={} miss={}",
        k.lookups,
        k.by_object,
        k.by_key,
        k.unresolved_with_key,
        k.unresolved_no_key,
        k.fallback_age[0],
        k.fallback_age[1],
        k.fallback_age[2],
        k.fallback_age[3],
        k.inserts_name_create,
        k.inserts_learn,
        k.inserts_rename,
        k.name_delete_hit,
        k.name_delete_miss
    );
    eprintln!(
        "registry keys: added={} closed={} | tables: keys={} (peak {}) tombstones={} interned={} evictions={}",
        w.keys.added,
        w.keys.closed,
        w.keys.keys,
        w.keys.peak_keys,
        w.keys.tombstones,
        w.keys.interned,
        w.keys.evictions
    );
    eprintln!(
        "schema cache: hits={} misses={} failures={}",
        w.schema_cache.hits, w.schema_cache.misses, w.schema_cache.failures
    );
    for (k, n) in &w.failures_by_event {
        eprintln!("  decode failure: {k} x{n}");
    }
    eprintln!(
        "drops by provider: process={} file={} registry={} other={}",
        c.drops[0], c.drops[1], c.drops[2], c.drops[3]
    );
    const MB: f64 = 1024.0 * 1024.0;
    if !w.containers.is_empty() {
        let total: usize = w.containers.iter().map(|c| c.est_bytes).sum();
        eprintln!(
            "containers at exit (len/cap, ESTIMATED bytes; a container never gives capacity back): total ~{:.1} MB",
            total as f64 / MB
        );
        for c in &w.containers {
            eprintln!(
                "  {:<22} len={:<8} cap={:<8} ~{:.2} MB",
                c.name,
                c.len,
                c.cap,
                c.est_bytes as f64 / MB
            );
        }
    }
    if let Some(b) = &w.busiest {
        eprintln!(
            "busiest second (events received, by event time): {} total={} process={} file={} registry={} other={} distinct_pids={}",
            filetime_to_rfc3339(b.start_ticks()),
            b.total,
            b.by_provider[0],
            b.by_provider[1],
            b.by_provider[2],
            b.by_provider[3],
            b.distinct_pids
        );
        for p in &b.top {
            eprintln!(
                "  pid {} {} process={} file={} registry={} other={}",
                p.pid,
                p.name.as_deref().unwrap_or("?"),
                p.by_provider[0],
                p.by_provider[1],
                p.by_provider[2],
                p.by_provider[3]
            );
        }
    }
    if let Some(m) = etw_core::winutil::memory_info() {
        eprintln!(
            "memory: working_set={:.1} MB peak_working_set={:.1} MB private={:.1} MB (this process, at exit)",
            m.working_set as f64 / MB,
            m.peak_working_set as f64 / MB,
            m.private_bytes as f64 / MB
        );
    }
    eprintln!(
        "heap compaction: runs={} total={:.1} ms longest={:.2} ms",
        w.heap_compactions,
        w.heap_compact_ns as f64 / 1e6,
        w.heap_compact_max_ns as f64 / 1e6
    );
    if let Some(h) = etw_core::winutil::process_heap_info() {
        eprintln!(
            "process heap (OS view): allocated={:.1} MB committed={:.1} MB reserved={:.1} MB",
            h.allocated as f64 / MB,
            h.committed as f64 / MB,
            h.reserved as f64 / MB
        );
    }
    if let Some(h) = heap::heap_stats() {
        eprintln!(
            "heap (counting allocator): live={:.1} MB peak={:.1} MB allocations={}",
            h.live as f64 / MB,
            h.peak as f64 / MB,
            h.allocs
        );
    }
    eprintln!(
        "callback panics caught: {}",
        etw_core::consumer::callback_panics()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ops_enable_all_three_providers() {
        let cli = Cli::parse_from(["spyglass"]);
        let p = providers_for(&cli.ops, FileFilter::Full);
        let names: Vec<_> = p.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [KERNEL_PROCESS.name, KERNEL_FILE.name, KERNEL_REGISTRY.name]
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
    fn reg_data_is_opt_in_and_hidden() {
        use clap::CommandFactory;
        assert!(!Cli::parse_from(["spyglass"]).reg_data);
        assert!(Cli::parse_from(["spyglass", "--reg-data"]).reg_data);
        let cmd = Cli::command();
        let arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "reg_data")
            .unwrap();
        assert!(arg.is_hide_set(), "--reg-data must not appear in --help");
    }

    #[test]
    fn flags_parse() {
        let cli = Cli::parse_from([
            "spyglass",
            "-p",
            "notepad.exe",
            "--proc",
            "1234",
            "-o",
            "proc,image",
            "--json",
            "--raw",
            "-d",
            "5",
        ]);
        assert_eq!(cli.procs, ["notepad.exe", "1234"]);
        assert_eq!(cli.ops, [OpKind::Proc, OpKind::Image]);
        assert!(cli.json && cli.raw);
        assert_eq!(cli.duration, Some(5));
    }

    #[test]
    fn stop_file_is_hidden_and_parses() {
        use clap::CommandFactory;
        let cli = Cli::parse_from(["spyglass", "--stop-file", "x.flag"]);
        assert_eq!(
            cli.stop_file.as_deref(),
            Some(std::path::Path::new("x.flag"))
        );
        let cmd = Cli::command();
        assert!(
            cmd.get_arguments()
                .find(|a| a.get_id() == "stop_file")
                .unwrap()
                .is_hide_set()
        );
    }

    #[test]
    fn queue_budget_is_range_checked() {
        assert!(Cli::try_parse_from(["spyglass", "--channel-capacity", "0"]).is_err());
        assert!(Cli::try_parse_from(["spyglass", "--channel-capacity", "4097"]).is_err());
        assert!(Cli::try_parse_from(["spyglass", "--channel-capacity", "abc"]).is_err());
        assert_eq!(
            Cli::parse_from(["spyglass", "--channel-capacity", "1"]).channel_capacity,
            1
        );
        assert_eq!(
            Cli::parse_from(["spyglass", "--channel-capacity", "4096"]).channel_capacity,
            4096
        );
    }

    #[test]
    fn m4_flags_parse() {
        let cli = Cli::parse_from([
            "spyglass",
            "-p",
            "cmd.exe",
            "--children",
            "--path",
            "Discord",
            "--output",
            "out.jsonl",
            "--all",
        ]);
        assert!(cli.children && cli.all);
        assert_eq!(cli.path.as_deref(), Some("Discord"));
        assert_eq!(
            cli.output.as_deref(),
            Some(std::path::Path::new("out.jsonl"))
        );
        let d = Cli::parse_from(["spyglass"]);
        assert!(!d.children && !d.all && d.path.is_none() && d.output.is_none());
        assert_eq!(d.channel_capacity, DEFAULT_QUEUE_MB);
    }

    #[test]
    fn channel_capacity_is_in_megabytes_and_hidden() {
        use clap::CommandFactory;
        let cli = Cli::parse_from(["spyglass", "--channel-capacity", "128"]);
        assert_eq!(cli.channel_capacity, 128);
        let cmd = Cli::command();
        let arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "channel_capacity")
            .unwrap();
        assert!(arg.is_hide_set());
    }

    #[test]
    fn mem_log_is_a_hidden_path_option() {
        use clap::CommandFactory;
        let cli = Cli::parse_from(["spyglass", "--mem-log", "m.jsonl"]);
        assert_eq!(
            cli.mem_log.as_deref(),
            Some(std::path::Path::new("m.jsonl"))
        );
        assert!(Cli::parse_from(["spyglass"]).mem_log.is_none());
        let cmd = Cli::command();
        let arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "mem_log")
            .unwrap();
        assert!(arg.is_hide_set());
    }

    #[test]
    fn registry_alias_is_accepted() {
        let cli = Cli::parse_from(["spyglass", "--ops", "registry"]);
        assert_eq!(cli.ops, [OpKind::Reg]);
    }
}
