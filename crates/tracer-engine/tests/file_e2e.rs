//! Kernel-File through the REAL TDH with hand-built v1 payloads (no ETW, no elevation).

use etw_core::provider::KERNEL_FILE;
use etw_core::record::OwnedEvent;
use etw_core::tdh::manifest_schema;
use etw_core::winutil::DosDevices;
use serde_json::json;
use tracer_engine::model::{Event, Kind, Op};
use tracer_engine::pipeline::{Output, Worker, WorkerConfig};
use tracer_engine::state::State;

const PID: u32 = 4242;
const NT_DIR: &str = r"\Device\HarddiskVolume3\Users\x\tmp";

fn wstr(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn event(id: u16, version: u8, ts: i64, payload: Vec<u8>) -> OwnedEvent {
    let mut e = OwnedEvent::synthetic(KERNEL_FILE.guid, id, version, PID, 9, ts);
    e.user_data = payload;
    e.header.EventDescriptor.Task = id; // task ids equal the event ids for Kernel-File
    e
}

fn ptr(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

fn create(id: u16, irp: u64, object: u64, name: &str, options: u32, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(irp));
    p.extend(ptr(object));
    p.extend(9u32.to_le_bytes()); // IssuingThreadId
    p.extend(options.to_le_bytes());
    p.extend(0x80u32.to_le_bytes()); // CreateAttributes
    p.extend(3u32.to_le_bytes()); // ShareAccess
    p.extend(wstr(name));
    event(id, 1, ts, p)
}

fn op_end(irp: u64, status: u32, info: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(irp));
    p.extend(ptr(info));
    p.extend(status.to_le_bytes());
    event(24, 0, ts, p)
}

fn io(id: u16, object: u64, key: u64, offset: u64, size: u32, flags: u32, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(offset.to_le_bytes());
    p.extend(ptr(1)); // Irp
    p.extend(ptr(object));
    p.extend(ptr(key));
    p.extend(9u32.to_le_bytes());
    p.extend(size.to_le_bytes());
    p.extend(flags.to_le_bytes());
    p.extend(0u32.to_le_bytes()); // ExtraFlags
    event(id, 1, ts, p)
}

fn close(object: u64, key: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(1));
    p.extend(ptr(object));
    p.extend(ptr(key));
    p.extend(9u32.to_le_bytes());
    event(14, 1, ts, p)
}

fn path_op(id: u16, object: u64, key: u64, path: &str, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(1));
    p.extend(ptr(object));
    p.extend(ptr(key));
    p.extend(ptr(0)); // ExtraInformation
    p.extend(9u32.to_le_bytes());
    p.extend(10u32.to_le_bytes()); // InfoClass
    p.extend(wstr(path));
    event(id, 1, ts, p)
}

fn worker() -> Worker {
    let mut st = State::new(DosDevices::from_pairs(
        vec![(r"\Device\HarddiskVolume3".into(), "C:".into())],
        None,
    ));
    st.processes
        .on_start(tracer_engine::state::process::ProcInfo {
            pid: PID,
            ppid: 1,
            name: "tester.exe".into(),
            path: None,
            create_time: 1,
            exited_at: None,
        });
    Worker::new(WorkerConfig::default(), st)
}

fn feed(w: &mut Worker, evs: Vec<OwnedEvent>) -> Vec<Event> {
    let mut out = Vec::new();
    for e in evs {
        w.handle(&e, &mut |o| {
            if let Output::Event(e) = o {
                out.push(e);
            }
        });
    }
    out
}

#[test]
fn operation_end_layout_assumption_matches_the_manifest() {
    // `Worker::handle` peeks at the first pointer-sized bytes of OperationEnd as the Irp.
    let s = manifest_schema(&KERNEL_FILE.guid, 24, None)
        .unwrap_or_else(|e| panic!("manifest_schema failed: {e:?}"));
    assert_eq!(s.props[0].name, "Irp");
    assert_eq!(s.props[0].in_type as i32, windows_pointer_in_type());
    assert!(s.props.iter().any(|p| p.name == "Status"));
}

fn windows_pointer_in_type() -> i32 {
    16 // TDH_INTYPE_POINTER
}

#[test]
fn create_write_read_rename_delete_lifecycle_through_real_tdh() {
    let mut w = worker();
    let a = format!(r"{NT_DIR}\a.txt");
    let b = format!(r"{NT_DIR}\b.txt");
    let evs = vec![
        create(12, 0x10, 0xA, &a, 0x0200_0060, 100),
        create(30, 0x10, 0xA, &a, 0x0200_0060, 101),
        op_end(0x10, 0, 2, 110),
        io(16, 0xA, 0x5, 0, 10_000, 0, 120),
        io(15, 0xA, 0x5, 0, 10_000, 0, 130),
        path_op(27, 0xA, 0x5, &b, 140),
        io(16, 0xA, 0x5, 10_000, 100, 0x3, 150), // paging + nocache, after the rename
        path_op(26, 0xA, 0x5, &b, 160),
        close(0xA, 0x5, 170),
        io(15, 0xA, 0x5, 0, 1, 0, 180), // after Close: must be unresolved...
    ];
    let out = feed(&mut w, evs);
    let ops: Vec<_> = out
        .iter()
        .map(|e| (e.op, e.path.clone().unwrap_or_default()))
        .collect();
    assert_eq!(
        ops,
        [
            (Op::Create, r"C:\Users\x\tmp\a.txt".to_string()),
            (Op::Write, r"C:\Users\x\tmp\a.txt".to_string()),
            (Op::Read, r"C:\Users\x\tmp\a.txt".to_string()),
            (Op::Rename, r"C:\Users\x\tmp\b.txt".to_string()),
            (Op::Write, r"C:\Users\x\tmp\b.txt".to_string()),
            (Op::Delete, r"C:\Users\x\tmp\b.txt".to_string()),
            // ...unless the FileKey still knows the file (it does: learned from earlier I/O)
            (Op::Read, r"C:\Users\x\tmp\b.txt".to_string()),
        ]
    );
    assert!(out.iter().all(|e| e.kind == Kind::File && e.pid == PID));
    assert!(
        out.iter()
            .all(|e| e.process.as_deref() == Some("tester.exe"))
    );
    assert_eq!(out[0].detail["status_name"], json!("SUCCESS"));
    assert_eq!(out[0].detail["result"], json!("created"));
    assert_eq!(out[3].detail["old_path"], json!(r"C:\Users\x\tmp\a.txt"));
    assert_eq!(out[4].detail["paging"], json!(true));
    assert_eq!(out[4].detail["offset"], json!(10_000));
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
    assert_eq!(w.state.sizes().objects, 0, "Close evicted the FileObject");
}

#[test]
fn operation_end_without_a_create_is_skipped_before_decoding() {
    let mut w = worker();
    let out = feed(&mut w, vec![op_end(0x99, 0, 0, 1), op_end(0x98, 0, 0, 2)]);
    assert!(out.is_empty());
    assert_eq!(w.stats.op_end_skipped, 2);
    assert_eq!(w.stats.decoded, 0, "no TDH work for skipped events");
    assert_eq!(w.stats.schema_cache.misses, 0);
}

#[test]
fn failed_open_is_reported_with_its_status() {
    let mut w = worker();
    let out = feed(
        &mut w,
        vec![
            create(
                12,
                0x20,
                0xB,
                &format!(r"{NT_DIR}\nope.txt"),
                0x0100_0000,
                10,
            ),
            op_end(0x20, 0xC000_0034, 0, 12),
        ],
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].op, Op::Open);
    assert_eq!(out[0].detail["status_name"], json!("OBJECT_NAME_NOT_FOUND"));
    assert_eq!(w.state.sizes().objects, 0);
}

#[test]
fn out_of_order_close_then_create_through_real_tdh() {
    let mut w = worker();
    let name = format!(r"{NT_DIR}\late.txt");
    let out = feed(
        &mut w,
        vec![
            close(0xC, 0x6, 500),
            create(12, 0x30, 0xC, &name, 0x0100_0000, 400),
            op_end(0x30, 0, 1, 410),
            io(15, 0xC, 0, 0, 1, 0, 420),
        ],
    );
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].op, Op::Open, "the late Create is still reported");
    assert!(
        out[1].unresolved,
        "but it must not have been added back to the table"
    );
}

#[test]
fn many_files_stay_within_the_cap() {
    let mut st = State::with_file_cap(
        DosDevices::from_pairs(vec![(r"\Device\HarddiskVolume3".into(), "C:".into())], None),
        100,
    );
    st.processes
        .on_start(tracer_engine::state::process::ProcInfo {
            pid: PID,
            ppid: 1,
            name: "tester.exe".into(),
            path: None,
            create_time: 1,
            exited_at: None,
        });
    let mut w = Worker::new(WorkerConfig::default(), st);
    for i in 0..1000u64 {
        // creates that are never closed (e.g. their Close was lost)
        feed(
            &mut w,
            vec![create(
                12,
                i + 1,
                0x1000 + i,
                &format!(r"{NT_DIR}\f{i}"),
                0x0100_0000,
                i as i64,
            )],
        );
        feed(&mut w, vec![op_end(i + 1, 0, 1, i as i64 + 1)]);
    }
    let s = w.state.sizes();
    assert_eq!(s.objects, 100);
    assert_eq!(s.evictions, 900);
    assert!(s.interned <= 1100, "interned={}", s.interned);
}
