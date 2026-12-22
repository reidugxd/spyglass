//! Names of the registry keys and disk files that are already open, with the address of the kernel
//! object behind each handle (the value later events carry as `KeyObject` / `FileObject`).
//!
//! Used once, right after the session starts, so that events about objects opened BEFORE the trace
//! can still be named. It only reads: other processes' handles are duplicated, queried and closed.

use crate::winutil::OwnedHandle;
use crossbeam_channel::{RecvTimeoutError, bounded};
use std::collections::{HashMap, HashSet};
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Wdk::Foundation::{NtQueryObject, OBJECT_INFORMATION_CLASS};
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, LUID, STATUS_INFO_LENGTH_MISMATCH,
    UNICODE_STRING,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_DEBUG_NAME,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_PRIVILEGES_ATTRIBUTES,
};
use windows::Win32::Storage::FileSystem::{FILE_TYPE_DISK, GetFileType};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE,
};
use windows::core::{PCWSTR, w};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectKind {
    // Keys first: naming one never blocks, so a time budget cuts files before keys.
    Key,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenObject {
    pub pid: u32,
    /// Kernel address of the object.
    pub object: u64,
    pub kind: ObjectKind,
    /// NT name: `\REGISTRY\...` or `\Device\HarddiskVolumeN\...`.
    pub name: String,
}

/// One row of `SystemExtendedHandleInformation` (class 64), as `phnt` declares it.
#[repr(C)]
#[derive(Clone, Copy)]
struct HandleEntry {
    object: usize,
    pid: usize,
    handle: usize,
    access: u32,
    backtrace: u16,
    type_index: u16,
    attributes: u32,
    reserved: u32,
}

const EXTENDED_HANDLES: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(64);
const NAME_INFORMATION: OBJECT_INFORMATION_CLASS = OBJECT_INFORMATION_CLASS(1);
/// A name query that takes this long is stuck (a synchronous file object with a pending call).
const STUCK: Duration = Duration::from_millis(100);
/// Stuck threads are abandoned, not killed: only so many are tolerated.
const MAX_STUCK: usize = 8;

#[derive(Debug, Default)]
pub struct OpenObjects {
    pub objects: Vec<OpenObject>,
    /// Name queries that hung. Each leaves a thread, and a duplicate of that one handle, behind
    /// until the call returns: a side effect on the observed program, so it is reported.
    pub stuck: usize,
}

/// Object addresses are zeroed by the kernel unless this is enabled (Windows 11 24H2 and later).
/// An elevated token holds the privilege; without it the snapshot is simply empty.
fn set_debug_privilege(on: bool) {
    let mut token = HANDLE::default();
    // SAFETY: `token` receives a handle that is wrapped for closing below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) }
        .is_err()
    {
        return;
    }
    let token = OwnedHandle(token);
    let mut luid = LUID::default();
    // SAFETY: a static privilege name and a valid out pointer.
    if unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_DEBUG_NAME, &mut luid) }.is_err() {
        return;
    }
    let state = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: if on {
                SE_PRIVILEGE_ENABLED
            } else {
                TOKEN_PRIVILEGES_ATTRIBUTES(0)
            },
        }],
    };
    // SAFETY: the token is open for adjusting and `state` outlives the call.
    let _ = unsafe { AdjustTokenPrivileges(token.0, false, Some(&state), 0, None, None) };
}

fn handle_table() -> Vec<HandleEntry> {
    let mut len = 4 << 20;
    for _ in 0..8 {
        // u64 units: the structure is pointer aligned.
        let mut buf = vec![0u64; len / 8];
        let mut needed = 0u32;
        // SAFETY: the buffer is `len` bytes long and writable.
        let status = unsafe {
            NtQuerySystemInformation(
                EXTENDED_HANDLES,
                buf.as_mut_ptr().cast(),
                len as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            len = (needed as usize).max(len) + (1 << 20);
            continue;
        }
        if status.is_err() {
            break;
        }
        let header = 2 * size_of::<usize>();
        let fits = (len - header) / size_of::<HandleEntry>();
        let count = (buf[0] as usize).min(fits);
        // SAFETY: `count` entries fit inside the buffer after the two-word header, and the buffer
        // is aligned for `HandleEntry`, which is plain data.
        let entries = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().cast::<u8>().add(header).cast::<HandleEntry>(),
                count,
            )
        };
        return entries.to_vec();
    }
    Vec::new()
}

/// RAII for the probe key.
struct OwnedKey(HKEY);

impl Drop for OwnedKey {
    fn drop(&mut self) {
        // SAFETY: opened by `type_indices`, closed exactly once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// The object type numbers differ between Windows builds: learn them from two handles of our own.
fn type_indices() -> (Option<u16>, Option<u16>) {
    let file = std::env::current_exe().and_then(std::fs::File::open).ok();
    let mut raw = HKEY::default();
    // SAFETY: a static subkey name and a valid out pointer; the key is wrapped for closing.
    let opened =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software"), None, KEY_READ, &mut raw) }
            .is_ok();
    let key = opened.then(|| OwnedKey(raw));
    let table = handle_table();
    let me = std::process::id() as usize;
    let index_of = |handle: usize| {
        table
            .iter()
            .find(|e| e.pid == me && e.handle == handle)
            .map(|e| e.type_index)
    };
    (
        key.as_ref().and_then(|k| index_of(k.0.0 as usize)),
        file.as_ref()
            .and_then(|f| index_of(f.as_raw_handle() as usize)),
    )
}

fn name_of(handle: HANDLE, buf: &mut [u64]) -> Option<String> {
    let bytes = size_of_val(buf) as u32;
    // SAFETY: the buffer is `bytes` long and writable; `handle` is our own duplicate.
    let status = unsafe {
        NtQueryObject(
            Some(handle),
            NAME_INFORMATION,
            Some(buf.as_mut_ptr().cast()),
            bytes,
            None,
        )
    };
    if status.is_err() {
        return None;
    }
    // SAFETY: on success the buffer starts with a UNICODE_STRING whose text is inside the buffer.
    let text = unsafe {
        let s = &*buf.as_ptr().cast::<UNICODE_STRING>();
        if s.Buffer.is_null() || s.Length == 0 {
            return None;
        }
        std::slice::from_raw_parts(s.Buffer.0, usize::from(s.Length) / 2)
    };
    Some(String::from_utf16_lossy(text))
}

fn name_one(
    process: &OwnedHandle,
    entry: &HandleEntry,
    kind: ObjectKind,
    buf: &mut [u64],
) -> Option<OpenObject> {
    let mut dup = HANDLE::default();
    // SAFETY: `process` is open with PROCESS_DUP_HANDLE; a stale handle value only fails.
    unsafe {
        DuplicateHandle(
            process.0,
            HANDLE(entry.handle as *mut _),
            GetCurrentProcess(),
            &mut dup,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .ok()?;
    let dup = OwnedHandle(dup);
    // Pipes and devices are skipped: they are not files the events name, and asking can block.
    // SAFETY: a valid handle we own.
    if kind == ObjectKind::File && unsafe { GetFileType(dup.0) } != FILE_TYPE_DISK {
        return None;
    }
    Some(OpenObject {
        pid: entry.pid as u32,
        object: entry.object as u64,
        kind,
        name: name_of(dup.0, buf)?,
    })
}

/// The open keys and/or disk files of the processes `wanted` accepts (never our own), at most
/// `limit` of each, giving up after `budget`. Anything that cannot be read is left out.
pub fn open_objects(
    wanted: impl Fn(u32) -> bool,
    keys: bool,
    files: bool,
    limit: usize,
    budget: Duration,
) -> OpenObjects {
    set_debug_privilege(true);
    let mut found = collect(wanted, keys, files, limit, Instant::now() + budget);
    // A handle value can be closed and reused while the names are being asked for: keep only what
    // is still the same handle on the same object, so a name never lands on another's address.
    let still: HashSet<(u32, u64)> = handle_table()
        .iter()
        .map(|e| (e.pid as u32, e.object as u64))
        .collect();
    found.objects.retain(|o| still.contains(&(o.pid, o.object)));
    set_debug_privilege(false);
    found
}

fn collect(
    wanted: impl Fn(u32) -> bool,
    keys: bool,
    files: bool,
    limit: usize,
    deadline: Instant,
) -> OpenObjects {
    let (key_type, file_type) = type_indices();
    let me = std::process::id() as usize;
    let mut taken = HashMap::new();
    let mut work: Vec<(ObjectKind, HandleEntry)> = handle_table()
        .into_iter()
        .filter(|e| e.object != 0 && e.pid != me && wanted(e.pid as u32))
        .filter_map(|e| {
            let kind = if keys && Some(e.type_index) == key_type {
                ObjectKind::Key
            } else if files && Some(e.type_index) == file_type {
                ObjectKind::File
            } else {
                return None;
            };
            let n = taken.entry(kind).or_insert(0usize);
            *n += 1;
            (*n <= limit).then_some((kind, e))
        })
        .collect();
    work.sort_by_key(|(kind, e)| (*kind, e.pid));
    let work = Arc::new(work);

    let mut out = OpenObjects::default();
    let mut next = 0;
    while next < work.len() && out.stuck <= MAX_STUCK {
        let (tx, rx) = bounded(256);
        let list = Arc::clone(&work);
        let spawned = std::thread::Builder::new()
            .name("handle-names".into())
            .spawn(move || {
                let mut buf = vec![0u64; 9 * 1024];
                let mut process: Option<(usize, Option<OwnedHandle>)> = None;
                for (kind, e) in &list[next..] {
                    if process.as_ref().is_none_or(|(pid, _)| *pid != e.pid) {
                        // SAFETY: plain call; the handle is wrapped for closing.
                        let h = unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, e.pid as u32) };
                        process = Some((e.pid, h.ok().map(OwnedHandle)));
                    }
                    let found = process
                        .as_ref()
                        .and_then(|(_, p)| p.as_ref())
                        .and_then(|p| name_one(p, e, *kind, &mut buf));
                    if tx.send(found).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            break;
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return out;
            }
            let wait = STUCK.min(left);
            match rx.recv_timeout(wait) {
                Ok(found) => {
                    next += 1;
                    out.objects.extend(found);
                }
                Err(RecvTimeoutError::Disconnected) => return out,
                // The budget ran out, not the query: nothing is known to hang.
                Err(RecvTimeoutError::Timeout) if wait < STUCK => return out,
                Err(RecvTimeoutError::Timeout) => {
                    // Skip the handle the thread hangs on and continue with a new one.
                    next += 1;
                    out.stuck += 1;
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without admin the object addresses are zero, but the table layout, the type numbers and the
    /// name queries work on our own handles: a wrong `HandleEntry` would fail here.
    #[test]
    fn our_own_open_file_is_found_and_named() {
        let path = std::env::current_exe().unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let (key_type, file_type) = type_indices();
        assert!(key_type.is_some() && file_type.is_some() && key_type != file_type);
        let me = std::process::id();
        let entry = handle_table()
            .into_iter()
            .find(|e| e.pid == me as usize && e.handle == file.as_raw_handle() as usize)
            .expect("our handle is in the table");
        assert_eq!(Some(entry.type_index), file_type);
        // SAFETY: plain call; the handle is wrapped for closing.
        let process = OwnedHandle(unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, me) }.unwrap());
        let found = name_one(
            &process,
            &entry,
            ObjectKind::File,
            &mut vec![0u64; 9 * 1024],
        )
        .expect("named");
        assert!(found.name.starts_with(r"\Device\"), "{}", found.name);
        let leaf = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(found.name.ends_with(&leaf), "{}", found.name);
    }
}
