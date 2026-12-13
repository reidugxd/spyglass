//! M2 acceptance (live ETW, needs an elevated terminal):
//!
//! ```text
//! cargo test -p tracer-engine --test live_files -- --ignored --nocapture --test-threads=1
//! ```
//!
//! A temp file is created, written, read, renamed and deleted by THIS process; the events must
//! come back with the right operation and drive-letter path, filtered to the test PID.

use etw_core::consumer::EventStream;
use etw_core::elevation::is_elevated;
use etw_core::provider::KERNEL_FILE;
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::Duration;
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::{Event, Op};
use tracer_engine::pipeline::{Output, Sink, Worker, WorkerConfig, WorkerStats, run};
use tracer_engine::state::State;
use tracer_engine::state::file::TableSizes;

#[derive(Default)]
struct Collect(Vec<Event>);
impl Sink for Collect {
    fn emit(&mut self, o: Output) {
        if let Output::Event(e) = o {
            self.0.push(e);
        }
    }
    fn idle(&mut self) {}
}

struct Run {
    events: Vec<Event>,
    stats: WorkerStats,
    drops: u64,
    forwarded: u64,
}

fn trace_own_pid_files(tag: &str, workload: impl FnOnce()) -> Run {
    assert!(
        is_elevated().unwrap(),
        "run this test from an elevated terminal"
    );
    let name = format!("Spyglass-M2-{tag}-{}", std::process::id());
    let cfg = SessionConfig::new(name.clone());
    let stream = EventStream {
        budget_bytes: 256 * 1024 * 1024,
        forward: vec![KERNEL_FILE.guid],
        exclude_pid: 0, // we ARE the traced process here
    };
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &[KERNEL_FILE], &stream).unwrap();
    let mut state = State::new(DosDevices::load());
    state.processes.seed(snapshot_processes().unwrap());
    let wcfg = WorkerConfig {
        raw: false,
        filter: ProcFilter::new(&[std::process::id().to_string()]),
        ..WorkerConfig::default()
    };
    let worker = std::thread::spawn(move || {
        let mut w = Worker::new(wcfg, state);
        let mut sink = Collect::default();
        run(&rx, &mut w, &mut sink);
        (sink.0, w.stats)
    });

    workload();
    std::thread::sleep(Duration::from_millis(2500)); // ETW flush timer is 1 s
    let report = trace.shutdown().unwrap();
    let (events, stats) = worker.join().unwrap();
    assert!(
        stop_session_by_name(&name).unwrap().is_none(),
        "session must be gone"
    );
    Run {
        events,
        stats,
        drops: report.counts.channel_drops,
        forwarded: report.counts.forwarded,
    }
}

fn norm(p: &str) -> String {
    p.to_lowercase()
}

fn dump(events: &[Event], dir: &str) {
    for e in events
        .iter()
        .filter(|e| e.path.as_deref().is_some_and(|p| norm(p).contains(dir)))
    {
        println!(
            "  {} {:<6} {:?} {}",
            e.ts,
            e.op.as_str(),
            e.path,
            Value::Object(e.detail.clone())
        );
    }
}

#[test]
#[ignore = "needs an elevated terminal"]
fn create_write_read_rename_delete_of_a_temp_file() {
    let dir: PathBuf = std::env::temp_dir().join(format!("spyglass-m2-{}", std::process::id()));
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let run = trace_own_pid_files("crud", || {
        fs::create_dir_all(&dir).unwrap();
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&a)
            .unwrap();
        f.write_all(&vec![7u8; 10_000]).unwrap();
        f.sync_all().unwrap(); // force the data out through the file system
        drop(f);
        let mut buf = Vec::new();
        fs::File::open(&a).unwrap().read_to_end(&mut buf).unwrap();
        fs::rename(&a, &b).unwrap();
        fs::remove_file(&b).unwrap();
        fs::remove_dir(&dir).unwrap();
    });

    let dir_l = norm(dir.to_str().unwrap());
    let (a_l, b_l) = (norm(a.to_str().unwrap()), norm(b.to_str().unwrap()));
    println!(
        "forwarded={} drops={} stats: decoded={} errors={} no_schema={} trailing={} op_end_skipped={} emitted={}",
        run.forwarded,
        run.drops,
        run.stats.decoded,
        run.stats.decode_errors,
        run.stats.no_schema,
        run.stats.trailing_bytes_events,
        run.stats.op_end_skipped,
        run.stats.emitted
    );
    println!("tables: {:?}", run.stats.tables);
    println!("events touching {dir_l}:");
    dump(&run.events, &dir_l);

    let mine: Vec<&Event> = run
        .events
        .iter()
        .filter(|e| {
            e.path
                .as_deref()
                .is_some_and(|p| norm(p).starts_with(&dir_l))
        })
        .collect();
    let has = |op: Op, path: &str| {
        mine.iter()
            .any(|e| e.op == op && e.path.as_deref().map(norm).as_deref() == Some(path))
    };

    assert!(
        has(Op::Create, &a_l),
        "Create of a.txt (new file) with its drive-letter path"
    );
    assert!(has(Op::Write, &a_l), "Write to a.txt by this process");
    assert!(has(Op::Open, &a_l), "re-open of a.txt for reading");
    assert!(
        mine.iter().any(|e| e.op == Op::Rename
            && [
                e.path.as_deref(),
                e.detail.get("old_path").and_then(Value::as_str)
            ]
            .iter()
            .flatten()
            .map(|p| norm(p))
            .collect::<Vec<_>>()
            .iter()
            .all(|p| *p == a_l || *p == b_l)
            && e.path.as_deref().map(norm).as_deref() == Some(b_l.as_str())),
        "Rename to b.txt (old path in detail.old_path)"
    );
    assert!(has(Op::Delete, &b_l), "Delete of b.txt");

    // The Create carries its NTSTATUS.
    let created = mine
        .iter()
        .find(|e| {
            e.op == Op::Create && e.path.as_deref().map(norm).as_deref() == Some(a_l.as_str())
        })
        .unwrap();
    assert_eq!(created.detail["status_name"], "SUCCESS");
    assert_eq!(created.detail["result"], "created");
    let created_a = mine
        .iter()
        .filter(|e| {
            e.path.as_deref().map(norm).as_deref() == Some(a_l.as_str())
                && e.detail.get("result") == Some(&Value::from("created"))
        })
        .count();
    assert_eq!(
        created_a, 1,
        "exactly ONE event reports the creation of a.txt"
    );
    assert_eq!(
        mine.iter()
            .filter(|e| e.op == Op::Create
                && e.path.as_deref().map(norm).as_deref() == Some(a_l.as_str()))
            .count(),
        1
    );
    assert!(mine.iter().all(|e| e.pid == std::process::id()));
    assert!(
        mine.iter()
            .all(|e| !e.unresolved || e.op == Op::Read || e.op == Op::Write)
    );
    assert!(
        mine.iter().all(|e| e
            .path
            .as_deref()
            .is_some_and(|p| p.as_bytes().get(1) == Some(&b':'))),
        "drive-letter paths only"
    );
    assert_eq!(
        run.stats.decode_errors + run.stats.no_schema,
        0,
        "{:?}",
        run.stats.failures_by_event
    );
    assert_eq!(run.stats.trailing_bytes_events, 0);
    assert_eq!(run.drops, 0);
}

#[test]
#[ignore = "needs an elevated terminal"]
fn failed_opens_carry_readable_statuses() {
    let dir = std::env::temp_dir().join(format!("spyglass-m2s-{}", std::process::id()));
    let missing = dir.join("missing.txt");
    let no_dir_file = dir.join("nodir").join("x.txt");
    let shared = dir.join("busy.txt");
    let run = trace_own_pid_files("status", || {
        fs::create_dir_all(&dir).unwrap();
        assert!(fs::File::open(&missing).is_err());
        assert!(fs::File::open(&no_dir_file).is_err());
        let _busy = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&shared)
            .unwrap();
        assert!(fs::File::open(&shared).is_err()); // sharing violation
        drop(_busy);
        fs::remove_file(&shared).unwrap();
        fs::remove_dir(&dir).unwrap();
    });
    let status_of = |p: &PathBuf| -> Vec<String> {
        run.events
            .iter()
            .filter(|e| {
                e.op == Op::Open
                    && e.path.as_deref().map(norm).as_deref()
                        == Some(norm(p.to_str().unwrap()).as_str())
            })
            .filter_map(|e| {
                e.detail
                    .get("status_name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    };
    println!(
        "missing: {:?} nodir: {:?} busy: {:?}",
        status_of(&missing),
        status_of(&no_dir_file),
        status_of(&shared)
    );
    assert!(status_of(&missing).contains(&"OBJECT_NAME_NOT_FOUND".to_string()));
    assert!(status_of(&no_dir_file).contains(&"OBJECT_PATH_NOT_FOUND".to_string()));
    assert!(status_of(&shared).contains(&"SHARING_VIOLATION".to_string()));
    assert_eq!(run.stats.decode_errors + run.stats.no_schema, 0);
}

#[test]
#[ignore = "needs an elevated terminal"]
fn table_stays_small_while_many_files_are_opened_and_closed() {
    let dir = std::env::temp_dir().join(format!("spyglass-m2t-{}", std::process::id()));
    let run = trace_own_pid_files("table", || {
        fs::create_dir_all(&dir).unwrap();
        for i in 0..300 {
            let p = dir.join(format!("f{i}.txt"));
            fs::write(&p, b"x").unwrap();
            let _ = fs::read(&p).unwrap();
            fs::remove_file(&p).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
        // Give other processes (antivirus scans, indexers) time to close their own handles.
        std::thread::sleep(Duration::from_secs(8));
    });
    let t: TableSizes = run.stats.tables;
    println!("tables after 300 files + 8 s: {t:?}");
    assert!(
        t.peak_objects < 5_000,
        "Close must keep evicting entries: peak={}",
        t.peak_objects
    );
    assert_eq!(
        t.evictions, 0,
        "no cap eviction needed for this small workload"
    );
    assert!(t.pending <= 1);
    // Bookkeeping: every object added is accounted for.
    assert_eq!(t.added, t.closed + t.forgotten + t.objects as u64, "{t:?}");
    assert!(
        t.closed > 900,
        "~3 opens per file should have been closed, got {}",
        t.closed
    );
}
