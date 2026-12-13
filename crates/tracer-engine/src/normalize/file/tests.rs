use super::*;
use crate::state::process::ProcInfo;
use etw_core::provider::KERNEL_FILE;
use etw_core::tdh::Value as V;
use etw_core::winutil::DosDevices;
use std::time::Duration;

fn st() -> State {
    let mut s = State::new(DosDevices::from_pairs(
        vec![(r"\Device\HarddiskVolume3".into(), "C:".into())],
        None,
    ));
    s.processes.on_start(ProcInfo {
        pid: 100,
        ppid: 1,
        name: "app.exe".into(),
        path: None,
        create_time: 1,
        exited_at: None,
    });
    s
}

fn ev(id: u16, ts: i64) -> OwnedEvent {
    OwnedEvent::synthetic(KERNEL_FILE.guid, id, 1, 100, 7, ts)
}

fn dec(props: Vec<(&str, V)>) -> Decoded {
    Decoded {
        props: props.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        consumed: 0,
    }
}

const NT: &str = r"\Device\HarddiskVolume3\Users\x\a.txt";
const DOS: &str = r"C:\Users\x\a.txt";

fn create_props(irp: u64, object: u64, name: &str, options: u64) -> Decoded {
    dec(vec![
        ("Irp", V::Pointer(irp)),
        ("FileObject", V::Pointer(object)),
        ("CreateOptions", V::Unsigned(options)),
        ("CreateAttributes", V::Unsigned(0x80)),
        ("ShareAccess", V::Unsigned(3)),
        ("FileName", V::Str(name.into())),
    ])
}

fn end_props(irp: u64, status: u32, info: u64) -> Decoded {
    dec(vec![
        ("Irp", V::Pointer(irp)),
        ("ExtraInformation", V::Pointer(info)),
        ("Status", V::Unsigned(u64::from(status))),
    ])
}

fn io_props(object: u64, key: u64, offset: u64, size: u64, flags: u64) -> Decoded {
    dec(vec![
        ("ByteOffset", V::Unsigned(offset)),
        ("Irp", V::Pointer(1)),
        ("FileObject", V::Pointer(object)),
        ("FileKey", V::Pointer(key)),
        ("IOSize", V::Unsigned(size)),
        ("IOFlags", V::Unsigned(flags)),
    ])
}

fn run(s: &mut State, id: u16, ts: i64, d: &Decoded) -> Option<Event> {
    normalize(&ev(id, ts), d, s, Instant::now())
}

fn drain(s: &mut State) -> Vec<Event> {
    std::mem::take(&mut s.queue)
}

#[test]
fn successful_open_is_one_event_with_status_and_resolved_process() {
    let mut s = st();
    assert!(
        run(
            &mut s,
            EVT_CREATE,
            1000,
            &create_props(0x10, 0xA, NT, 0x0100_0000)
        )
        .is_none()
    );
    let e = run(&mut s, EVT_OPERATION_END, 1500, &end_props(0x10, 0, 1)).unwrap();
    assert_eq!((e.kind, e.op, e.pid, e.tid), (Kind::File, Op::Open, 100, 7));
    assert_eq!(e.process.as_deref(), Some("app.exe"));
    assert_eq!(e.path.as_deref(), Some(DOS));
    assert_eq!(e.ts, 1000, "event time is the start of the operation");
    assert_eq!(e.detail["status"], json!("0x00000000"));
    assert_eq!(e.detail["status_name"], json!("SUCCESS"));
    assert_eq!(e.detail["result"], json!("opened"));
    assert_eq!(e.detail["disposition"], json!("open"));
    assert_eq!(e.detail["duration_us"], json!(50));
    assert!(!e.unresolved);
    assert!(s.files.pending.is_empty());
}

#[test]
fn new_file_is_op_create_whichever_signal_comes_first() {
    // 30 seen before the End: marks the pending create.
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0200_0000),
    );
    run(
        &mut s,
        EVT_CREATE_NEW_FILE,
        11,
        &create_props(0x10, 0xA, NT, 0x0200_0000),
    );
    assert_eq!(
        s.files.pending.len(),
        1,
        "30 must not start a second pending create"
    );
    let e = run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, 2)).unwrap();
    assert_eq!(
        (e.op, e.detail["result"].clone()),
        (Op::Create, json!("created"))
    );
    assert_eq!(e.detail["disposition"], json!("create"));

    // Observed real order: End first (Information = FILE_CREATED), 30 afterwards.
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0200_0000),
    );
    let e = run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, 2)).unwrap();
    assert_eq!(e.op, Op::Create);
}

#[test]
fn real_new_file_sequence_yields_exactly_one_event() {
    // Create, End, CreateNewFile, End: all with the same Irp (as captured on this machine).
    let mut s = st();
    let mut events = Vec::new();
    for (id, d) in [
        (EVT_CREATE, create_props(0x10, 0xA, NT, 0x0200_0000)),
        (EVT_OPERATION_END, end_props(0x10, 0, 2)),
        (
            EVT_CREATE_NEW_FILE,
            create_props(0x10, 0xA, NT, 0x0200_0000),
        ),
        (EVT_OPERATION_END, end_props(0x10, 0, 2)),
    ] {
        events.extend(run(&mut s, id, 10, &d));
    }
    events.extend(drain(&mut s));
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].op, Op::Create);
    assert!(
        s.files.pending.is_empty(),
        "the late 30 must not leave a pending create behind"
    );
}

#[test]
fn thirty_arriving_before_its_create_is_ignored_but_information_still_says_created() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE_NEW_FILE,
        9,
        &create_props(0x10, 0xA, NT, 0x0200_0000),
    );
    assert!(s.files.pending.is_empty());
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0200_0000),
    );
    let e = run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, 2)).unwrap();
    assert_eq!(e.op, Op::Create);
}

#[test]
fn open_of_an_existing_file_or_overwrite_is_op_open() {
    for (info, result) in [(1u64, "opened"), (3, "overwritten"), (0, "superseded")] {
        let mut s = st();
        run(
            &mut s,
            EVT_CREATE,
            10,
            &create_props(0x10, 0xA, NT, 0x0100_0000),
        );
        let e = run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, info)).unwrap();
        assert_eq!(e.op, Op::Open, "information {info}");
        assert_eq!(e.detail["result"], json!(result));
    }
}

#[test]
fn failed_create_with_information_two_is_not_a_create() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0200_0000),
    );
    let e = run(
        &mut s,
        EVT_OPERATION_END,
        20,
        &end_props(0x10, 0xC000_0035, 2),
    )
    .unwrap();
    assert_eq!(e.op, Op::Open);
    assert_eq!(e.detail["status_name"], json!("OBJECT_NAME_COLLISION"));
}

#[test]
fn failed_open_reports_the_status_and_forgets_the_file_object() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    let e = run(
        &mut s,
        EVT_OPERATION_END,
        20,
        &end_props(0x10, 0xC000_0034, 0),
    )
    .unwrap();
    assert_eq!(e.op, Op::Open);
    assert_eq!(e.detail["status"], json!("0xc0000034"));
    assert_eq!(e.detail["status_name"], json!("OBJECT_NAME_NOT_FOUND"));
    assert!(
        e.detail.get("result").is_none(),
        "no 'result' for a failed create"
    );
    assert_eq!(
        s.sizes().objects,
        0,
        "no Close will come for a failed create"
    );
}

#[test]
fn every_requested_status_has_a_name() {
    for (code, name) in [
        (0x0, "SUCCESS"),
        (0xC000_0034, "OBJECT_NAME_NOT_FOUND"),
        (0xC000_003A, "OBJECT_PATH_NOT_FOUND"),
        (0xC000_0022, "ACCESS_DENIED"),
        (0xC000_0043, "SHARING_VIOLATION"),
    ] {
        assert_eq!(status_name(code), Some(name));
    }
    assert_eq!(status_name(0xC123_4567), None);
    assert!(is_error(0xC000_0001) && !is_error(0x8000_0005) && !is_error(0));
}

#[test]
fn unknown_status_has_hex_but_no_name() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    let e = run(
        &mut s,
        EVT_OPERATION_END,
        20,
        &end_props(0x10, 0xC123_4567, 0),
    )
    .unwrap();
    assert_eq!(e.detail["status"], json!("0xc1234567"));
    assert!(e.detail.get("status_name").is_none());
}

#[test]
fn operation_end_without_a_pending_create_is_dropped() {
    let mut s = st();
    assert!(run(&mut s, EVT_OPERATION_END, 10, &end_props(0x99, 0, 0)).is_none());
}

#[test]
fn pending_create_times_out_with_null_status() {
    let mut s = st();
    let t = Instant::now();
    normalize(
        &ev(EVT_CREATE, 10),
        &create_props(0x10, 0xA, NT, 0x0100_0000),
        &mut s,
        t,
    );
    s.maintain(t + Duration::from_secs(2));
    assert!(drain(&mut s).is_empty(), "not yet");
    s.maintain(t + Duration::from_secs(6));
    let out = drain(&mut s);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].detail["status"], Value::Null);
    assert!(out[0].detail.get("duration_us").is_none());
    assert_eq!(out[0].path.as_deref(), Some(DOS));
}

#[test]
fn end_arriving_before_its_create_leaves_the_create_to_time_out() {
    let mut s = st();
    let t = Instant::now();
    // Out of order: the End (different CPU buffer) shows up first and is dropped...
    assert!(
        normalize(
            &ev(EVT_OPERATION_END, 20),
            &end_props(0x10, 0, 1),
            &mut s,
            t
        )
        .is_none()
    );
    // ...then the Create: it must not be lost, only reported without a status.
    normalize(
        &ev(EVT_CREATE, 10),
        &create_props(0x10, 0xA, NT, 0x0100_0000),
        &mut s,
        t,
    );
    s.maintain(t + Duration::from_secs(6));
    let out = drain(&mut s);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].detail["status"], Value::Null);
}

#[test]
fn flush_pending_emits_everything_at_end_of_input() {
    let mut s = st();
    let t = Instant::now();
    for irp in 1..=3u64 {
        normalize(
            &ev(EVT_CREATE, 10),
            &create_props(irp, irp, NT, 0x0100_0000),
            &mut s,
            t,
        );
    }
    s.flush_pending(t);
    assert_eq!(drain(&mut s).len(), 3);
    assert!(s.files.pending.is_empty());
}

#[test]
fn irp_reuse_reports_the_earlier_create_with_unknown_status() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    run(
        &mut s,
        EVT_CREATE,
        20,
        &create_props(0x10, 0xB, r"\Device\HarddiskVolume3\b", 0x0100_0000),
    );
    let flushed = drain(&mut s);
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].path.as_deref(), Some(DOS));
    assert_eq!(flushed[0].detail["status"], Value::Null);
    let e = run(&mut s, EVT_OPERATION_END, 30, &end_props(0x10, 0, 1)).unwrap();
    assert_eq!(e.path.as_deref(), Some(r"C:\b"));
}

#[test]
fn read_and_write_resolve_paths_and_carry_offset_and_size() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    let w = run(&mut s, EVT_WRITE, 20, &io_props(0xA, 0x5, 4096, 512, 0)).unwrap();
    assert_eq!(
        (w.op, w.path.as_deref(), w.unresolved),
        (Op::Write, Some(DOS), false)
    );
    assert_eq!(
        (w.detail["offset"].clone(), w.detail["size"].clone()),
        (json!(4096), json!(512))
    );
    assert!(w.detail.get("paging").is_none());
    let r = run(&mut s, EVT_READ, 30, &io_props(0xA, 0x5, 0, 100, 0)).unwrap();
    assert_eq!((r.op, r.path.as_deref()), (Op::Read, Some(DOS)));
}

#[test]
fn paging_and_nocache_io_are_flagged() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    let w = run(
        &mut s,
        EVT_WRITE,
        20,
        &io_props(0xA, 0x5, 0, 4096, IRP_PAGING_IO | IRP_NOCACHE),
    )
    .unwrap();
    assert_eq!(w.detail["paging"], json!(true));
    assert_eq!(w.detail["no_cache"], json!(true));
    assert_eq!(w.detail["flags"], json!("0x3"));
}

#[test]
fn unknown_file_object_is_unresolved_with_the_raw_pointer() {
    let mut s = st();
    let r = run(&mut s, EVT_READ, 10, &io_props(0xBEEF, 0x9, 0, 1, 0)).unwrap();
    assert!(r.unresolved && r.path.is_none());
    assert_eq!(r.detail["file_object"], json!("0xbeef"));
}

#[test]
fn file_key_from_name_create_resolves_a_file_opened_before_tracing() {
    let mut s = st();
    run(
        &mut s,
        EVT_NAME_CREATE,
        5,
        &dec(vec![
            ("FileKey", V::Pointer(0x5)),
            ("FileName", V::Str(NT.into())),
        ]),
    );
    let r = run(&mut s, EVT_READ, 10, &io_props(0xBEEF, 0x5, 0, 1, 0)).unwrap();
    assert!(!r.unresolved);
    assert_eq!(r.path.as_deref(), Some(DOS));
    run(
        &mut s,
        EVT_NAME_DELETE,
        11,
        &dec(vec![("FileKey", V::Pointer(0x5))]),
    );
    assert!(
        run(&mut s, EVT_READ, 12, &io_props(0xBEEF, 0x5, 0, 1, 0))
            .unwrap()
            .unresolved
    );
}

#[test]
fn a_resolved_io_teaches_the_key_so_a_later_object_resolves() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    run(&mut s, EVT_READ, 11, &io_props(0xA, 0x5, 0, 1, 0)).unwrap();
    run(
        &mut s,
        EVT_CLOSE,
        12,
        &dec(vec![("FileObject", V::Pointer(0xA))]),
    );
    let r = run(&mut s, EVT_READ, 13, &io_props(0xB, 0x5, 0, 1, 0)).unwrap();
    assert_eq!(
        r.path.as_deref(),
        Some(DOS),
        "different FileObject, same FileKey"
    );
}

#[test]
fn close_evicts_the_entry() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    assert_eq!(s.sizes().objects, 1);
    assert!(
        run(
            &mut s,
            EVT_CLOSE,
            20,
            &dec(vec![("FileObject", V::Pointer(0xA))])
        )
        .is_none()
    );
    assert_eq!(s.sizes().objects, 0);
    assert!(
        run(&mut s, EVT_READ, 21, &io_props(0xA, 0, 0, 1, 0))
            .unwrap()
            .unresolved
    );
}

#[test]
fn close_before_a_late_older_create_does_not_resurrect_the_object() {
    let mut s = st();
    // Delivery order: Close(ts=100), then Create(ts=50), then its End(ts=60).
    run(
        &mut s,
        EVT_CLOSE,
        100,
        &dec(vec![("FileObject", V::Pointer(0xA))]),
    );
    run(
        &mut s,
        EVT_CREATE,
        50,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    assert_eq!(
        s.sizes().objects,
        0,
        "stale Create must not enter the table"
    );
    let e = run(&mut s, EVT_OPERATION_END, 60, &end_props(0x10, 0, 1)).unwrap();
    assert_eq!(
        e.path.as_deref(),
        Some(DOS),
        "the operation itself is still reported"
    );
    // A genuinely newer open of the same FileObject address works again.
    run(
        &mut s,
        EVT_CREATE,
        200,
        &create_props(0x11, 0xA, NT, 0x0100_0000),
    );
    assert_eq!(s.sizes().objects, 1);
}

#[test]
fn write_arriving_before_its_create_is_unresolved_but_not_fatal() {
    let mut s = st();
    let w = run(&mut s, EVT_WRITE, 5, &io_props(0xA, 0x5, 0, 10, 0)).unwrap();
    assert!(w.unresolved);
    run(
        &mut s,
        EVT_CREATE,
        1,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    assert!(
        !run(&mut s, EVT_WRITE, 6, &io_props(0xA, 0x5, 0, 10, 0))
            .unwrap()
            .unresolved
    );
}

fn path_props(object: u64, key: u64, path: &str) -> Decoded {
    dec(vec![
        ("Irp", V::Pointer(1)),
        ("FileObject", V::Pointer(object)),
        ("FileKey", V::Pointer(key)),
        ("InfoClass", V::Unsigned(10)),
        ("FilePath", V::Str(path.into())),
    ])
}

#[test]
fn rename_reports_new_and_old_path_and_updates_the_table() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0000),
    );
    let e = run(
        &mut s,
        EVT_RENAME_PATH,
        20,
        &path_props(0xA, 0x5, r"\Device\HarddiskVolume3\Users\x\b.txt"),
    )
    .unwrap();
    assert_eq!(e.op, Op::Rename);
    assert_eq!(e.path.as_deref(), Some(r"C:\Users\x\b.txt"));
    assert_eq!(e.detail["old_path"], json!(DOS));
    let w = run(&mut s, EVT_WRITE, 30, &io_props(0xA, 0x5, 0, 1, 0)).unwrap();
    assert_eq!(
        w.path.as_deref(),
        Some(r"C:\Users\x\b.txt"),
        "later I/O sees the new name"
    );
}

#[test]
fn delete_and_link_use_the_event_path() {
    let mut s = st();
    let d = run(&mut s, EVT_DELETE_PATH, 10, &path_props(0xA, 0x5, NT)).unwrap();
    assert_eq!(
        (d.op, d.path.as_deref(), d.unresolved),
        (Op::Delete, Some(DOS), false)
    );
    let l = run(&mut s, EVT_SET_LINK_PATH, 11, &path_props(0xA, 0x5, NT)).unwrap();
    assert_eq!(l.op, Op::Link);
}

#[test]
fn delete_without_any_path_is_unresolved() {
    let mut s = st();
    let d = run(
        &mut s,
        EVT_DELETE_PATH,
        10,
        &dec(vec![("FileObject", V::Pointer(0xA))]),
    )
    .unwrap();
    assert!(d.unresolved && d.path.is_none());
}

#[test]
fn malformed_events_are_ignored_not_panicked_on() {
    let mut s = st();
    for id in [10u16, 11, 12, 14, 15, 16, 24, 26, 27, 28, 30] {
        assert!(run(&mut s, id, 1, &dec(vec![])).is_none(), "id {id}");
    }
    assert!(drain(&mut s).is_empty());
}

#[test]
fn disposition_names() {
    assert_eq!(disposition_name(0x0100_0000), Some("open"));
    assert_eq!(disposition_name(0x0200_0021), Some("create"));
    assert_eq!(disposition_name(0x0500_0000), Some("overwrite_if"));
    assert_eq!(disposition_name(0x0900_0000), None);
}

#[test]
fn delete_on_close_open_becomes_a_delete_when_the_object_is_closed() {
    let mut s = st();
    // `del`: open with FILE_DELETE_ON_CLOSE (0x1000), then close.
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_1040),
    );
    let open = run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, 1)).unwrap();
    assert_eq!(open.op, Op::Open);
    assert_eq!(open.detail["delete_on_close"], json!(true));
    let del = run(
        &mut s,
        EVT_CLOSE,
        30,
        &dec(vec![("FileObject", V::Pointer(0xA))]),
    )
    .unwrap();
    assert_eq!(
        (del.op, del.path.as_deref(), del.ts),
        (Op::Delete, Some(DOS), 30)
    );
    assert_eq!(del.detail["via"], json!("delete_on_close"));
    assert_eq!(del.process.as_deref(), Some("app.exe"));
}

#[test]
fn failed_delete_on_close_open_never_reports_a_delete() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_1040),
    );
    run(
        &mut s,
        EVT_OPERATION_END,
        20,
        &end_props(0x10, 0xC000_0022, 0),
    )
    .unwrap();
    assert!(
        run(
            &mut s,
            EVT_CLOSE,
            30,
            &dec(vec![("FileObject", V::Pointer(0xA))])
        )
        .is_none()
    );
}

#[test]
fn ordinary_close_reports_nothing() {
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, NT, 0x0100_0040),
    );
    run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, 1));
    assert!(
        run(
            &mut s,
            EVT_CLOSE,
            30,
            &dec(vec![("FileObject", V::Pointer(0xA))])
        )
        .is_none()
    );
}

#[test]
fn stale_end_of_a_previous_operation_does_not_complete_a_reused_irp() {
    let mut s = st();
    // Previous op on Irp 0x10 already finished; its SECOND End (ts 150) is delivered late, after
    // the next Create of the same Irp (ts 200).
    run(
        &mut s,
        EVT_CREATE,
        200,
        &create_props(0x10, 0xB, NT, 0x0100_0000),
    );
    assert!(run(&mut s, EVT_OPERATION_END, 150, &end_props(0x10, 0, 2)).is_none());
    assert!(
        s.files.pending.contains(0x10),
        "the new create is still waiting for ITS end"
    );
    let e = run(&mut s, EVT_OPERATION_END, 210, &end_props(0x10, 0, 1)).unwrap();
    assert_eq!(
        (e.op, e.detail["result"].clone()),
        (Op::Open, json!("opened"))
    );
}

#[test]
fn directory_paths_have_no_trailing_backslash_but_drive_roots_keep_theirs() {
    assert_eq!(clean_path(r"C:\dir\".into()), r"C:\dir");
    assert_eq!(clean_path(r"C:\".into()), r"C:\");
    assert_eq!(clean_path(r"C:\a\b.txt".into()), r"C:\a\b.txt");
    let mut s = st();
    run(
        &mut s,
        EVT_CREATE,
        10,
        &create_props(0x10, 0xA, r"\Device\HarddiskVolume3\Users\x\", 0x0100_0000),
    );
    let e = run(&mut s, EVT_OPERATION_END, 20, &end_props(0x10, 0, 1)).unwrap();
    assert_eq!(e.path.as_deref(), Some(r"C:\Users\x"));
}
