//! Live registry tests (need an elevated terminal, so `#[ignore]`):
//!
//! ```text
//! cargo test -p tracer-engine --test live_registry -- --ignored --nocapture --test-threads=1
//! ```

use etw_core::consumer::EventStream;
use etw_core::elevation::is_elevated;
use etw_core::provider::{KERNEL_PROCESS, KERNEL_REGISTRY, Provider, process_kw};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// The tests share one machine-wide registry key (`HKCU\Software\SpyglassTest`, which they create,
/// assert on by path and delete), so they must not overlap.
static SHARED_KEY: Mutex<()> = Mutex::new(());

fn exclusive() -> MutexGuard<'static, ()> {
    SHARED_KEY.lock().unwrap_or_else(|e| e.into_inner())
}
use tracer_engine::filter::ProcFilter;
use tracer_engine::pipeline::{Output, RawRecord, Sink, Worker, WorkerConfig, run};
use tracer_engine::state::State;
use windows::Win32::System::Registry::*;
use windows::core::PCWSTR;

/// A NEW handle to the user's hive root. Unlike `HKEY_CURRENT_USER` (a per-process cached handle
/// opened lazily, possibly before the trace started) opening it inside the trace makes the
/// absolute `\REGISTRY\USER\<SID>` open visible, so relative paths can be resolved.
fn fresh_hkcu() -> HKEY {
    let mut h = HKEY::default();
    // SAFETY: `h` is a valid out-pointer.
    assert_eq!(unsafe { RegOpenCurrentUser(KEY_ALL_ACCESS.0, &mut h) }.0, 0);
    h
}

fn close(h: HKEY) {
    // SAFETY: `h` was opened by this test and is closed once.
    let _ = unsafe { RegCloseKey(h) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Own-process registry workload on `HKCU\Software\SpyglassTest\<leaf>`.
fn registry_workload(base: HKEY, leaf: &str) {
    let parent = wide(r"Software\SpyglassTest");
    let full = wide(&format!(r"Software\SpyglassTest\{leaf}"));
    let leaf_w = wide(leaf);
    // SAFETY: plain Win32 registry calls with NUL-terminated wide strings that outlive them;
    // every opened key is closed.
    unsafe {
        let mut key = HKEY::default();
        let mut disp = REG_CREATE_KEY_DISPOSITION(0);
        assert_eq!(
            RegCreateKeyExW(
                base,
                PCWSTR(full.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS,
                None,
                &mut key,
                Some(&mut disp)
            )
            .0,
            0
        );
        let sz: Vec<u8> = "héllo wörld"
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            RegSetValueExW(key, PCWSTR(wide("Name").as_ptr()), None, REG_SZ, Some(&sz)).0,
            0
        );
        assert_eq!(
            RegSetValueExW(
                key,
                PCWSTR(wide("Count").as_ptr()),
                None,
                REG_DWORD,
                Some(&42u32.to_le_bytes())
            )
            .0,
            0
        );
        let sz2: Vec<u8> = "second"
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            RegSetValueExW(key, PCWSTR(wide("Name").as_ptr()), None, REG_SZ, Some(&sz2)).0,
            0
        ); // previous data = "héllo wörld"
        assert_eq!(
            RegSetValueExW(key, PCWSTR(wide("").as_ptr()), None, REG_SZ, Some(&sz2)).0,
            0
        ); // default value
        let long: Vec<u8> = "x"
            .repeat(200)
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            RegSetValueExW(
                key,
                PCWSTR(wide("Long").as_ptr()),
                None,
                REG_SZ,
                Some(&long)
            )
            .0,
            0
        );
        assert_eq!(
            RegSetValueExW(
                key,
                PCWSTR(wide("Blob").as_ptr()),
                None,
                REG_BINARY,
                Some(&[0xABu8; 100])
            )
            .0,
            0
        );
        assert_eq!(RegDeleteValueW(key, PCWSTR(wide("Count").as_ptr())).0, 0);
        assert_eq!(RegCloseKey(key).0, 0);

        // Relative open: parent first, then the child relative to the parent's handle.
        let mut pk = HKEY::default();
        assert_eq!(
            RegOpenKeyExW(base, PCWSTR(parent.as_ptr()), None, KEY_ALL_ACCESS, &mut pk).0,
            0
        );
        let mut ck = HKEY::default();
        assert_eq!(
            RegOpenKeyExW(pk, PCWSTR(leaf_w.as_ptr()), None, KEY_ALL_ACCESS, &mut ck).0,
            0
        );
        assert_eq!(RegCloseKey(ck).0, 0);
        // A failed open.
        let mut bad = HKEY::default();
        assert_ne!(
            RegOpenKeyExW(
                pk,
                PCWSTR(wide("DoesNotExist").as_ptr()),
                None,
                KEY_ALL_ACCESS,
                &mut bad
            )
            .0,
            0
        );
        assert_eq!(RegDeleteKeyW(pk, PCWSTR(leaf_w.as_ptr())).0, 0);
        assert_eq!(RegCloseKey(pk).0, 0);
        assert_eq!(RegDeleteKeyW(base, PCWSTR(parent.as_ptr())).0, 0);
    }
}

#[derive(Default)]
struct Raws(Vec<RawRecord>);
impl Sink for Raws {
    fn emit(&mut self, o: Output) {
        if let Output::Raw(r) = o {
            self.0.push(r);
        }
    }
    fn idle(&mut self) {}
}

/// Diagnostic (Step 0 of M3): dumps the raw registry records of the workload so the key-name and
/// base-object semantics can be read off the data.
#[test]
#[ignore = "diagnostic; needs an elevated terminal"]
fn dump_raw_registry_sequence() {
    let _exclusive = exclusive();
    assert!(is_elevated().unwrap());
    let leaf = format!("Run{}", std::process::id());
    let name = format!("Spyglass-M3-raw-{}", std::process::id());
    let cfg = SessionConfig::new(name.clone());
    let stream = EventStream {
        budget_bytes: 256 * 1024 * 1024,
        forward: vec![KERNEL_REGISTRY.guid],
        exclude_pid: 0,
    };
    let providers = [
        Provider {
            keywords: process_kw::PROCESS,
            ..KERNEL_PROCESS
        },
        KERNEL_REGISTRY,
    ];
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &providers, &stream).unwrap();
    let mut state = State::new(DosDevices::load());
    state.processes.seed(snapshot_processes().unwrap());
    let wcfg = WorkerConfig {
        raw: true,
        filter: ProcFilter::default(),
        ..WorkerConfig::default()
    };
    let worker = std::thread::spawn(move || {
        let mut w = Worker::new(wcfg, state);
        let mut sink = Raws::default();
        run(&rx, &mut w, &mut sink);
        sink.0
    });
    let base = fresh_hkcu();
    registry_workload(base, &leaf);
    close(base);
    std::thread::sleep(Duration::from_millis(2500));
    trace.shutdown().unwrap();
    let raws = worker.join().unwrap();
    let me = std::process::id();
    // SAFETY: trivially safe query of the calling thread's OS id.
    let my_tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    println!(
        "total registry events: {}; mask {:#x}; workload tid {my_tid}",
        raws.len(),
        KERNEL_REGISTRY.keywords
    );
    for r in raws.iter().filter(|r| r.pid == me && r.tid == my_tid) {
        println!("{}", r.to_string().replace("2026-12-13T", ""));
    }
    let _ = stop_session_by_name(&name);
}

// ------------------------------------------------------------------ acceptance

use etw_core::elevation::current_user_sid;
use tracer_engine::model::{Event, Op};
use tracer_engine::state::registry::KeySizes;

struct Run {
    events: Vec<Event>,
    keys: KeySizes,
    stats: tracer_engine::pipeline::WorkerStats,
    drops: u64,
}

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

/// Removes a key tree left behind by an aborted earlier run, so `created` assertions stay valid.
fn clean_test_keys() {
    let k = wide(r"Software\SpyglassTest");
    // SAFETY: NUL-terminated wide string; the status is ignored on purpose (key may not exist).
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr())) };
    // SAFETY: as above.
    let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr())) };
}

fn trace_registry(
    tag: &str,
    reg_data: bool,
    setup: impl FnOnce() -> Vec<HKEY>,
    workload: impl FnOnce(&[HKEY]),
) -> Run {
    assert!(
        is_elevated().unwrap(),
        "run this test from an elevated terminal"
    );
    clean_test_keys();
    let pre_opened = setup(); // opened BEFORE the trace starts
    let name = format!("Spyglass-M3-{tag}-{}", std::process::id());
    let cfg = SessionConfig::new(name.clone());
    let stream = EventStream {
        budget_bytes: 256 * 1024 * 1024,
        forward: vec![KERNEL_REGISTRY.guid],
        exclude_pid: 0,
    };
    let providers = [
        Provider {
            keywords: process_kw::PROCESS,
            ..KERNEL_PROCESS
        },
        KERNEL_REGISTRY,
    ];
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &providers, &stream).unwrap();
    let mut state = State::new(DosDevices::load())
        .with_reg_data(reg_data)
        .with_user_sid(current_user_sid().unwrap());
    state.processes.seed(snapshot_processes().unwrap());
    let wcfg = WorkerConfig {
        filter: ProcFilter::new(&[std::process::id().to_string()]),
        ..WorkerConfig::default()
    };
    let worker = std::thread::spawn(move || {
        let mut w = Worker::new(wcfg, state);
        let mut sink = Collect::default();
        run(&rx, &mut w, &mut sink);
        (sink.0, w.stats)
    });
    workload(&pre_opened);
    std::thread::sleep(Duration::from_millis(2500));
    let report = trace.shutdown().unwrap();
    let (events, stats) = worker.join().unwrap();
    assert!(
        stop_session_by_name(&name).unwrap().is_none(),
        "session must be gone"
    );
    for h in pre_opened {
        close(h);
    }
    Run {
        keys: stats.keys,
        events,
        stats,
        drops: report.counts.channel_drops,
    }
}

fn find<'a>(events: &'a [Event], op: Op, path: &str) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|e| {
            e.op == op
                && e.path
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(path))
        })
        .collect()
}

#[test]
#[ignore = "needs an elevated terminal"]
fn create_set_delete_under_hkcu_has_hkcu_paths() {
    let _exclusive = exclusive();
    let leaf = "Run1";
    let key = r"HKCU\Software\SpyglassTest\Run1";
    let run = trace_registry("hkcu", false, Vec::new, |_| {
        let base = fresh_hkcu();
        registry_workload(base, leaf);
        close(base);
    });
    println!(
        "keys: {:?}\nstats: decoded={} errors={} no_schema={} trailing={}",
        run.keys,
        run.stats.decoded,
        run.stats.decode_errors,
        run.stats.no_schema,
        run.stats.trailing_bytes_events
    );
    for e in run.events.iter().filter(|e| {
        e.path
            .as_deref()
            .is_some_and(|p| p.to_lowercase().contains("spyglasstest"))
    }) {
        println!(
            "  {:<11} {:?} {}",
            e.op.as_str(),
            e.path,
            serde_json::Value::Object(e.detail.clone())
        );
    }

    // CreateKey: the final component is created with a success status.
    let creates = find(&run.events, Op::CreateKey, key);
    let created = creates
        .iter()
        .find(|e| e.detail["status_name"] == "SUCCESS")
        .expect("successful CreateKey of Run1");
    assert_eq!(created.detail["disposition"], "created");
    // A component that already existed is reported as such.
    let software = find(&run.events, Op::CreateKey, r"HKCU\Software");
    assert!(
        software
            .iter()
            .any(|e| e.detail["disposition"] == "opened_existing"),
        "{software:?}"
    );

    // SetValue with its HKCU path, value name and type; the default value is "(Default)".
    let sets = find(&run.events, Op::SetValue, key);
    let named = |v: &str| sets.iter().filter(|e| e.detail["value"] == v).count();
    assert_eq!(
        (
            named("Name"),
            named("Count"),
            named("(Default)"),
            named("Long"),
            named("Blob")
        ),
        (2, 1, 1, 1, 1)
    );
    let count = sets.iter().find(|e| e.detail["value"] == "Count").unwrap();
    assert_eq!(
        (
            count.detail["value_type"].clone(),
            count.detail["size"].clone()
        ),
        ("REG_DWORD".into(), 4.into())
    );
    let blob = sets.iter().find(|e| e.detail["value"] == "Blob").unwrap();
    assert_eq!(
        (
            blob.detail["value_type"].clone(),
            blob.detail["size"].clone()
        ),
        ("REG_BINARY".into(), 100.into())
    );
    assert!(
        sets.iter().all(|e| e.detail.get("data").is_none()),
        "data is opt-in"
    );

    // DeleteValue and DeleteKey.
    assert_eq!(find(&run.events, Op::DeleteValue, key).len(), 1);
    assert_eq!(
        find(&run.events, Op::DeleteValue, key)[0].detail["value"],
        "Count"
    );
    assert_eq!(find(&run.events, Op::DeleteKey, key).len(), 1);
    assert_eq!(
        find(&run.events, Op::DeleteKey, r"HKCU\Software\SpyglassTest").len(),
        1
    );

    // Relative open through a retained parent handle, and a failed one with its status.
    assert!(
        !find(&run.events, Op::OpenKey, key).is_empty(),
        "open of Run1 relative to the SpyglassTest handle"
    );
    let missing = find(
        &run.events,
        Op::OpenKey,
        r"HKCU\Software\SpyglassTest\DoesNotExist",
    );
    assert!(
        missing
            .iter()
            .any(|e| e.detail["status_name"] == "OBJECT_NAME_NOT_FOUND"),
        "{missing:?}"
    );

    // Everything of ours that touched SpyglassTest is resolved, with HKCU (not HKU\<sid>) paths.
    assert!(
        run.events
            .iter()
            .all(|e| e.path.as_deref().is_none_or(|p| !p.contains("S-1-5-21"))),
        "HKCU must be recognised"
    );
    assert!(
        run.events
            .iter()
            .filter(|e| e
                .path
                .as_deref()
                .is_some_and(|p| p.to_lowercase().contains("spyglasstest")))
            .all(|e| !e.unresolved)
    );
    assert_eq!(
        run.stats.decode_errors + run.stats.no_schema,
        0,
        "{:?}",
        run.stats.failures_by_event
    );
    assert_eq!(run.stats.trailing_bytes_events, 0);
    assert_eq!(run.drops, 0);
    // Table bookkeeping: every key object that was added is accounted for.
    assert_eq!(
        run.keys.added,
        run.keys.closed + run.keys.evictions + run.keys.keys as u64,
        "{:?}",
        run.keys
    );
}

#[test]
#[ignore = "needs an elevated terminal"]
fn a_base_opened_before_the_trace_is_reported_unresolved_not_guessed() {
    let _exclusive = exclusive();
    // Known limitation: the registry events never name a key that was opened before the trace.
    let leaf = "Run2";
    let run = trace_registry(
        "prebase",
        false,
        || vec![fresh_hkcu()],
        |pre| {
            registry_workload(pre[0], leaf);
        },
    );
    let unresolved: Vec<_> = run.events.iter().filter(|e| e.unresolved).collect();
    println!("unresolved: {}", unresolved.len());
    for e in unresolved.iter().take(6) {
        println!(
            "  {:<11} {}",
            e.op.as_str(),
            serde_json::Value::Object(e.detail.clone())
        );
    }
    assert!(
        !unresolved.is_empty(),
        "opens relative to an unseen base must be unresolved"
    );
    assert!(
        unresolved.iter().all(|e| e.path.is_none()),
        "no guessed paths"
    );
    assert!(unresolved.iter().any(|e| {
        e.detail["relative_name"]
            .as_str()
            .is_some_and(|r| r.contains("SpyglassTest"))
    }));
}
