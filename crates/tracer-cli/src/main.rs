mod output;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use etw_core::consumer::EventStream;
use etw_core::provider::{
    FILE_EVENT_IDS_NO_STATUS, KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY, Provider, process_kw,
};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use etw_core::{GUID, console, elevation};
use output::{Format, StdoutSink};
use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::Kind;
use tracer_engine::pipeline::{Worker, WorkerConfig, WorkerStats, run};
use tracer_engine::state::State;

const SESSION_NAME: &str = "Spyglass-Trace";
/// Bounded channel between the ETW callback and the decode thread.
const CHANNEL_CAPACITY: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OpKind {
    Proc,
    Image,
    File,
    #[value(alias = "registry")]
    Reg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FileFilter {
    Full,
    NoStatus,
    None,
}

/// Spyglass: a driverless ETW system tracer for Windows (M1: processes and images).
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// Only this process (name, case-insensitive, or PID). Repeatable.
    #[arg(short = 'p', long = "proc", value_name = "NAME|PID")]
    procs: Vec<String>,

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

    /// Stop automatically after this many seconds.
    #[arg(short, long, value_name = "SECS")]
    duration: Option<u64>,

    /// Print event counts and loss/decode counters at exit.
    #[arg(long)]
    stats: bool,

    /// Measurement aid: capacity of the channel between the ETW callback and the decode thread.
    #[arg(long, hide = true, default_value_t = CHANNEL_CAPACITY, value_name = "EVENTS")]
    channel_capacity: usize,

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

    let _cleanup = CleanupGuard; // declared before `trace` so it drops after it
    let cfg = SessionConfig::new(SESSION_NAME);
    let stream = EventStream {
        capacity: cli.channel_capacity,
        forward,
        exclude_pid: std::process::id(),
    };
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &providers, &stream)?;
    let started = Instant::now();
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

    let format = if cli.json || !std::io::stdout().is_terminal() {
        Format::Json
    } else {
        Format::Pretty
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
        kinds,
    };
    let raw = cli.raw;
    let decode = std::thread::Builder::new()
        .name("spyglass-decode".into())
        .spawn(move || -> WorkerStats {
            let mut worker = Worker::new(worker_cfg, state);
            let mut sink = StdoutSink::stdout(format, raw);
            run(&rx, &mut worker, &mut sink);
            worker.stats
        })
        .context("spawning the decode thread")?;

    let deadline = cli.duration.map(|s| started + Duration::from_secs(s));
    while !console::shutdown_requested() && deadline.is_none_or(|d| Instant::now() < d) {
        if decode.is_finished() {
            anyhow::bail!("the decode thread stopped unexpectedly (see the panic message above)");
        }
        if trace.is_finished() {
            anyhow::bail!(
                "the ETW session '{SESSION_NAME}' was stopped by another process (a second spyglass or `logman stop`?)"
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    // Stop the session, then let the decode thread drain what is already queued: the channel
    // disconnects when the consumer releases the callback context.
    let report = trace.shutdown()?;
    let worker_stats = decode
        .join()
        .map_err(|_| anyhow::anyhow!("the decode thread panicked"))?;
    let elapsed = started.elapsed().as_secs_f64();

    if cli.stats {
        print_stats(&report.counts, report.etw, &worker_stats, elapsed);
    }
    Ok(ExitCode::SUCCESS)
}

fn print_stats(
    c: &etw_core::consumer::CounterSnapshot,
    etw: Option<etw_core::session::EtwStats>,
    w: &WorkerStats,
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
        "channel: forwarded={} dropped={} self-excluded={} peak_queue={}",
        c.forwarded, c.channel_drops, c.excluded_self, w.peak_queue
    );
    eprintln!(
        "decode: received={} decoded={} no_schema={} errors={} undecoded_trailing={} emitted={} filtered_out={} busy={:.2}s ({:.2} us/event)",
        w.received,
        w.decoded,
        w.no_schema,
        w.decode_errors,
        w.trailing_bytes_events,
        w.emitted,
        w.filtered_out,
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
    fn registry_alias_is_accepted() {
        let cli = Cli::parse_from(["spyglass", "--ops", "registry"]);
        assert_eq!(cli.ops, [OpKind::Reg]);
    }
}
