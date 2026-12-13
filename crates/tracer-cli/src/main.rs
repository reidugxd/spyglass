mod output;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use etw_core::consumer::EventStream;
use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY, Provider, process_kw};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use etw_core::{GUID, console, elevation};
use output::{Format, StdoutSink};
use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use tracer_engine::filter::ProcFilter;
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

/// Spyglass: a driverless ETW system tracer for Windows (M1: processes and images).
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// Only this process (name, case-insensitive, or PID). Repeatable.
    #[arg(short = 'p', long = "proc", value_name = "NAME|PID")]
    procs: Vec<String>,

    /// Which providers to trace. File and registry events are counted but only printed with
    /// --raw until milestones M2/M3 normalize them.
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
fn providers_for(ops: &[OpKind]) -> Vec<Provider> {
    let has = |k| ops.contains(&k);
    let mut v = Vec::new();
    let mut proc_kw = 0;
    if has(OpKind::Proc) {
        proc_kw |= process_kw::PROCESS;
    }
    if has(OpKind::Image) {
        proc_kw |= process_kw::IMAGE;
    }
    if proc_kw != 0 {
        v.push(Provider {
            keywords: proc_kw,
            ..KERNEL_PROCESS
        });
    }
    if has(OpKind::File) {
        v.push(KERNEL_FILE);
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

    let mut ops = cli.ops.clone();
    ops.dedup();
    let providers = providers_for(&ops);
    if !cli.raw
        && !ops
            .iter()
            .any(|o| matches!(o, OpKind::Proc | OpKind::Image))
    {
        eprintln!(
            "spyglass: note: file and registry events are only printed with --raw until milestones M2/M3"
        );
    }
    // Which providers' events are copied into the channel: only what we can use. File and
    // registry have no normalizer yet, so they are forwarded for --raw only.
    let forward: Vec<GUID> = providers
        .iter()
        .filter(|p| cli.raw || p.guid == KERNEL_PROCESS.guid)
        .map(|p| p.guid)
        .collect();

    let _cleanup = CleanupGuard; // declared before `trace` so it drops after it
    let cfg = SessionConfig::new(SESSION_NAME);
    let stream = EventStream {
        capacity: CHANNEL_CAPACITY,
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
    let mut state = State::new(DosDevices::load());
    state
        .processes
        .seed(snapshot_processes().context("process snapshot")?);

    let format = if cli.json || !std::io::stdout().is_terminal() {
        Format::Json
    } else {
        Format::Pretty
    };
    let worker_cfg = WorkerConfig {
        raw: cli.raw,
        filter: ProcFilter::new(&cli.procs),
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
        "channel: forwarded={} dropped={} self-excluded={}",
        c.forwarded, c.channel_drops, c.excluded_self
    );
    eprintln!(
        "decode: received={} decoded={} no_schema={} errors={} undecoded_trailing={} emitted={} filtered_out={}",
        w.received,
        w.decoded,
        w.no_schema,
        w.decode_errors,
        w.trailing_bytes_events,
        w.emitted,
        w.filtered_out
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
        let p = providers_for(&cli.ops);
        let names: Vec<_> = p.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [KERNEL_PROCESS.name, KERNEL_FILE.name, KERNEL_REGISTRY.name]
        );
    }

    #[test]
    fn proc_only_narrows_the_keyword_mask() {
        let p = providers_for(&[OpKind::Proc]);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].keywords, process_kw::PROCESS);
        let p = providers_for(&[OpKind::Image]);
        assert_eq!(p[0].keywords, process_kw::IMAGE);
        let p = providers_for(&[OpKind::Proc, OpKind::Image]);
        assert_eq!(p[0].keywords, process_kw::PROCESS | process_kw::IMAGE);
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
