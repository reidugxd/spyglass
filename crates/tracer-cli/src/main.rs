use anyhow::Result;
use clap::Parser;
use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::{console, elevation};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const SESSION_NAME: &str = "Spyglass-Trace";

/// Spyglass: a driverless ETW system tracer for Windows (M0: session lifecycle + counters).
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// Stop automatically after this many seconds.
    #[arg(short, long, value_name = "SECS")]
    duration: Option<u64>,

    /// Print per-provider event counts and ETW lost-event counters at exit.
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
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("spyglass: error: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<ExitCode> {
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
    // (Unwinding then also runs Drop; stopping twice is harmless.)
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A panic caught by the ETW callback's catch_unwind backstop must not kill the session.
        let in_callback = std::thread::current().name() == Some("etw-consumer");
        if !in_callback {
            let _ = stop_session_by_name(SESSION_NAME);
        }
        previous(info);
    }));

    let _cleanup = CleanupGuard; // declared before `trace` so it drops after it
    let cfg = SessionConfig::new(SESSION_NAME);
    let mut trace = LiveTrace::start(&cfg, &[KERNEL_PROCESS, KERNEL_FILE, KERNEL_REGISTRY])?;
    let started = Instant::now();
    eprintln!("spyglass: session '{SESSION_NAME}' running (Ctrl+C to stop)");

    if cli.debug_panic {
        panic!("--debug-panic: forced panic to verify session cleanup");
    }

    let deadline = cli.duration.map(|s| started + Duration::from_secs(s));
    while !console::shutdown_requested() && deadline.is_none_or(|d| Instant::now() < d) {
        if trace.is_finished() {
            anyhow::bail!(
                "the ETW session '{SESSION_NAME}' was stopped by another process (a second spyglass or `logman stop`?)"
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let report = trace.shutdown()?;
    let elapsed = started.elapsed().as_secs_f64();

    if cli.stats {
        let c = report.counts;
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
        match report.etw {
            Some(e) => eprintln!(
                "ETW lost: events={} realtime_buffers={} log_buffers={}",
                e.events_lost, e.realtime_buffers_lost, e.log_buffers_lost
            ),
            None => eprintln!("ETW lost: n/a (session was already stopped)"),
        }
        eprintln!(
            "callback panics caught: {}",
            etw_core::consumer::callback_panics()
        );
    }
    Ok(ExitCode::SUCCESS)
}
