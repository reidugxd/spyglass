//! End-to-end through the REAL TDH (manifest schemas), without ETW or elevation: hand-built
//! Kernel-Process payloads go through schema lookup, decode, normalize, filter and sink.

use etw_core::provider::KERNEL_PROCESS;
use etw_core::queue::event_queue;
use etw_core::record::OwnedEvent;
use etw_core::winutil::DosDevices;
use serde_json::json;
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::{Kind, Op};
use tracer_engine::pipeline::{Output, Sink, Worker, WorkerConfig, run};
use tracer_engine::state::State;

const CREATE_TIME: i64 = 133_800_000_000_000_000;

fn wstr(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn event(id: u16, version: u8, header_pid: u32, payload: Vec<u8>) -> OwnedEvent {
    let mut e = OwnedEvent::synthetic(
        KERNEL_PROCESS.guid,
        id,
        version,
        header_pid,
        42,
        CREATE_TIME + 5,
    );
    e.user_data = payload;
    // As in real events, Task is set (it equals the event id for these Kernel-Process events)
    // and Start/Stop carry the win:Start/win:Stop opcodes; TDH derives names from them.
    e.header.EventDescriptor.Task = id;
    e.header.EventDescriptor.Opcode = if id == 1 || id == 2 { id as u8 } else { 0 };
    e
}

/// ProcessStart v4, field order from the manifest.
fn process_start(pid: u32, ppid: u32, image: &str) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(pid.to_le_bytes());
    p.extend(7u64.to_le_bytes()); // ProcessSequenceNumber
    p.extend(CREATE_TIME.to_le_bytes());
    p.extend(ppid.to_le_bytes());
    p.extend(3u64.to_le_bytes()); // ParentProcessSequenceNumber
    p.extend(1u32.to_le_bytes()); // SessionID
    p.extend(0u32.to_le_bytes()); // Flags
    p.extend(1u32.to_le_bytes()); // ProcessTokenElevationType
    p.extend(0u32.to_le_bytes()); // ProcessTokenIsElevated
    p.extend([1u8, 1, 0, 0, 0, 0, 0, 16, 0, 0x30, 0, 0]); // MandatoryLabel S-1-16-12288
    p.extend(wstr(image));
    p.extend(0u32.to_le_bytes()); // ImageChecksum
    p.extend(0u32.to_le_bytes()); // TimeDateStamp
    p.extend(wstr("")); // PackageFullName
    p.extend(wstr("")); // PackageRelativeAppId
    p.extend(0u32.to_le_bytes()); // SecurityMitigations
    event(1, 4, ppid, p) // header pid = creator
}

/// ImageLoad v0.
fn image_load(pid: u32, image: &str) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(0x7FF6_1234_0000u64.to_le_bytes()); // ImageBase
    p.extend(0x20000u64.to_le_bytes()); // ImageSize
    p.extend(pid.to_le_bytes());
    p.extend(0u32.to_le_bytes()); // ImageCheckSum
    p.extend(0x5000u32.to_le_bytes()); // TimeDateStamp
    p.extend(0x7FF6_0000_0000u64.to_le_bytes()); // DefaultBase
    p.extend(wstr(image));
    event(5, 0, pid, p)
}

/// ProcessStop v2.
fn process_stop(pid: u32, exit_code: u32, image: &str) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(pid.to_le_bytes());
    p.extend(7u64.to_le_bytes());
    p.extend(CREATE_TIME.to_le_bytes());
    p.extend((CREATE_TIME + 90_000_000).to_le_bytes()); // ExitTime
    p.extend(exit_code.to_le_bytes());
    p.extend(1u32.to_le_bytes()); // TokenElevationType
    p.extend(55u32.to_le_bytes()); // HandleCount
    p.extend(1000u64.to_le_bytes()); // CommitCharge
    p.extend(2000u64.to_le_bytes()); // CommitPeak
    p.extend(3000u64.to_le_bytes()); // CPUCycleCount
    for v in [1u32, 2, 3, 4, 5] {
        p.extend(v.to_le_bytes()); // Read/WriteOperationCount, Read/WriteTransferKiloBytes, HardFaultCount
    }
    p.extend(image.bytes());
    p.push(0);
    event(2, 2, pid, p)
}

fn state() -> State {
    State::new(DosDevices::from_pairs(
        vec![(r"\Device\HarddiskVolume3".into(), "C:".into())],
        None,
    ))
}

#[derive(Default)]
struct Collect {
    out: Vec<Output>,
    idles: usize,
}
impl Sink for Collect {
    fn emit(&mut self, o: Output) {
        self.out.push(o);
    }
    fn idle(&mut self) {
        self.idles += 1;
    }
}

fn lifecycle() -> Vec<OwnedEvent> {
    vec![
        process_start(
            5000,
            100,
            r"\Device\HarddiskVolume3\Windows\System32\notepad.exe",
        ),
        image_load(5000, r"\Device\HarddiskVolume3\Windows\System32\ntdll.dll"),
        image_load(
            5000,
            r"\Device\HarddiskVolume3\Windows\System32\kernel32.dll",
        ),
        process_start(6000, 100, r"\Device\HarddiskVolume3\Tools\other.exe"),
        process_stop(5000, 0, "notepad.exe"),
    ]
}

#[test]
fn full_lifecycle_through_real_tdh() {
    let mut w = Worker::new(WorkerConfig::default(), state());
    let mut got = Vec::new();
    for ev in lifecycle() {
        w.handle(&ev, &mut |o| got.push(o));
    }
    let events: Vec<_> = got
        .into_iter()
        .map(|o| match o {
            Output::Event(e) => e,
            Output::Raw(_) => panic!("raw output in normal mode"),
        })
        .collect();
    assert_eq!(events.len(), 5);

    let start = &events[0];
    assert_eq!(
        (start.kind, start.op, start.pid),
        (Kind::Process, Op::Start, 5000)
    );
    assert_eq!(start.process.as_deref(), Some("notepad.exe"));
    assert_eq!(
        start.path.as_deref(),
        Some(r"C:\Windows\System32\notepad.exe")
    );
    assert_eq!(start.detail["ppid"], json!(100));
    assert_eq!(start.detail["integrity"], json!("S-1-16-12288"));

    let load = &events[1];
    assert_eq!(
        (load.kind, load.op, load.pid),
        (Kind::Image, Op::Load, 5000)
    );
    assert_eq!(load.process.as_deref(), Some("notepad.exe"));
    assert_eq!(load.path.as_deref(), Some(r"C:\Windows\System32\ntdll.dll"));
    assert_eq!(load.detail["base"], json!("0x7ff612340000"));

    let stop = &events[4];
    assert_eq!(
        (stop.kind, stop.op, stop.pid),
        (Kind::Process, Op::Stop, 5000)
    );
    assert_eq!(stop.process.as_deref(), Some("notepad.exe"));
    assert_eq!(
        stop.path.as_deref(),
        Some(r"C:\Windows\System32\notepad.exe")
    );
    assert_eq!(stop.detail["exit_code"], json!(0));

    assert_eq!(w.stats.decoded, 5);
    assert_eq!(
        w.stats.decode_errors + w.stats.no_schema,
        0,
        "{:?}",
        w.stats.failures_by_event
    );
    assert_eq!(
        w.stats.trailing_bytes_events, 0,
        "decoder must account for every payload byte"
    );
    // 3 distinct (id, version) pairs are looked up once; the remaining 2 events hit the cache.
    assert_eq!(
        (w.stats.schema_cache.misses, w.stats.schema_cache.hits),
        (3, 2)
    );
}

#[test]
fn proc_filter_keeps_only_the_target_including_its_start_and_stop() {
    let cfg = WorkerConfig {
        raw: false,
        filter: ProcFilter::new(&["NOTEPAD.exe"]),
        ..WorkerConfig::default()
    };
    let mut w = Worker::new(cfg, state());
    let mut got = Vec::new();
    for ev in lifecycle() {
        w.handle(&ev, &mut |o| got.push(o));
    }
    assert_eq!(
        got.len(),
        4,
        "start + 2 loads + stop of notepad; other.exe is dropped"
    );
    assert_eq!(w.stats.filtered_out, 1);
}

#[test]
fn pid_filter_works_even_though_header_pid_of_start_is_the_creator() {
    let cfg = WorkerConfig {
        raw: false,
        filter: ProcFilter::new(&["5000"]),
        ..WorkerConfig::default()
    };
    let mut w = Worker::new(cfg, state());
    let mut n = 0;
    for ev in lifecycle() {
        w.handle(&ev, &mut |_| n += 1);
    }
    assert_eq!(n, 4);
}

#[test]
fn raw_mode_shows_names_and_values_and_no_trailing_bytes() {
    let mut w = Worker::new(
        WorkerConfig {
            raw: true,
            ..WorkerConfig::default()
        },
        state(),
    );
    let mut lines = Vec::new();
    for ev in lifecycle() {
        w.handle(&ev, &mut |o| {
            if let Output::Raw(r) = o {
                lines.push(r.to_string());
            }
        });
    }
    assert_eq!(lines.len(), 5);
    assert!(lines[0].contains("Process/ProcessStart"), "{}", lines[0]);
    assert!(
        lines[0].contains("ProcessID=5000") && lines[0].contains("notepad.exe"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("ImageName=") && lines[1].contains("ntdll.dll"),
        "{}",
        lines[1]
    );
    assert!(
        lines
            .iter()
            .all(|l| !l.contains("undecoded") && !l.contains("ERROR")),
        "{lines:#?}"
    );
}

#[test]
fn short_payload_is_counted_not_fatal() {
    let mut w = Worker::new(WorkerConfig::default(), state());
    let mut bad = process_start(1, 2, "x.exe");
    bad.user_data = bad.user_data[..10].to_vec();
    let mut n = 0;
    w.handle(&bad, &mut |_| n += 1);
    assert_eq!(n, 0);
    assert_eq!(w.stats.decode_errors, 1);
    assert_eq!(w.stats.failures_by_event.values().sum::<u64>(), 1);
    // The worker still processes the next event.
    w.handle(
        &process_start(5000, 1, r"\Device\HarddiskVolume3\a.exe"),
        &mut |_| n += 1,
    );
    assert_eq!(n, 1);
}

#[test]
fn unknown_event_without_a_schema_is_counted() {
    let mut w = Worker::new(WorkerConfig::default(), state());
    let ev = event(9999, 0, 1, vec![1, 2, 3]);
    w.handle(&ev, &mut |_| panic!("nothing should be emitted"));
    assert_eq!(w.stats.no_schema, 1);
}

#[test]
fn run_drains_the_channel_then_stops_when_the_sender_is_gone() {
    let (tx, rx) = event_queue(1 << 20);
    for ev in lifecycle() {
        tx.try_send(ev).unwrap();
    }
    drop(tx); // what LiveTrace::shutdown does by freeing the callback context
    let mut w = Worker::new(WorkerConfig::default(), state());
    let mut sink = Collect::default();
    run(&rx, &mut w, &mut sink);
    assert_eq!(
        sink.out.len(),
        5,
        "events queued before disconnect must not be lost"
    );
    assert!(sink.idles >= 1, "sink must get a final flush");
}

#[test]
fn attribution_and_container_stats_are_reported_when_enabled() {
    let mut w = Worker::new(WorkerConfig::default(), state());
    w.enable_attribution();
    for ev in lifecycle() {
        w.handle(&ev, &mut |_| {});
    }
    w.finish(&mut |_| {});
    let busiest = w.stats.busiest.clone().expect("a second was seen");
    assert!(busiest.total >= 1 && !busiest.top.is_empty(), "{busiest:?}");
    assert!(
        w.stats.containers.iter().any(|c| c.name == "file.keys")
            && w.stats.containers.iter().any(|c| c.name == "processes"),
        "{:?}",
        w.stats.containers
    );
    // Off by default: no per-event cost and no summary.
    let mut off = Worker::new(WorkerConfig::default(), state());
    for ev in lifecycle() {
        off.handle(&ev, &mut |_| {});
    }
    off.finish(&mut |_| {});
    assert!(off.stats.busiest.is_none());
}

#[test]
fn the_monitor_runs_on_tick_and_sees_queue_numbers_and_containers() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut w = Worker::new(WorkerConfig::default(), state());
    let sink = Arc::clone(&seen);
    w.set_monitor(move |t| {
        sink.lock().unwrap().push((
            t.queue_bytes,
            t.queue_len,
            t.queue_peak_bytes,
            t.received,
            t.containers.len(),
        ));
    });
    for ev in lifecycle() {
        w.handle(&ev, &mut |_| {});
    }
    w.tick(11, 2, 33);
    let got = seen.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].0, got[0].1, got[0].2, got[0].3), (11, 2, 33, 5));
    assert!(got[0].4 >= 10, "containers reported: {}", got[0].4);

    // Without a monitor a tick does nothing (and does not walk the containers).
    let mut quiet = Worker::new(WorkerConfig::default(), state());
    quiet.tick(0, 0, 0);
}

#[test]
fn heap_compaction_is_opt_in_and_skipped_while_a_backlog_is_queued() {
    let mut w = Worker::new(WorkerConfig::default(), state());
    w.compact_heap(0);
    assert_eq!(w.stats.heap_compactions, 0, "off by default");
    w.set_heap_compaction(true);
    w.compact_heap(10 * 1024 * 1024);
    assert_eq!(
        w.stats.heap_compactions, 0,
        "a backlog means the callback is busy"
    );
    w.compact_heap(1000);
    assert_eq!(w.stats.heap_compactions, 1);
    w.set_heap_compaction(false);
    w.compact_heap(0);
    assert_eq!(w.stats.heap_compactions, 1);
}

#[test]
fn rundown_seeds_the_table_so_later_events_resolve_the_process_name() {
    let mut w = Worker::new(WorkerConfig::default(), state());
    // ProcessRundown (id 15) v2 has the same layout as ProcessStart v4.
    let mut rd = process_start(321, 4, r"\Device\HarddiskVolume3\svc\old.exe");
    rd.header.EventDescriptor.Id = 15;
    rd.header.EventDescriptor.Version = 2;
    let mut got = Vec::new();
    w.handle(&rd, &mut |o| got.push(o));
    assert!(got.is_empty(), "rundown emits nothing");
    w.handle(
        &image_load(321, r"\Device\HarddiskVolume3\x.dll"),
        &mut |o| got.push(o),
    );
    match &got[0] {
        Output::Event(e) => assert_eq!(e.process.as_deref(), Some("old.exe")),
        Output::Raw(_) => unreachable!(),
    }
}

#[test]
fn state_only_kinds_are_not_emitted_but_still_feed_the_process_table() {
    // `-o image` (or `-o file`): process Start/Stop events are consumed for state only.
    let cfg = WorkerConfig {
        kinds: vec![tracer_engine::model::Kind::Image],
        ..WorkerConfig::default()
    };
    let mut w = Worker::new(cfg, state());
    let mut got = Vec::new();
    for ev in lifecycle() {
        w.handle(&ev, &mut |o| got.push(o));
    }
    assert_eq!(got.len(), 2, "only the two image loads are printed");
    assert_eq!(w.stats.suppressed_kind, 3, "2 starts + 1 stop");
    for o in got {
        match o {
            Output::Event(e) => assert_eq!(
                e.process.as_deref(),
                Some("notepad.exe"),
                "the name came from the suppressed Start event"
            ),
            Output::Raw(_) => unreachable!(),
        }
    }
}
