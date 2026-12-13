//! Live ETW tests. They need an elevated terminal, so they are `#[ignore]`d:
//!
//! ```text
//! cargo test -p tracer-engine --test live_admin -- --ignored --nocapture
//! ```

use etw_core::consumer::EventStream;
use etw_core::elevation::is_elevated;
use etw_core::provider::{
    KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY, Provider, file_kw, process_kw,
};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::Duration;
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::{Event, Kind, Op};
use tracer_engine::pipeline::{Output, Sink, Worker, WorkerConfig, WorkerStats, run};
use tracer_engine::state::State;

#[derive(Default)]
struct Collect {
    events: Vec<Event>,
    raw_lines: usize,
    per_event: BTreeMap<String, u64>,
}

impl Sink for Collect {
    fn emit(&mut self, o: Output) {
        match o {
            Output::Event(e) => self.events.push(e),
            Output::Raw(r) => {
                self.raw_lines += 1;
                *self
                    .per_event
                    .entry(format!(
                        "{}/{} id={} v{}",
                        r.provider, r.task, r.id, r.version
                    ))
                    .or_default() += 1;
            }
        }
    }
    fn idle(&mut self) {}
}

fn session_name(tag: &str) -> String {
    format!("Spyglass-Test-{tag}-{}", std::process::id())
}

/// Starts a streaming trace + decode thread; returns a closure-free handle.
fn run_trace(
    tag: &str,
    providers: Vec<Provider>,
    forward: Vec<etw_core::GUID>,
    exclude_pid: u32,
    wcfg: WorkerConfig,
    workload: impl FnOnce(),
) -> (Collect, WorkerStats, etw_core::consumer::CounterSnapshot) {
    assert!(
        is_elevated().unwrap(),
        "run this test from an elevated terminal"
    );
    let name = session_name(tag);
    let cfg = SessionConfig::new(name.clone());
    let stream = EventStream {
        budget_bytes: 256 * 1024 * 1024,
        forward,
        exclude_pid,
    };
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &providers, &stream).unwrap();
    let mut state = State::new(DosDevices::load());
    state.processes.seed(snapshot_processes().unwrap());
    let worker = std::thread::spawn(move || {
        let mut w = Worker::new(wcfg, state);
        let mut sink = Collect::default();
        run(&rx, &mut w, &mut sink);
        (sink, w.stats)
    });

    workload();
    std::thread::sleep(Duration::from_millis(2500)); // ETW buffers flush every 1 s
    let report = trace.shutdown().unwrap();
    let (sink, stats) = worker.join().unwrap();
    assert!(
        stop_session_by_name(&name).unwrap().is_none(),
        "session must already be gone after shutdown"
    );
    (sink, stats, report.counts)
}

#[test]
#[ignore = "needs an elevated terminal"]
fn child_process_lifecycle_is_observed_with_correct_name_and_path() {
    let providers = vec![Provider {
        keywords: process_kw::PROCESS | process_kw::IMAGE,
        ..KERNEL_PROCESS
    }];
    let mut child_pid = 0u32;
    let (sink, stats, counts) = run_trace(
        "lifecycle",
        providers,
        vec![KERNEL_PROCESS.guid],
        0,
        WorkerConfig::default(),
        || {
            let mut child = Command::new(r"C:\Windows\System32\ping.exe")
                .args(["-n", "2", "127.0.0.1"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            child_pid = child.id();
            assert!(child.wait().unwrap().success());
        },
    );
    println!("counts={counts:?}\nstats={stats:?}");
    let mine: Vec<&Event> = sink.events.iter().filter(|e| e.pid == child_pid).collect();
    let start = mine
        .iter()
        .find(|e| e.kind == Kind::Process && e.op == Op::Start)
        .expect("ProcessStart for the child");
    assert_eq!(
        start.process.as_deref().map(str::to_lowercase).as_deref(),
        Some("ping.exe")
    );
    assert_eq!(
        start.path.as_deref().map(str::to_lowercase).as_deref(),
        Some(r"c:\windows\system32\ping.exe"),
        "NT device path must be rewritten to a drive letter"
    );
    assert_eq!(start.detail["ppid"], std::process::id());

    let loads: Vec<_> = mine.iter().filter(|e| e.op == Op::Load).collect();
    assert!(
        loads.len() >= 3,
        "expected the child's DLL loads, got {}",
        loads.len()
    );
    assert!(
        loads.iter().any(|e| e
            .path
            .as_deref()
            .is_some_and(|p| p.to_lowercase().ends_with(r"\system32\ntdll.dll"))),
        "ntdll.dll load with a drive-letter path"
    );
    assert!(
        loads.iter().all(|e| e.process.as_deref().is_some()),
        "image loads resolve the process name"
    );

    let stop = mine
        .iter()
        .find(|e| e.kind == Kind::Process && e.op == Op::Stop)
        .expect("ProcessStop for the child");
    assert_eq!(stop.detail["exit_code"], 0);
    assert_eq!(
        stop.process.as_deref().map(str::to_lowercase).as_deref(),
        Some("ping.exe")
    );

    // Order: Start before any Load before Stop.
    let pos = |op: Op| mine.iter().position(|e| e.op == op).unwrap();
    assert!(
        pos(Op::Start) < pos(Op::Load)
            && pos(Op::Load) < mine.iter().rposition(|e| e.op == Op::Stop).unwrap()
    );
    assert_eq!(
        stats.decode_errors + stats.no_schema,
        0,
        "{:?}",
        stats.failures_by_event
    );
    assert_eq!(counts.channel_drops, 0);
}

#[test]
#[ignore = "needs an elevated terminal"]
fn proc_filter_isolates_the_child() {
    let providers = vec![Provider {
        keywords: process_kw::PROCESS | process_kw::IMAGE,
        ..KERNEL_PROCESS
    }];
    let (sink, _stats, _counts) = run_trace(
        "filter",
        providers,
        vec![KERNEL_PROCESS.guid],
        0,
        WorkerConfig {
            raw: false,
            filter: ProcFilter::new(&["ping.exe"]),
            ..WorkerConfig::default()
        },
        || {
            Command::new(r"C:\Windows\System32\ping.exe")
                .args(["-n", "1", "127.0.0.1"])
                .stdout(Stdio::null())
                .status()
                .unwrap();
        },
    );
    assert!(!sink.events.is_empty());
    assert!(
        sink.events.iter().all(|e| e
            .process
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("ping.exe"))),
        "only ping.exe events may pass the filter"
    );
}

#[test]
#[ignore = "needs an elevated terminal"]
fn own_pid_is_excluded() {
    let providers = vec![Provider {
        keywords: process_kw::IMAGE,
        ..KERNEL_PROCESS
    }];
    let me = std::process::id();
    let (sink, _stats, counts) = run_trace(
        "selfx",
        providers,
        vec![KERNEL_PROCESS.guid],
        me,
        WorkerConfig::default(),
        || {
            // Loading a DLL in this very process produces an ImageLoad with our PID.
            let name: Vec<u16> = "winhttp.dll\0".encode_utf16().collect();
            // SAFETY: NUL-terminated wide string; the handle is intentionally leaked.
            unsafe {
                windows_load(name.as_ptr());
            }
            Command::new(r"C:\Windows\System32\ping.exe")
                .args(["-n", "1", "127.0.0.1"])
                .stdout(Stdio::null())
                .status()
                .unwrap();
        },
    );
    assert!(
        counts.excluded_self > 0,
        "our own events must be counted as excluded: {counts:?}"
    );
    assert!(
        sink.events.iter().all(|e| e.pid != me),
        "no event may carry our PID"
    );
    assert!(
        sink.events.iter().any(|e| e.pid != me),
        "other processes still flow"
    );
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "LoadLibraryW"]
    unsafe fn windows_load(name: *const u16) -> *mut core::ffi::c_void;
}

/// The strongest decoder check: trace ALL events of the three providers (including FILEIO and
/// every registry keyword, i.e. event ids we do not normalize yet) while generating file,
/// registry and process activity, and require that TDH + our walker decode every single one
/// with no leftover or missing bytes.
#[test]
#[ignore = "needs an elevated terminal"]
fn every_event_of_the_three_providers_decodes_exactly() {
    let providers = vec![
        Provider {
            keywords: process_kw::PROCESS | process_kw::IMAGE | 0x20 | 0x80 | 0x100,
            ..KERNEL_PROCESS
        },
        Provider {
            keywords: KERNEL_FILE.keywords | file_kw::FILEIO | file_kw::OP_END,
            event_ids: &[], // no id filter: decode coverage of EVERY file event
            ..KERNEL_FILE
        },
        Provider {
            keywords: 0xFFFF,
            ..KERNEL_REGISTRY
        },
    ];
    let forward = providers.iter().map(|p| p.guid).collect();
    let (sink, stats, counts) = run_trace(
        "decode-all",
        providers,
        forward,
        std::process::id(),
        WorkerConfig {
            raw: true,
            ..WorkerConfig::default()
        },
        || {
            // processes + images
            for _ in 0..3 {
                Command::new("cmd.exe")
                    .args(["/c", "dir", r"C:\Windows\System32\drivers\etc"])
                    .stdout(Stdio::null())
                    .status()
                    .unwrap();
            }
            // files: create, write, read, rename, delete, enumerate
            let dir = std::env::temp_dir().join(format!("spyglass-decode-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let a = dir.join("a.txt");
            std::fs::write(&a, vec![7u8; 10_000]).unwrap();
            let _ = std::fs::read(&a).unwrap();
            let b = dir.join("b.txt");
            std::fs::rename(&a, &b).unwrap();
            let _ = std::fs::read_dir(&dir).unwrap().count();
            std::fs::remove_file(&b).unwrap();
            std::fs::remove_dir(&dir).unwrap();
            // registry: reg.exe creates/sets/queries/deletes a key
            let key = r"HKCU\Software\SpyglassDecodeTest";
            for args in [
                vec!["add", key, "/v", "V", "/d", "x", "/f"],
                vec!["query", key],
                vec!["delete", key, "/f"],
            ] {
                Command::new("reg.exe")
                    .args(args)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
            }
        },
    );
    println!("counts={counts:?}");
    println!(
        "stats: received={} decoded={} no_schema={} errors={} trailing={}",
        stats.received,
        stats.decoded,
        stats.no_schema,
        stats.decode_errors,
        stats.trailing_bytes_events
    );
    println!("schema cache: {:?}", stats.schema_cache);
    for (k, n) in &sink.per_event {
        println!("  seen {k} x{n}");
    }
    for (k, n) in &stats.failures_by_event {
        println!("  FAILED {k} x{n}");
    }
    assert!(
        stats.received > 100,
        "expected real activity, got {}",
        stats.received
    );
    assert_eq!(
        counts.channel_drops, 0,
        "channel must not overflow in this test"
    );
    assert_eq!(stats.no_schema, 0, "{:?}", stats.failures_by_event);
    assert_eq!(stats.decode_errors, 0, "{:?}", stats.failures_by_event);
    assert_eq!(
        stats.trailing_bytes_events, 0,
        "walker left payload bytes unaccounted for"
    );
    assert!(sink.per_event.keys().any(|k| k.contains("File/Create")));
    assert!(sink.per_event.keys().any(|k| k.contains("Registry")));
}
