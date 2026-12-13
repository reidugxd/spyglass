//! Microsoft-Windows-Kernel-Process: ProcessStart/Stop/Rundown and ImageLoad/Unload.
//!
//! Property names come from the provider manifest (docs/ETW-NOTES.md). Note that for
//! ProcessStart the *header* PID is the creator; the new process is the `ProcessID` payload
//! field, so every event here is normalized from the payload.

use crate::model::{Event, Kind, Op};
use crate::state::State;
use crate::state::process::ProcInfo;
use etw_core::record::OwnedEvent;
use etw_core::tdh::Decoded;
use etw_core::time::filetime_to_rfc3339;
use serde_json::{Map, Value, json};
use std::time::Instant;

pub const EVT_PROCESS_START: u16 = 1;
pub const EVT_PROCESS_STOP: u16 = 2;
pub const EVT_IMAGE_LOAD: u16 = 5;
pub const EVT_IMAGE_UNLOAD: u16 = 6;
pub const EVT_PROCESS_RUNDOWN: u16 = 15;

/// `C:\Windows\notepad.exe` -> `notepad.exe`.
pub fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn put(map: &mut Map<String, Value>, key: &str, v: Option<Value>) {
    if let Some(v) = v {
        map.insert(key.to_owned(), v);
    }
}

pub fn normalize(ev: &OwnedEvent, d: &Decoded, st: &mut State, now: Instant) -> Option<Event> {
    match ev.id() {
        EVT_PROCESS_START => Some(start(ev, d, st, false)?),
        EVT_PROCESS_RUNDOWN => {
            start(ev, d, st, true);
            None
        }
        EVT_PROCESS_STOP => stop(ev, d, st, now),
        EVT_IMAGE_LOAD => image(ev, d, st, Op::Load),
        EVT_IMAGE_UNLOAD => image(ev, d, st, Op::Unload),
        _ => None,
    }
}

fn start(ev: &OwnedEvent, d: &Decoded, st: &mut State, rundown: bool) -> Option<Event> {
    let pid = u32::try_from(d.u64("ProcessID")?).ok()?;
    let ppid = d
        .u64("ParentProcessID")
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let create_time = d
        .get("CreateTime")
        .and_then(|v| v.as_filetime())
        .unwrap_or(0);
    let image = d.str("ImageName").unwrap_or_default();
    let path = (!image.is_empty()).then(|| st.dos.to_dos_path(image));
    let name = path
        .as_deref()
        .map(basename)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .or_else(|| st.processes.lookup(pid).map(|p| p.name.clone()))
        .unwrap_or_default();

    st.processes.on_start(ProcInfo {
        pid,
        ppid,
        name: name.clone(),
        path: path.clone(),
        create_time: create_time as u64,
        exited_at: None,
    });
    if rundown {
        return None;
    }

    let mut detail = Map::new();
    detail.insert("ppid".into(), json!(ppid));
    put(
        &mut detail,
        "session_id",
        d.u64("SessionID").map(Value::from),
    );
    put(&mut detail, "flags", d.u64("Flags").map(Value::from));
    put(
        &mut detail,
        "sequence",
        d.u64("ProcessSequenceNumber").map(Value::from),
    );
    put(
        &mut detail,
        "elevated",
        d.u64("ProcessTokenIsElevated").map(|v| json!(v != 0)),
    );
    put(
        &mut detail,
        "integrity",
        d.str("MandatoryLabel").map(|s| json!(s)),
    );
    put(
        &mut detail,
        "create_time",
        (create_time != 0).then(|| json!(filetime_to_rfc3339(create_time))),
    );
    Some(Event {
        ts: ev.timestamp(),
        pid,
        tid: ev.tid(),
        process: (!name.is_empty()).then_some(name),
        kind: Kind::Process,
        op: Op::Start,
        path,
        detail,
        unresolved: false,
    })
}

fn stop(ev: &OwnedEvent, d: &Decoded, st: &mut State, now: Instant) -> Option<Event> {
    let pid = u32::try_from(d.u64("ProcessID")?).ok()?;
    let create_time = d
        .get("CreateTime")
        .and_then(|v| v.as_filetime())
        .unwrap_or(0);
    let known = st.processes.lookup(pid).cloned();
    let name = known.as_ref().map(|p| p.name.clone()).or_else(|| {
        d.str("ImageName")
            .filter(|s| !s.is_empty())
            .map(|s| basename(s).to_owned())
    });
    let path = known.and_then(|p| p.path);
    st.processes.on_stop(pid, create_time as u64, now);

    let mut detail = Map::new();
    put(&mut detail, "exit_code", d.u64("ExitCode").map(Value::from));
    put(
        &mut detail,
        "exit_time",
        d.get("ExitTime")
            .and_then(|v| v.as_filetime())
            .map(|t| json!(filetime_to_rfc3339(t))),
    );
    put(
        &mut detail,
        "handle_count",
        d.u64("HandleCount").map(Value::from),
    );
    Some(Event {
        ts: ev.timestamp(),
        pid,
        tid: ev.tid(),
        process: name,
        kind: Kind::Process,
        op: Op::Stop,
        path,
        detail,
        unresolved: false,
    })
}

fn image(ev: &OwnedEvent, d: &Decoded, st: &State, op: Op) -> Option<Event> {
    let pid = u32::try_from(d.u64("ProcessID")?).ok()?;
    let image = d.str("ImageName").unwrap_or_default();
    let path = (!image.is_empty()).then(|| st.dos.to_dos_path(image));
    let process = st.processes.lookup(pid).map(|p| p.name.clone());

    let mut detail = Map::new();
    put(
        &mut detail,
        "base",
        d.u64("ImageBase").map(|v| json!(format!("{v:#x}"))),
    );
    put(&mut detail, "size", d.u64("ImageSize").map(Value::from));
    put(
        &mut detail,
        "checksum",
        d.u64("ImageCheckSum").map(Value::from),
    );
    put(
        &mut detail,
        "time_date_stamp",
        d.u64("TimeDateStamp").map(Value::from),
    );
    Some(Event {
        ts: ev.timestamp(),
        pid,
        tid: ev.tid(),
        process,
        kind: Kind::Image,
        op,
        path,
        detail,
        unresolved: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use etw_core::provider::KERNEL_PROCESS;
    use etw_core::tdh::Value as V;
    use etw_core::winutil::DosDevices;

    fn st() -> State {
        State::new(DosDevices::from_pairs(
            vec![(r"\Device\HarddiskVolume3".into(), "C:".into())],
            None,
        ))
    }

    fn ev(id: u16) -> OwnedEvent {
        OwnedEvent::synthetic(KERNEL_PROCESS.guid, id, 4, 999, 77, 123)
    }

    fn dec(props: Vec<(&str, V)>) -> Decoded {
        Decoded {
            props: props.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            consumed: 0,
        }
    }

    fn start_props(pid: u64, image: &str) -> Decoded {
        dec(vec![
            ("ProcessID", V::Unsigned(pid)),
            ("CreateTime", V::FileTime(132_000_000_000_000_000)),
            ("ParentProcessID", V::Unsigned(4321)),
            ("SessionID", V::Unsigned(1)),
            ("Flags", V::Unsigned(0)),
            ("ProcessTokenIsElevated", V::Unsigned(1)),
            ("MandatoryLabel", V::Sid("S-1-16-12288".into())),
            ("ImageName", V::Str(image.into())),
        ])
    }

    #[test]
    fn basename_handles_separators() {
        assert_eq!(basename(r"C:\a\b\x.exe"), "x.exe");
        assert_eq!(basename("x.exe"), "x.exe");
        assert_eq!(basename(""), "");
        assert_eq!(basename(r"C:\a\"), "");
    }

    #[test]
    fn start_uses_payload_pid_not_header_pid_and_maps_the_path() {
        let mut s = st();
        let e = normalize(
            &ev(EVT_PROCESS_START),
            &start_props(
                5000,
                r"\Device\HarddiskVolume3\Windows\System32\notepad.exe",
            ),
            &mut s,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(e.pid, 5000, "header pid 999 is the creator");
        assert_eq!(e.tid, 77);
        assert_eq!((e.kind, e.op), (Kind::Process, Op::Start));
        assert_eq!(e.process.as_deref(), Some("notepad.exe"));
        assert_eq!(e.path.as_deref(), Some(r"C:\Windows\System32\notepad.exe"));
        assert_eq!(e.detail["ppid"], json!(4321));
        assert_eq!(e.detail["elevated"], json!(true));
        assert_eq!(e.detail["integrity"], json!("S-1-16-12288"));
        assert_eq!(s.processes.lookup(5000).unwrap().name, "notepad.exe");
    }

    #[test]
    fn stop_resolves_name_and_path_from_the_table() {
        let mut s = st();
        let t = Instant::now();
        normalize(
            &ev(1),
            &start_props(5000, r"\Device\HarddiskVolume3\x\a.exe"),
            &mut s,
            t,
        );
        let d = dec(vec![
            ("ProcessID", V::Unsigned(5000)),
            ("ExitCode", V::Unsigned(3)),
            ("ImageName", V::Str("a.exe".into())),
        ]);
        let e = normalize(&ev(EVT_PROCESS_STOP), &d, &mut s, t).unwrap();
        assert_eq!((e.pid, e.op), (5000, Op::Stop));
        assert_eq!(e.process.as_deref(), Some("a.exe"));
        assert_eq!(e.path.as_deref(), Some(r"C:\x\a.exe"));
        assert_eq!(e.detail["exit_code"], json!(3));
        // Still resolvable for late events during the grace period.
        assert!(s.processes.lookup(5000).is_some());
    }

    #[test]
    fn stop_of_unseen_process_falls_back_to_the_event_image_name() {
        let mut s = st();
        let d = dec(vec![
            ("ProcessID", V::Unsigned(8)),
            ("ImageName", V::Str("ghost.exe".into())),
        ]);
        let e = normalize(&ev(2), &d, &mut s, Instant::now()).unwrap();
        assert_eq!(e.process.as_deref(), Some("ghost.exe"));
        assert_eq!(e.path, None);
    }

    #[test]
    fn image_load_maps_path_and_resolves_the_process() {
        let mut s = st();
        let t = Instant::now();
        normalize(
            &ev(1),
            &start_props(5000, r"\Device\HarddiskVolume3\x\a.exe"),
            &mut s,
            t,
        );
        let d = dec(vec![
            ("ProcessID", V::Unsigned(5000)),
            ("ImageBase", V::Pointer(0x7ff6_0000_0000)),
            ("ImageSize", V::Pointer(0x1000)),
            (
                "ImageName",
                V::Str(r"\Device\HarddiskVolume3\Windows\System32\ntdll.dll".into()),
            ),
        ]);
        let e = normalize(&ev(EVT_IMAGE_LOAD), &d, &mut s, t).unwrap();
        assert_eq!((e.kind, e.op), (Kind::Image, Op::Load));
        assert_eq!(e.process.as_deref(), Some("a.exe"));
        assert_eq!(e.path.as_deref(), Some(r"C:\Windows\System32\ntdll.dll"));
        assert_eq!(e.detail["base"], json!("0x7ff600000000"));
        let u = normalize(&ev(EVT_IMAGE_UNLOAD), &d, &mut s, t).unwrap();
        assert_eq!(u.op, Op::Unload);
    }

    #[test]
    fn image_load_for_unknown_process_has_null_proc() {
        let mut s = st();
        let d = dec(vec![
            ("ProcessID", V::Unsigned(1)),
            ("ImageName", V::Str("x.sys".into())),
        ]);
        let e = normalize(&ev(5), &d, &mut s, Instant::now()).unwrap();
        assert_eq!(e.process, None);
    }

    #[test]
    fn rundown_updates_state_but_emits_nothing() {
        let mut s = st();
        let out = normalize(
            &ev(EVT_PROCESS_RUNDOWN),
            &start_props(77, r"\Device\HarddiskVolume3\r.exe"),
            &mut s,
            Instant::now(),
        );
        assert!(out.is_none());
        assert_eq!(s.processes.lookup(77).unwrap().name, "r.exe");
    }

    #[test]
    fn events_without_a_pid_are_ignored_not_panicked_on() {
        let mut s = st();
        for id in [1u16, 2, 5, 6] {
            assert!(normalize(&ev(id), &dec(vec![]), &mut s, Instant::now()).is_none());
        }
        assert!(normalize(&ev(3), &dec(vec![]), &mut s, Instant::now()).is_none());
    }
}
