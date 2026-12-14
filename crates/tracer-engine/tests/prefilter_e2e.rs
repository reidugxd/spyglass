//! The process filter runs BEFORE TDH decoding (CLAUDE.md 5.8): events of known, unselected
//! processes are skipped without any decode work. Real TDH, hand-built payloads, no admin.

use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use etw_core::record::OwnedEvent;
use etw_core::tdh::manifest_events;
use etw_core::winutil::DosDevices;
use std::sync::Arc;
use tracer_engine::filter::{PathFilter, ProcFilter};
use tracer_engine::model::{Event, Op};
use tracer_engine::pipeline::{Output, ScopeUpdates, Worker, WorkerConfig};
use tracer_engine::state::State;
use tracer_engine::state::process::ProcInfo;

const A: u32 = 1000; // selected: tester.exe
const B: u32 = 2000; // known, not selected: other.exe
const NT: &str = r"\Device\HarddiskVolume3\Users\x";

fn wstr(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn ptr(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

fn file_event(id: u16, version: u8, pid: u32, ts: i64, payload: Vec<u8>) -> OwnedEvent {
    let mut e = OwnedEvent::synthetic(KERNEL_FILE.guid, id, version, pid, 9, ts);
    e.user_data = payload;
    e.header.EventDescriptor.Task = id;
    e
}

fn file_create(pid: u32, irp: u64, object: u64, name: &str, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(irp));
    p.extend(ptr(object));
    p.extend(9u32.to_le_bytes());
    p.extend(0x0100_0000u32.to_le_bytes());
    p.extend(0x80u32.to_le_bytes());
    p.extend(3u32.to_le_bytes());
    p.extend(wstr(name));
    file_event(12, 1, pid, ts, p)
}

fn file_end(pid: u32, irp: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(irp));
    p.extend(ptr(1)); // information: opened
    p.extend(0u32.to_le_bytes());
    file_event(24, 0, pid, ts, p)
}

fn file_write(pid: u32, object: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(0u64.to_le_bytes());
    p.extend(ptr(1));
    p.extend(ptr(object));
    p.extend(ptr(7));
    p.extend(9u32.to_le_bytes());
    p.extend(10u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    file_event(16, 1, pid, ts, p)
}

fn reg_open(pid: u32, key: u64, rel: &str, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(0xED50));
    p.extend(ptr(key));
    p.extend(0u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(wstr(""));
    p.extend(wstr(rel));
    let mut e = OwnedEvent::synthetic(KERNEL_REGISTRY.guid, 2, 0, pid, 9, ts);
    e.header.EventDescriptor = manifest_events(&KERNEL_REGISTRY.guid)
        .unwrap()
        .into_iter()
        .find(|d| d.Id == 2 && d.Version == 0)
        .unwrap();
    e.user_data = p;
    e
}

/// Kernel-Process ProcessStart v4.
fn proc_start(pid: u32, ppid: u32, image: &str, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(pid.to_le_bytes());
    p.extend(7u64.to_le_bytes());
    p.extend((133_800_000_000_000_000i64 + i64::from(pid)).to_le_bytes());
    p.extend(ppid.to_le_bytes());
    p.extend(3u64.to_le_bytes());
    p.extend(1u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(1u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend([1u8, 1, 0, 0, 0, 0, 0, 16, 0, 0x30, 0, 0]);
    p.extend(wstr(image));
    p.extend(0u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(wstr(""));
    p.extend(wstr(""));
    p.extend(0u32.to_le_bytes());
    let mut e = OwnedEvent::synthetic(KERNEL_PROCESS.guid, 1, 4, ppid, 9, ts);
    e.header.EventDescriptor.Task = 1;
    e.header.EventDescriptor.Opcode = 1;
    e.user_data = p;
    e
}

fn state() -> State {
    let mut st = State::new(DosDevices::from_pairs(
        vec![(r"\Device\HarddiskVolume3".into(), "C:".into())],
        None,
    ))
    .with_user_sid("S-1-5-21-1-2-3-1001");
    for (pid, ppid, name) in [(A, 1, "tester.exe"), (B, 1, "other.exe")] {
        st.processes.on_start(ProcInfo {
            pid,
            ppid,
            name: name.into(),
            path: None,
            create_time: u64::from(pid),
            exited_at: None,
        });
    }
    st
}

fn worker(procs: &[&str], children: bool, path: Option<&str>) -> Worker {
    Worker::new(
        WorkerConfig {
            filter: ProcFilter::new(procs),
            children,
            path: PathFilter::new(path),
            ..WorkerConfig::default()
        },
        state(),
    )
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

fn mixed_file_traffic() -> Vec<OwnedEvent> {
    let mut v = Vec::new();
    for i in 0..10u64 {
        let pid = if i % 2 == 0 { A } else { B };
        v.push(file_create(
            pid,
            0x10 + i,
            0x100 + i,
            &format!(r"{NT}\f{i}.txt"),
            i as i64 * 10,
        ));
        v.push(file_end(pid, 0x10 + i, i as i64 * 10 + 1));
        v.push(file_write(pid, 0x100 + i, i as i64 * 10 + 2));
    }
    v
}

#[test]
fn events_of_known_unselected_processes_are_skipped_before_decoding() {
    let mut w = worker(&["tester.exe"], false, None);
    let out = feed(&mut w, mixed_file_traffic());
    assert!(
        out.iter()
            .all(|e| e.pid == A && e.process.as_deref() == Some("tester.exe"))
    );
    assert_eq!(out.len(), 10, "5 opens + 5 writes of tester.exe");
    assert_eq!(w.stats.received, 30);
    assert_eq!(w.stats.skipped_prefilter, 15, "all 15 events of other.exe");
    assert_eq!(w.stats.decoded, 15, "TDH ran only for the selected process");
    assert_eq!(w.stats.decode_errors + w.stats.no_schema, 0);
}

#[test]
fn without_a_filter_nothing_is_skipped() {
    let mut w = worker(&[], false, None);
    feed(&mut w, mixed_file_traffic());
    // 10 creates + 10 ends (each has its pending create) + 10 writes, all decoded.
    assert_eq!((w.stats.skipped_prefilter, w.stats.decoded), (0, 30));
}

#[test]
fn registry_events_of_other_processes_are_skipped_too() {
    let mut w = worker(&["tester.exe"], false, None);
    let out = feed(
        &mut w,
        vec![
            reg_open(A, 0x10, r"\REGISTRY\MACHINE\SOFTWARE\A", 1),
            reg_open(B, 0x11, r"\REGISTRY\MACHINE\SOFTWARE\B", 2),
            reg_open(B, 0x12, r"\REGISTRY\MACHINE\SOFTWARE\B2", 3),
        ],
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].path.as_deref(), Some(r"HKLM\SOFTWARE\A"));
    assert_eq!((w.stats.skipped_prefilter, w.stats.decoded), (2, 1));
    assert_eq!(
        w.state.key_sizes().keys,
        1,
        "tables learn only from the selected process"
    );
}

#[test]
fn process_events_are_never_skipped_and_keep_the_table_current() {
    let mut w = worker(&["tester.exe"], false, None);
    // other.exe's own Start event must still be decoded (it names the process for later events).
    let out = feed(
        &mut w,
        vec![proc_start(
            3000,
            B,
            "\\Device\\HarddiskVolume3\\x\\third.exe",
            5,
        )],
    );
    assert!(out.is_empty(), "not selected, so not printed");
    assert_eq!(w.stats.skipped_prefilter, 0);
    assert_eq!(w.stats.decoded, 1);
    assert_eq!(w.state.processes.lookup(3000).unwrap().name, "third.exe");
}

#[test]
fn an_unknown_pid_is_decoded_because_we_cannot_tell() {
    let mut w = worker(&["tester.exe"], false, None);
    let out = feed(
        &mut w,
        vec![
            file_create(777, 1, 1, &format!(r"{NT}\u.txt"), 1),
            file_end(777, 1, 2),
        ],
    );
    assert_eq!(w.stats.skipped_prefilter, 0);
    assert_eq!(w.stats.decoded, 2);
    assert!(
        out.is_empty(),
        "decoded, but the (unnamed) process is not selected: filtered afterwards"
    );
    assert_eq!(w.stats.filtered_out, 1);
}

#[test]
fn a_late_started_selected_process_is_picked_up_by_its_start_event() {
    let mut w = worker(&["newprog.exe"], false, None);
    let out = feed(
        &mut w,
        vec![
            proc_start(4000, 1, r"\Device\HarddiskVolume3\x\newprog.exe", 1),
            file_create(4000, 1, 0x500, &format!(r"{NT}\n.txt"), 2),
            file_end(4000, 1, 3),
        ],
    );
    assert_eq!(
        w.stats.skipped_prefilter, 0,
        "the Start made pid 4000 selected before its file events"
    );
    assert_eq!(out.iter().filter(|e| e.op == Op::Open).count(), 1);
}

#[test]
fn children_of_a_selected_process_are_selected_with_children_only() {
    let child_traffic = || {
        vec![
            proc_start(5000, A, r"\Device\HarddiskVolume3\x\child.exe", 1),
            file_create(5000, 1, 0x600, &format!(r"{NT}\c.txt"), 2),
            file_end(5000, 1, 3),
        ]
    };
    let mut with = worker(&["tester.exe"], true, None);
    let out = feed(&mut with, child_traffic());
    let names: Vec<_> = out
        .iter()
        .map(|e| e.process.clone().unwrap_or_default())
        .collect();
    assert_eq!(
        names,
        ["child.exe", "child.exe"],
        "the child's Start and its file open"
    );
    assert_eq!(with.stats.skipped_prefilter, 0);

    let mut without = worker(&["tester.exe"], false, None);
    let out = feed(&mut without, child_traffic());
    assert!(out.is_empty(), "without --children the child is a stranger");
    assert_eq!(
        without.stats.skipped_prefilter, 2,
        "its file events were skipped before decoding"
    );
}

#[test]
fn grandchildren_follow_through_the_chain() {
    let mut w = worker(&["tester.exe"], true, None);
    let out = feed(
        &mut w,
        vec![
            proc_start(5000, A, r"\Device\HarddiskVolume3\x\child.exe", 1),
            proc_start(5001, 5000, r"\Device\HarddiskVolume3\x\grand.exe", 2),
            file_create(5001, 1, 0x700, &format!(r"{NT}\g.txt"), 3),
            file_end(5001, 1, 4),
        ],
    );
    assert_eq!(
        out.iter()
            .filter(|e| e.process.as_deref() == Some("grand.exe"))
            .count(),
        2
    );
}

#[test]
fn path_filter_applies_after_correlation() {
    let mut w = worker(&[], false, Some("F2.TXT"));
    let out = feed(&mut w, mixed_file_traffic());
    assert!(!out.is_empty());
    assert!(
        out.iter().all(|e| e
            .path
            .as_deref()
            .is_some_and(|p| p.to_lowercase().contains("f2.txt"))),
        "{out:?}"
    );
    assert!(w.stats.filtered_out > 0);
}

#[test]
fn the_end_of_a_selected_create_is_kept_even_under_another_pid() {
    // Async completion: the OperationEnd is logged under other.exe's PID.
    let mut w = worker(&["tester.exe"], false, None);
    let out = feed(
        &mut w,
        vec![
            file_create(A, 0x77, 0x900, &format!(r"{NT}sync.txt"), 1),
            file_end(B, 0x77, 2),
        ],
    );
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(
        out[0].detail["status_name"], "SUCCESS",
        "must not time out with a null status"
    );
    assert_eq!(w.stats.skipped_prefilter, 0);
}

// ---------------------------------------------------------------- Close under another PID

/// Kernel-File Close v1: Irp, FileObject, FileKey, IssuingThreadId.
fn file_close_v1(pid: u32, object: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(1));
    p.extend(ptr(object));
    p.extend(ptr(7));
    p.extend(9u32.to_le_bytes());
    file_event(14, 1, pid, ts, p)
}

/// Kernel-File Close v0: Irp, ThreadId (a pointer), FileObject, FileKey.
fn file_close_v0(pid: u32, object: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(1));
    p.extend(ptr(9));
    p.extend(ptr(object));
    p.extend(ptr(7));
    file_event(14, 0, pid, ts, p)
}

fn reg_close(pid: u32, key: u64, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(key));
    p.extend(0u32.to_le_bytes());
    p.extend(wstr(""));
    let mut e = OwnedEvent::synthetic(KERNEL_REGISTRY.guid, 13, 0, pid, 9, ts);
    e.user_data = p;
    e
}

fn open_tracked_file(w: &mut Worker, object: u64) {
    feed(
        w,
        vec![
            file_create(A, object, object, &format!(r"{NT}\held{object}.txt"), 1),
            file_end(A, object, 2),
        ],
    );
    assert!(w.state.files.table.lookup(object, None).is_some());
}

#[test]
fn close_layout_assumptions_match_the_manifest() {
    use etw_core::tdh::manifest_schema;
    // The fast path reads the object pointer at a fixed slot without TDH.
    let names = |id: u16, ver: u8, guid| -> Vec<(String, u16)> {
        manifest_schema(guid, id, Some(ver))
            .unwrap()
            .props
            .iter()
            .map(|p| (p.name.clone(), p.in_type))
            .collect()
    };
    let v1 = names(14, 1, &KERNEL_FILE.guid);
    assert_eq!((v1[0].0.as_str(), v1[1].0.as_str()), ("Irp", "FileObject"));
    let v0 = names(14, 0, &KERNEL_FILE.guid);
    assert_eq!(
        (v0[0].0.as_str(), v0[1].0.as_str(), v0[2].0.as_str()),
        ("Irp", "ThreadId", "FileObject")
    );
    let pointer = 16;
    assert!(
        v0[..3].iter().chain(&v1[..2]).all(|(_, t)| *t == pointer),
        "all leading properties are pointers"
    );
    let k = names(13, 0, &KERNEL_REGISTRY.guid);
    assert_eq!((k[0].0.as_str(), k[0].1), ("KeyObject", pointer));
}

#[test]
fn name_delete_layout_matches_the_manifest() {
    use etw_core::tdh::manifest_schema;
    // The NameDelete fast path reads the FileKey as the first pointer of the payload without TDH.
    let schema =
        manifest_schema(&KERNEL_FILE.guid, 11, None).expect("NameDelete is in the manifest");
    assert_eq!(
        (schema.props[0].name.as_str(), schema.props[0].in_type),
        ("FileKey", 16),
        "{:?}",
        schema.props.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
}

#[test]
fn create_carries_no_filekey_so_a_key_is_learned_only_later() {
    use etw_core::tdh::manifest_schema;
    // The M5.1 notes rely on this: no FileKey at Create, so keys cannot be reference-counted from the open.
    let schema = manifest_schema(&KERNEL_FILE.guid, 12, None).expect("Create is in the manifest");
    let names: Vec<&str> = schema.props.iter().map(|p| p.name.as_str()).collect();
    assert!(
        !names.contains(&"FileKey") && names.contains(&"FileObject"),
        "{names:?}"
    );
}

/// Kernel-File NameCreate / NameDelete: FileKey, FileName.
fn file_name_event(id: u16, pid: u32, key: u64, name: &str, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(key));
    p.extend(wstr(name));
    file_event(id, 0, pid, ts, p)
}

#[test]
fn a_name_delete_logged_under_another_pid_still_evicts_the_learned_key() {
    let mut w = worker(&["tester.exe"], false, None);
    feed(
        &mut w,
        vec![file_name_event(10, A, 0x77, &format!(r"{NT}\k.txt"), 1)],
    );
    assert_eq!(
        w.state.sizes().keys,
        1,
        "the followed process learned the key"
    );
    feed(
        &mut w,
        vec![file_name_event(11, B, 0x77, &format!(r"{NT}\k.txt"), 2)],
    );
    assert_eq!(w.state.sizes().keys, 0, "evicted from the raw peek");
    assert_eq!((w.stats.fast_closes, w.stats.skipped_prefilter), (1, 0));
    assert_eq!(w.state.sizes().key_stats.name_delete_hit, 1);
}

#[test]
fn a_file_close_logged_under_another_pid_still_evicts_the_tracked_entry() {
    for close in [
        file_close_v1 as fn(u32, u64, i64) -> OwnedEvent,
        file_close_v0,
    ] {
        let mut w = worker(&["tester.exe"], false, None);
        open_tracked_file(&mut w, 0x500);
        assert_eq!(w.state.sizes().objects, 1);
        // The Close comes from other.exe's context (cache manager / System).
        feed(&mut w, vec![close(B, 0x500, 10)]);
        assert_eq!(w.state.sizes().objects, 0, "the entry must be evicted");
        assert_eq!((w.stats.fast_closes, w.stats.skipped_prefilter), (1, 0));
        let s = w.state.sizes();
        assert_eq!(s.added, s.closed + s.forgotten + s.objects as u64, "{s:?}");
    }
}

#[test]
fn closes_of_unfollowed_objects_leave_no_tombstones_and_no_entries() {
    let mut w = worker(&["tester.exe"], false, None);
    let evs: Vec<_> = (0..50u64)
        .map(|i| file_close_v1(B, 0x9000 + i, i as i64))
        .collect();
    feed(&mut w, evs);
    assert_eq!(
        (
            w.stats.fast_closes,
            w.state.sizes().tombstones,
            w.state.sizes().objects
        ),
        (50, 0, 0)
    );
    assert_eq!(w.stats.decoded, 0, "no TDH work for them");
}

#[test]
fn a_registry_close_logged_under_another_pid_evicts_the_tracked_key() {
    let mut w = worker(&["tester.exe"], false, None);
    feed(
        &mut w,
        vec![reg_open(A, 0x30, r"\REGISTRY\MACHINE\SOFTWARE\Held", 1)],
    );
    assert_eq!(w.state.key_sizes().keys, 1);
    feed(&mut w, vec![reg_close(B, 0x30, 2)]);
    let s = w.state.key_sizes();
    assert_eq!((s.keys, s.closed, w.stats.fast_closes), (0, 1, 1));
    assert_eq!(s.added, s.closed + s.evictions + s.keys as u64);
}

#[test]
fn a_close_of_the_selected_process_still_takes_the_decoded_path() {
    let mut w = worker(&["tester.exe"], false, None);
    open_tracked_file(&mut w, 0x600);
    feed(&mut w, vec![file_close_v1(A, 0x600, 10)]);
    assert_eq!((w.stats.fast_closes, w.state.sizes().objects), (0, 0));
}

#[test]
fn a_truncated_or_unknown_version_close_is_just_skipped() {
    let mut w = worker(&["tester.exe"], false, None);
    let mut short = file_close_v1(B, 0x1, 1);
    short.user_data.truncate(4); // too short to hold the object pointer
    let mut v9 = file_close_v1(B, 0x2, 2);
    v9.header.EventDescriptor.Version = 9;
    feed(&mut w, vec![short, v9]);
    assert_eq!((w.stats.fast_closes, w.stats.skipped_prefilter), (0, 2));
}

fn pids(out: &[Event]) -> Vec<u32> {
    let mut v: Vec<u32> = out.iter().map(|e| e.pid).collect();
    v.sort_unstable();
    v.dedup();
    v
}

#[test]
fn the_selection_can_change_while_the_worker_runs() {
    let mut w = worker(&["tester.exe"], false, None);
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [A]);

    // Switch to the other process: no new worker, no restart, and it is selected at once because
    // the worker already knows every running process.
    w.set_scope(ProcFilter::new(&["other.exe"]), false);
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [B]);

    // Both, then everything (an empty selection), then back to one.
    w.set_scope(ProcFilter::new(&["tester.exe", "other.exe"]), false);
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [A, B]);
    w.set_scope(ProcFilter::default(), false);
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [A, B]);
    w.set_scope(ProcFilter::new(&["tester.exe"]), false);
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [A]);
    assert!(
        w.stats.skipped_prefilter > 0,
        "the pre-decode skip works after a change"
    );
}

#[test]
fn another_thread_changes_the_selection_between_two_events() {
    let mut w = worker(&["tester.exe"], false, None);
    let updates = Arc::new(ScopeUpdates::default());
    w.set_scope_updates(Arc::clone(&updates));
    // Nothing pending: nothing changes.
    w.apply_scope_updates();
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [A]);

    let handle = Arc::clone(&updates);
    std::thread::spawn(move || handle.set(ProcFilter::new(&["other.exe"]), false))
        .join()
        .unwrap();
    // The change takes effect when the worker next looks (the run loop does so before every event).
    w.apply_scope_updates();
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [B]);
    // Applied once: a second look finds nothing new.
    w.apply_scope_updates();
    assert_eq!(pids(&feed(&mut w, mixed_file_traffic())), [B]);
}

#[test]
fn a_newly_selected_process_still_gets_its_name_but_not_the_files_it_opened_earlier() {
    // other.exe opens a file while it is NOT selected; the table does not learn it.
    let mut w = worker(&["tester.exe"], false, None);
    feed(
        &mut w,
        vec![
            file_create(B, 0x1, 0x900, &format!(r"{NT}\early.txt"), 1),
            file_end(B, 0x1, 2),
        ],
    );
    w.set_scope(ProcFilter::new(&["other.exe"]), false);
    let out = feed(&mut w, vec![file_write(B, 0x900, 5)]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].process.as_deref(), Some("other.exe"));
    assert!(
        out[0].unresolved,
        "its earlier open was not seen: unresolved, never guessed"
    );
}

#[test]
fn state_learning_resolves_the_files_a_process_opened_before_it_was_selected() {
    let mut w = worker(&["tester.exe"], false, None);
    w.set_learn_all(true);
    let shown = feed(
        &mut w,
        vec![
            file_create(B, 0x1, 0x900, &format!(r"{NT}\early.txt"), 1),
            file_end(B, 0x1, 2),
            // Not a name-bearing event: still pre-skipped.
            file_write(B, 0x901, 3),
        ],
    );
    assert!(shown.is_empty(), "learned state is never shown");
    assert_eq!(w.stats.learned, 1, "only the Create was decoded");
    assert_eq!(w.stats.skipped_prefilter, 1, "the Write stays pre-skipped");
    w.set_scope(ProcFilter::new(&["other.exe"]), false);
    let out = feed(&mut w, vec![file_write(B, 0x900, 5)]);
    assert_eq!(out.len(), 1);
    assert!(!out[0].unresolved, "the earlier open was learned");
    assert!(
        out[0]
            .path
            .as_deref()
            .is_some_and(|p| p.ends_with("early.txt"))
    );
}
