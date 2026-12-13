//! Microsoft-Windows-Kernel-File.
//!
//! Property names come from the provider manifest (docs/ETW-NOTES.md); v0 and v1 of most events
//! differ only in `ThreadId` vs `IssuingThreadId`, which we do not need, so everything is read
//! by name.
//!
//! * `Create` (12) is held by `Irp` until `OperationEnd` (24) delivers the NTSTATUS, then ONE
//!   event is emitted: `Create` if the file was newly created, else `Open`. Observed order for
//!   a new file (same Irp throughout): `Create(12)`, `OperationEnd`, `CreateNewFile(30)`,
//!   `OperationEnd`. `CreateNewFile` therefore comes AFTER the first End, so "new file" is taken
//!   from `IoStatus.Information == FILE_CREATED` on that End (or from a 30 that arrived before
//!   it). A 30 that finds nothing pending is ignored, and the End that follows it is dropped
//!   (no pending create), which is what prevents a duplicate event.
//! * `Read`/`Write` resolve their path through `FileObject`, then `FileKey`; otherwise they are
//!   reported `unresolved` with the raw `file_object`, never guessed.
//! * `Close`, `NameCreate`, `NameDelete` only update state.

use crate::model::{Event, Kind, Op};
use crate::state::State;
use crate::state::file::PendingCreate;
use etw_core::record::OwnedEvent;
use etw_core::tdh::Decoded;
use serde_json::{Map, Value, json};
use std::time::Instant;

pub const EVT_NAME_CREATE: u16 = 10;
pub const EVT_NAME_DELETE: u16 = 11;
pub const EVT_CREATE: u16 = 12;
pub const EVT_CLOSE: u16 = 14;
pub const EVT_READ: u16 = 15;
pub const EVT_WRITE: u16 = 16;
pub const EVT_OPERATION_END: u16 = 24;
pub const EVT_DELETE_PATH: u16 = 26;
pub const EVT_RENAME_PATH: u16 = 27;
pub const EVT_SET_LINK_PATH: u16 = 28;
pub const EVT_CREATE_NEW_FILE: u16 = 30;

/// `CreateOptions` flag: the file is deleted when the handle is closed (what `del` does).
const FILE_DELETE_ON_CLOSE: u64 = 0x1000;

/// `IRP.Flags` bits of the `IOFlags` property (wdm.h `IRP_*`).
pub const IRP_NOCACHE: u64 = 0x1;
pub const IRP_PAGING_IO: u64 = 0x2;

/// NTSTATUS values worth a readable name (the common outcomes of an open).
pub fn status_name(status: u32) -> Option<&'static str> {
    Some(match status {
        0x0000_0000 => "SUCCESS",
        0xC000_000D => "INVALID_PARAMETER",
        0xC000_000F => "NO_SUCH_FILE",
        0xC000_0022 => "ACCESS_DENIED",
        0xC000_0034 => "OBJECT_NAME_NOT_FOUND",
        0xC000_0035 => "OBJECT_NAME_COLLISION",
        0xC000_003A => "OBJECT_PATH_NOT_FOUND",
        0xC000_0043 => "SHARING_VIOLATION",
        0xC000_0056 => "DELETE_PENDING",
        0xC000_0061 => "PRIVILEGE_NOT_HELD",
        0xC000_00BA => "FILE_IS_A_DIRECTORY",
        0xC000_0103 => "NOT_A_DIRECTORY",
        _ => return None,
    })
}

/// `IoStatus.Information` value of a create that made a new file.
const FILE_CREATED: u64 = 2;

/// `IoStatus.Information` of a create: how the file was opened.
fn information_name(info: u64) -> Option<&'static str> {
    Some(match info {
        0 => "superseded",
        1 => "opened",
        2 => "created",
        3 => "overwritten",
        4 => "exists",
        5 => "does_not_exist",
        _ => return None,
    })
}

/// High byte of `CreateOptions` is the create disposition.
fn disposition_name(options: u64) -> Option<&'static str> {
    Some(match (options >> 24) & 0xFF {
        0 => "supersede",
        1 => "open",
        2 => "create",
        3 => "open_if",
        4 => "overwrite",
        5 => "overwrite_if",
        _ => return None,
    })
}

/// NT_ERROR(): severity bits 11.
fn is_error(status: u32) -> bool {
    status >> 30 == 3
}

fn put(map: &mut Map<String, Value>, key: &str, v: Option<Value>) {
    if let Some(v) = v {
        map.insert(key.to_owned(), v);
    }
}

/// `C:\dir\` -> `C:\dir` (a drive root keeps its backslash), so a directory has one spelling.
fn clean_path(p: String) -> String {
    if p.len() > 3 && p.ends_with('\\') {
        p.trim_end_matches('\\').to_owned()
    } else {
        p
    }
}

fn proc_name(st: &State, pid: u32) -> Option<String> {
    st.processes.lookup(pid).map(|p| p.name.clone())
}

pub fn normalize(ev: &OwnedEvent, d: &Decoded, st: &mut State, now: Instant) -> Option<Event> {
    match ev.id() {
        EVT_NAME_CREATE => {
            if let (Some(key), Some(name)) = (d.u64("FileKey"), d.str("FileName")) {
                let path = clean_path(st.dos.to_dos_path(name));
                st.files.table.name_created(key, &path);
            }
            None
        }
        EVT_NAME_DELETE => {
            if let Some(key) = d.u64("FileKey") {
                st.files.table.name_deleted(key);
            }
            None
        }
        EVT_CREATE => {
            create(ev, d, st, now, false);
            None
        }
        EVT_CREATE_NEW_FILE => {
            create(ev, d, st, now, true);
            None
        }
        EVT_OPERATION_END => operation_end(ev, d, st),
        EVT_CLOSE => {
            let object = d.u64("FileObject")?;
            let closed = st.files.table.on_close(object, ev.timestamp(), now)?;
            // Deleting through FILE_DELETE_ON_CLOSE (cmd's `del`, DeleteFile) produces no
            // DeletePath event; the delete takes effect when the object is closed.
            closed.delete_on_close.then(|| {
                let mut detail = Map::new();
                detail.insert("via".into(), json!("delete_on_close"));
                Event {
                    ts: ev.timestamp(),
                    pid: ev.pid(),
                    tid: ev.tid(),
                    process: proc_name(st, ev.pid()),
                    kind: Kind::File,
                    op: Op::Delete,
                    path: Some(closed.path.to_string()),
                    detail,
                    unresolved: false,
                }
            })
        }
        EVT_READ => io(ev, d, st, Op::Read),
        EVT_WRITE => io(ev, d, st, Op::Write),
        EVT_DELETE_PATH => path_op(ev, d, st, Op::Delete),
        EVT_RENAME_PATH => path_op(ev, d, st, Op::Rename),
        EVT_SET_LINK_PATH => path_op(ev, d, st, Op::Link),
        _ => None,
    }
}

fn create(ev: &OwnedEvent, d: &Decoded, st: &mut State, now: Instant, new_file: bool) {
    let (Some(object), Some(irp)) = (d.u64("FileObject"), d.u64("Irp")) else {
        return;
    };
    let path = d
        .str("FileName")
        .filter(|n| !n.is_empty())
        .map(|n| clean_path(st.dos.to_dos_path(n)));
    if let Some(p) = &path {
        // May be rejected (stale, out-of-order); the event itself is still reported.
        st.files.table.on_create(object, p, ev.timestamp());
        if d.u64("CreateOptions").unwrap_or(0) & FILE_DELETE_ON_CLOSE != 0 {
            st.files.table.mark_delete_on_close(object);
        }
    }
    if new_file {
        // Only marks a create that is still waiting for its End; never starts one.
        if let Some(existing) = st.files.pending.get_mut(irp)
            && existing.object == object
        {
            existing.new_file = true;
        }
        return;
    }
    if let Some(existing) = st.files.pending.get_mut(irp)
        && existing.object == object
    {
        if existing.path.is_none() {
            existing.path = path;
        }
        return;
    }
    let pc = PendingCreate {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        object,
        path,
        options: d.u64("CreateOptions").unwrap_or(0),
        attributes: d.u64("CreateAttributes").unwrap_or(0),
        share_access: d.u64("ShareAccess").unwrap_or(0),
        new_file,
        delete_on_close: d.u64("CreateOptions").unwrap_or(0) & FILE_DELETE_ON_CLOSE != 0,
    };
    // An Irp reused before its End arrived: report the earlier create with unknown status.
    if let Some(replaced) = st.files.pending.insert(irp, pc, now) {
        let e = finish_create(st, replaced, None, None, None);
        st.queue.push(e);
    }
}

fn operation_end(ev: &OwnedEvent, d: &Decoded, st: &mut State) -> Option<Event> {
    let irp = d.u64("Irp")?;
    // The Irp address is reused all the time. An End older than the pending Create belongs to a
    // previous operation of that Irp (reordered across CPU buffers): not ours.
    if st
        .files
        .pending
        .get(irp)
        .is_some_and(|pc| ev.timestamp() < pc.ts)
    {
        return None;
    }
    let pc = st.files.pending.take(irp)?;
    let status = d.u64("Status").map(|s| s as u32);
    if status.is_some_and(is_error) {
        // The open failed, so no Close will ever come for this FileObject.
        st.files.table.forget_object(pc.object);
    }
    Some(finish_create(
        st,
        pc,
        status,
        d.u64("ExtraInformation"),
        Some(ev.timestamp()),
    ))
}

/// Builds the single `Create`/`Open` event of a pending create.
pub fn finish_create(
    st: &State,
    pc: PendingCreate,
    status: Option<u32>,
    information: Option<u64>,
    end_ts: Option<i64>,
) -> Event {
    let mut detail = Map::new();
    detail.insert(
        "status".into(),
        status.map_or(Value::Null, |s| json!(format!("{s:#010x}"))),
    );
    put(
        &mut detail,
        "status_name",
        status.and_then(status_name).map(|n| json!(n)),
    );
    put(
        &mut detail,
        "disposition",
        disposition_name(pc.options).map(|n| json!(n)),
    );
    detail.insert(
        "options".into(),
        json!(format!("{:#x}", pc.options & 0x00FF_FFFF)),
    );
    detail.insert("attributes".into(), json!(format!("{:#x}", pc.attributes)));
    detail.insert(
        "share_access".into(),
        json!(format!("{:#x}", pc.share_access)),
    );
    // `information` is only meaningful when the create succeeded.
    if status == Some(0) {
        put(
            &mut detail,
            "result",
            information.and_then(information_name).map(|n| json!(n)),
        );
    }
    put(
        &mut detail,
        "duration_us",
        end_ts.map(|t| json!(t.saturating_sub(pc.ts).max(0) / 10)),
    );
    if pc.delete_on_close {
        detail.insert("delete_on_close".into(), json!(true));
    }
    let unresolved = pc.path.is_none();
    if unresolved {
        detail.insert("file_object".into(), json!(format!("{:#x}", pc.object)));
    }
    Event {
        ts: pc.ts,
        pid: pc.pid,
        tid: pc.tid,
        process: proc_name(st, pc.pid),
        kind: Kind::File,
        op: if pc.new_file || (status == Some(0) && information == Some(FILE_CREATED)) {
            Op::Create
        } else {
            Op::Open
        },
        path: pc.path,
        detail,
        unresolved,
    }
}

fn io(ev: &OwnedEvent, d: &Decoded, st: &mut State, op: Op) -> Option<Event> {
    let object = d.u64("FileObject")?;
    let key = d.u64("FileKey");
    let path = st.files.table.lookup(object, key);
    if let (Some(k), Some(p)) = (key, &path) {
        st.files.table.learn_key(k, p);
    }
    let flags = d.u64("IOFlags").unwrap_or(0);
    let mut detail = Map::new();
    put(&mut detail, "offset", d.u64("ByteOffset").map(Value::from));
    put(&mut detail, "size", d.u64("IOSize").map(Value::from));
    detail.insert("flags".into(), json!(format!("{flags:#x}")));
    if flags & IRP_PAGING_IO != 0 {
        detail.insert("paging".into(), json!(true));
    }
    if flags & IRP_NOCACHE != 0 {
        detail.insert("no_cache".into(), json!(true));
    }
    let unresolved = path.is_none();
    if unresolved {
        detail.insert("file_object".into(), json!(format!("{object:#x}")));
    }
    Some(Event {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        process: proc_name(st, ev.pid()),
        kind: Kind::File,
        op,
        path: path.map(|p| p.to_string()),
        detail,
        unresolved,
    })
}

/// DeletePath / RenamePath / SetLinkPath carry the path in `FilePath`.
fn path_op(ev: &OwnedEvent, d: &Decoded, st: &mut State, op: Op) -> Option<Event> {
    let object = d.u64("FileObject")?;
    let key = d.u64("FileKey");
    let old = st.files.table.lookup(object, key);
    let new = d
        .str("FilePath")
        .filter(|p| !p.is_empty())
        .map(|p| clean_path(st.dos.to_dos_path(p)));
    let mut detail = Map::new();
    put(
        &mut detail,
        "info_class",
        d.u64("InfoClass").map(Value::from),
    );
    if op == Op::Rename {
        if let Some(n) = &new {
            st.files.table.set_object_path(object, key, n);
        }
        put(
            &mut detail,
            "old_path",
            old.as_deref()
                .filter(|o| Some(*o) != new.as_deref())
                .map(|o| json!(o)),
        );
    }
    let path = new.or_else(|| old.map(|p| p.to_string()));
    let unresolved = path.is_none();
    if unresolved {
        detail.insert("file_object".into(), json!(format!("{object:#x}")));
    }
    Some(Event {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        process: proc_name(st, ev.pid()),
        kind: Kind::File,
        op,
        path,
        detail,
        unresolved,
    })
}

#[cfg(test)]
mod tests;
