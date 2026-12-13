//! Kernel-Registry through the REAL TDH with hand-built v0 payloads (no ETW, no elevation).

use etw_core::provider::KERNEL_REGISTRY;
use etw_core::record::OwnedEvent;
use etw_core::tdh::manifest_events;
use etw_core::winutil::DosDevices;
use serde_json::json;
use tracer_engine::model::{Event, Kind, Op};
use tracer_engine::pipeline::{Output, Worker, WorkerConfig};
use tracer_engine::state::State;

const PID: u32 = 4242;
const SID: &str = "S-1-5-21-9-8-7-1001";

fn wstr(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn ptr(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

/// Header with the descriptor TDH expects (taken from the manifest), plus the payload.
fn event(id: u16, ts: i64, payload: Vec<u8>) -> OwnedEvent {
    let mut e = OwnedEvent::synthetic(KERNEL_REGISTRY.guid, id, 0, PID, 9, ts);
    let d = manifest_events(&KERNEL_REGISTRY.guid)
        .unwrap()
        .into_iter()
        .find(|d| d.Id == id && d.Version == 0)
        .expect("descriptor in manifest");
    e.header.EventDescriptor = d;
    e.user_data = payload;
    e
}

fn open(id: u16, base: u64, key: u64, status: u32, disp: u32, rel: &str, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(base));
    p.extend(ptr(key));
    p.extend(status.to_le_bytes());
    p.extend(disp.to_le_bytes());
    p.extend(wstr("")); // BaseName
    p.extend(wstr(rel));
    event(id, ts, p)
}

fn key_event(id: u16, key: u64, status: u32, value: Option<&str>, ts: i64) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(key));
    p.extend(status.to_le_bytes());
    p.extend(wstr("")); // KeyName (empty in real events)
    if let Some(v) = value {
        p.extend(wstr(v));
    }
    event(id, ts, p)
}

#[allow(clippy::too_many_arguments)]
fn set_value(
    key: u64,
    name: &str,
    ty: u32,
    size: u32,
    data: &[u8],
    prev: Option<(u32, &[u8])>,
    ts: i64,
) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(ptr(key));
    p.extend(0u32.to_le_bytes()); // Status
    p.extend(ty.to_le_bytes());
    p.extend(size.to_le_bytes());
    p.extend(wstr("")); // KeyName
    p.extend(wstr(name));
    p.extend((data.len() as u16).to_le_bytes()); // CapturedDataSize
    p.extend(data);
    let (pt, pd) = prev.unwrap_or((0, &[]));
    p.extend(pt.to_le_bytes()); // PreviousDataType
    p.extend((pd.len() as u32).to_le_bytes()); // PreviousDataSize
    p.extend((pd.len() as u16).to_le_bytes()); // PreviousDataCapturedSize
    p.extend(pd);
    event(5, ts, p)
}

fn worker(reg_data: bool) -> Worker {
    let mut st = State::new(DosDevices::default())
        .with_user_sid(SID)
        .with_reg_data(reg_data);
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

fn lifecycle(with_data: bool) -> Vec<Event> {
    let mut w = worker(with_data);
    let new = wstr("second");
    let old = wstr("first value");
    let evs = vec![
        open(2, 0xED50, 0x10, 0, 0, &format!(r"\REGISTRY\USER\{SID}"), 1),
        open(1, 0x10, 0, 0xC000_0034, 0, r"Software\SpyglassTest\Run1", 2),
        open(1, 0x10, 0x30, 0, 2, "Software", 3),
        open(1, 0x30, 0x40, 0, 1, "SpyglassTest", 4),
        open(1, 0x40, 0x50, 0, 1, "Run1", 5),
        set_value(0x50, "Name", 1, new.len() as u32, &new, Some((1, &old)), 6),
        set_value(0x50, "", 4, 4, &42u32.to_le_bytes(), None, 7),
        key_event(6, 0x50, 0, Some("Name"), 8),
        key_event(13, 0x50, 0, None, 9),
        open(2, 0x40, 0x60, 0, 0, "Run1", 10),
        key_event(3, 0x60, 0, None, 11),
        key_event(13, 0x60, 0, None, 12),
    ];
    let out = feed(&mut w, evs);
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
    out
}

#[test]
fn full_lifecycle_through_real_tdh() {
    let out = lifecycle(false);
    let ops: Vec<_> = out
        .iter()
        .map(|e| (e.op, e.path.clone().unwrap_or_default()))
        .collect();
    assert_eq!(
        ops,
        [
            (Op::OpenKey, "HKCU".to_string()),
            (
                Op::CreateKey,
                r"HKCU\Software\SpyglassTest\Run1".to_string()
            ), // the failed whole-path lookup
            (Op::CreateKey, r"HKCU\Software".to_string()),
            (Op::CreateKey, r"HKCU\Software\SpyglassTest".to_string()),
            (
                Op::CreateKey,
                r"HKCU\Software\SpyglassTest\Run1".to_string()
            ),
            (Op::SetValue, r"HKCU\Software\SpyglassTest\Run1".to_string()),
            (Op::SetValue, r"HKCU\Software\SpyglassTest\Run1".to_string()),
            (
                Op::DeleteValue,
                r"HKCU\Software\SpyglassTest\Run1".to_string()
            ),
            (Op::OpenKey, r"HKCU\Software\SpyglassTest\Run1".to_string()),
            (
                Op::DeleteKey,
                r"HKCU\Software\SpyglassTest\Run1".to_string()
            ),
        ]
    );
    assert!(out.iter().all(|e| e.kind == Kind::Registry && e.pid == PID));
    assert!(
        out.iter()
            .all(|e| e.process.as_deref() == Some("tester.exe"))
    );
    assert_eq!(out[1].detail["status_name"], json!("OBJECT_NAME_NOT_FOUND"));
    assert_eq!(out[3].detail["disposition"], json!("created"));
    assert_eq!(out[2].detail["disposition"], json!("opened_existing"));
    assert_eq!(
        (
            out[5].detail["value"].clone(),
            out[5].detail["value_type"].clone()
        ),
        (json!("Name"), json!("REG_SZ"))
    );
    assert_eq!(out[6].detail["value"], json!("(Default)"));
    assert!(out[5].detail.get("data").is_none(), "data is opt-in");
    assert_eq!(out[5].detail["previous_type"], json!("REG_SZ"));
}

#[test]
fn reg_data_shows_before_and_after() {
    let out = lifecycle(true);
    assert_eq!(out[5].detail["data"], json!("second"));
    assert_eq!(out[5].detail["previous_data"], json!("first value"));
    assert_eq!(out[6].detail["data"], json!(42));
    assert!(out[5].detail.get("truncated").is_none());
}

#[test]
fn nothing_captured_is_reported_as_truncated_null() {
    // What this machine really delivers: DataSize 24 but CapturedDataSize 0.
    let mut w = worker(true);
    let out = feed(
        &mut w,
        vec![
            open(2, 0xED50, 0x20, 0, 0, r"\REGISTRY\MACHINE\SOFTWARE\X", 1),
            set_value(0x20, "Name", 1, 24, &[], None, 2),
        ],
    );
    assert_eq!(out[1].path.as_deref(), Some(r"HKLM\SOFTWARE\X"));
    assert_eq!(out[1].detail["data"], serde_json::Value::Null);
    assert_eq!(out[1].detail["truncated"], json!(true));
}

#[test]
fn table_bookkeeping_after_the_lifecycle() {
    let mut w = worker(false);
    feed(
        &mut w,
        vec![
            open(2, 0xED50, 0x10, 0, 0, r"\REGISTRY\MACHINE\A", 1),
            open(2, 0xED50, 0x11, 0, 0, r"\REGISTRY\MACHINE\B", 2),
            key_event(13, 0x10, 0, None, 3),
        ],
    );
    let s = w.state.key_sizes();
    assert_eq!((s.added, s.closed, s.keys), (2, 1, 1));
}
