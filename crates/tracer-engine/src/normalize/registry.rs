//! Microsoft-Windows-Kernel-Registry.
//!
//! Facts established from live data (docs/ETW-NOTES.md, M3):
//! * every event carries its own `Status` (no OperationEnd correlation as for files);
//! * `CreateKey`/`OpenKey` name a key only relative to a `BaseObject`; absolute names start with
//!   `\`. The root object of a process' `HKCU` shows up as an absolute open of
//!   `\REGISTRY\USER\<SID>`, and later relative opens chain from it. Intermediate objects the
//!   kernel opens internally are never announced, hence the table is filled from the events that
//!   do announce a `KeyObject`;
//! * `BaseName` and `KeyName` are empty in practice, so later events resolve through the table by
//!   `KeyObject` and an open whose base we never saw is reported `unresolved` (never guessed);
//! * `CapturedData`/`PreviousData` are empty on this build (also at verbose level), so value
//!   previews exist only when the kernel provides the bytes.

use super::status::status_name;
use crate::model::{Event, Kind, Op};
use crate::state::State;
use etw_core::record::OwnedEvent;
use etw_core::tdh::{Decoded, Value as TdhValue};
use etw_core::winutil::strip_prefix_ci;
use serde_json::{Map, Value, json};
use std::time::Instant;

pub const EVT_CREATE_KEY: u16 = 1;
pub const EVT_OPEN_KEY: u16 = 2;
pub const EVT_DELETE_KEY: u16 = 3;
pub const EVT_SET_VALUE: u16 = 5;
pub const EVT_DELETE_VALUE: u16 = 6;
pub const EVT_CLOSE_KEY: u16 = 13;

/// Max characters of a string value shown with `--reg-data`.
pub const MAX_STR_CHARS: usize = 64;
/// Max bytes of binary data shown with `--reg-data`.
pub const MAX_BIN_BYTES: usize = 32;
/// Max entries of a REG_MULTI_SZ shown.
const MAX_MULTI_ITEMS: usize = 8;

/// Kernel registry path -> user-facing root: `\REGISTRY\MACHINE\X` -> `HKLM\X`,
/// `\REGISTRY\USER\<current SID>\X` -> `HKCU\X`, `..._Classes` -> `HKCU\Software\Classes`,
/// other users -> `HKU\<SID>\X`. Anything else (`\REGISTRY\A\...` app hives, ...) is unchanged.
pub fn map_path(nt: &str, user_sid: Option<&str>) -> String {
    let Some(rest) = strip_prefix_ci(nt, r"\REGISTRY") else {
        return nt.to_owned();
    };
    if !(rest.is_empty() || rest.starts_with('\\')) {
        return nt.to_owned();
    }
    if let Some(tail) = strip_prefix_ci(rest, r"\MACHINE")
        && (tail.is_empty() || tail.starts_with('\\'))
    {
        return format!("HKLM{tail}");
    }
    if let Some(after) = strip_prefix_ci(rest, r"\USER\") {
        let (sid, tail) = after.split_at(after.find('\\').unwrap_or(after.len()));
        if let Some(me) = user_sid {
            if sid.eq_ignore_ascii_case(me) {
                return format!("HKCU{tail}");
            }
            if let Some(base) = sid.get(..me.len())
                && base.eq_ignore_ascii_case(me)
                && sid[me.len()..].eq_ignore_ascii_case("_Classes")
            {
                return format!(r"HKCU\Software\Classes{tail}");
            }
        }
        return format!(r"HKU\{sid}{tail}");
    }
    nt.to_owned()
}

fn join(base: &str, rel: &str) -> String {
    let rel = rel.trim_start_matches('\\');
    if rel.is_empty() {
        base.to_owned()
    } else if base.ends_with('\\') {
        format!("{base}{rel}")
    } else {
        format!(r"{base}\{rel}")
    }
}

/// Full path of an open/create from its base and relative name, if it can be determined.
fn resolve(st: &State, base: u64, base_name: &str, rel: &str) -> Option<String> {
    if rel.starts_with('\\') {
        return Some(map_path(rel, st.user_sid.as_deref()));
    }
    if base != 0
        && let Some(b) = st.registry.lookup(base)
    {
        return Some(join(&b, rel));
    }
    if base_name.starts_with('\\') {
        return Some(join(&map_path(base_name, st.user_sid.as_deref()), rel));
    }
    None
}

fn proc_name(st: &State, pid: u32) -> Option<String> {
    st.processes.lookup(pid).map(|p| p.name.clone())
}

/// `REG_*` name of a registry value type.
pub fn type_name(t: u64) -> String {
    match t {
        0 => "REG_NONE".into(),
        1 => "REG_SZ".into(),
        2 => "REG_EXPAND_SZ".into(),
        3 => "REG_BINARY".into(),
        4 => "REG_DWORD".into(),
        5 => "REG_DWORD_BIG_ENDIAN".into(),
        6 => "REG_LINK".into(),
        7 => "REG_MULTI_SZ".into(),
        8 => "REG_RESOURCE_LIST".into(),
        9 => "REG_FULL_RESOURCE_DESCRIPTOR".into(),
        10 => "REG_RESOURCE_REQUIREMENTS_LIST".into(),
        11 => "REG_QWORD".into(),
        n => format!("REG_UNKNOWN({n})"),
    }
}

/// UTF-16LE bytes -> string, defensively: an odd trailing byte is dropped, unpaired surrogates
/// become U+FFFD, trailing NULs are stripped; never panics.
fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_owned()
}

fn cut_chars(s: String) -> (String, bool) {
    if s.chars().count() <= MAX_STR_CHARS {
        (s, false)
    } else {
        (s.chars().take(MAX_STR_CHARS).collect(), true)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Decodes the captured bytes of a value by registry type. Returns the JSON value and whether
/// the display was shortened (long string, long binary, many MULTI_SZ entries).
pub fn decode_data(ty: u64, bytes: &[u8]) -> (Value, bool) {
    match ty {
        1 | 2 | 6 => {
            let (s, cut) = cut_chars(utf16(bytes));
            (json!(s), cut)
        }
        4 if bytes.len() >= 4 => (
            json!(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            false,
        ),
        5 if bytes.len() >= 4 => (
            json!(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            false,
        ),
        11 if bytes.len() >= 8 => {
            let mut b = [0u8; 8];
            b.copy_from_slice(&bytes[..8]);
            (json!(u64::from_le_bytes(b)), false)
        }
        7 => {
            let text = utf16(bytes);
            let items: Vec<&str> = text.split('\0').collect();
            // The final terminator leaves one empty tail entry.
            let items: Vec<&str> = match items.split_last() {
                Some((&"", rest)) => rest.to_vec(),
                _ => items,
            };
            let mut cut = items.len() > MAX_MULTI_ITEMS;
            let shown: Vec<String> = items
                .iter()
                .take(MAX_MULTI_ITEMS)
                .map(|s| {
                    let (s, c) = cut_chars((*s).to_owned());
                    cut |= c;
                    s
                })
                .collect();
            (json!(shown), cut)
        }
        // REG_BINARY, REG_NONE, short DWORD/QWORD, unknown types: hex.
        _ => {
            let cut = bytes.len() > MAX_BIN_BYTES;
            (json!(hex(&bytes[..bytes.len().min(MAX_BIN_BYTES)])), cut)
        }
    }
}

pub fn normalize(ev: &OwnedEvent, d: &Decoded, st: &mut State, now: Instant) -> Option<Event> {
    match ev.id() {
        EVT_CREATE_KEY => open(ev, d, st, Op::CreateKey),
        EVT_OPEN_KEY => open(ev, d, st, Op::OpenKey),
        EVT_DELETE_KEY => by_key(ev, d, st, Op::DeleteKey),
        EVT_SET_VALUE => by_key(ev, d, st, Op::SetValue),
        EVT_DELETE_VALUE => by_key(ev, d, st, Op::DeleteValue),
        EVT_CLOSE_KEY => {
            if let Some(key) = d.u64("KeyObject") {
                st.registry.on_close(key, ev.timestamp(), now);
            }
            None
        }
        _ => None,
    }
}

fn status_detail(detail: &mut Map<String, Value>, d: &Decoded) {
    let status = d.u64("Status").map(|s| s as u32);
    detail.insert(
        "status".into(),
        status.map_or(Value::Null, |s| json!(format!("{s:#010x}"))),
    );
    if let Some(n) = status.and_then(status_name) {
        detail.insert("status_name".into(), json!(n));
    }
}

fn open(ev: &OwnedEvent, d: &Decoded, st: &mut State, op: Op) -> Option<Event> {
    let key = d.u64("KeyObject").unwrap_or(0);
    let base = d.u64("BaseObject").unwrap_or(0);
    let rel = d.str("RelativeName").unwrap_or_default();
    let path = resolve(st, base, d.str("BaseName").unwrap_or_default(), rel);
    if key != 0
        && let Some(p) = &path
    {
        st.registry.on_open(key, p, ev.timestamp());
    }
    let mut detail = Map::new();
    status_detail(&mut detail, d);
    if op == Op::CreateKey && d.u64("Status") == Some(0) {
        let name = match d.u64("Disposition") {
            Some(1) => Some("created"),
            Some(2) => Some("opened_existing"),
            _ => None,
        };
        if let Some(n) = name {
            detail.insert("disposition".into(), json!(n));
        }
    }
    let unresolved = path.is_none();
    if unresolved {
        detail.insert("relative_name".into(), json!(rel));
        detail.insert("base_object".into(), json!(format!("{base:#x}")));
    }
    Some(Event {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        process: proc_name(st, ev.pid()),
        kind: Kind::Registry,
        op,
        path,
        detail,
        unresolved,
    })
}

/// DeleteKey / SetValue / DeleteValue: the key is known only by its `KeyObject`.
fn by_key(ev: &OwnedEvent, d: &Decoded, st: &mut State, op: Op) -> Option<Event> {
    let key = d.u64("KeyObject")?;
    let path = st.registry.lookup(key).map(|p| p.to_string()).or_else(|| {
        d.str("KeyName")
            .filter(|n| n.starts_with('\\'))
            .map(|n| map_path(n, st.user_sid.as_deref()))
    });
    let mut detail = Map::new();
    status_detail(&mut detail, d);
    if matches!(op, Op::SetValue | Op::DeleteValue) {
        let name = d.str("ValueName").unwrap_or_default();
        detail.insert(
            "value".into(),
            json!(if name.is_empty() { "(Default)" } else { name }),
        );
    }
    if op == Op::SetValue {
        set_value_detail(&mut detail, d, st.reg_data);
    }
    let unresolved = path.is_none();
    if unresolved {
        detail.insert("key_object".into(), json!(format!("{key:#x}")));
    }
    Some(Event {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        process: proc_name(st, ev.pid()),
        kind: Kind::Registry,
        op,
        path,
        detail,
        unresolved,
    })
}

fn captured(d: &Decoded, name: &str) -> Vec<u8> {
    match d.get(name) {
        Some(TdhValue::Bytes(b)) => b.clone(),
        _ => Vec::new(),
    }
}

/// Type and size always; the data itself (and the value it replaces) only with `--reg-data`.
fn set_value_detail(detail: &mut Map<String, Value>, d: &Decoded, with_data: bool) {
    let ty = d.u64("Type");
    let size = d.u64("DataSize");
    if let Some(t) = ty {
        detail.insert("value_type".into(), json!(type_name(t)));
    }
    if let Some(s) = size {
        detail.insert("size".into(), json!(s));
    }
    let prev_ty = d
        .u64("PreviousDataType")
        .filter(|_| d.u64("PreviousDataSize").unwrap_or(0) > 0);
    if let Some(t) = prev_ty {
        detail.insert("previous_type".into(), json!(type_name(t)));
        detail.insert(
            "previous_size".into(),
            json!(d.u64("PreviousDataSize").unwrap_or(0)),
        );
    }
    if !with_data {
        return;
    }
    let data = captured(d, "CapturedData");
    let size_total = size.unwrap_or(0);
    // Truncated whenever the kernel captured less than the value holds, for every value type.
    let captured_size = d.u64("CapturedDataSize").unwrap_or(data.len() as u64);
    let mut truncated = captured_size < size_total;
    let shown = match ty {
        // A genuinely empty value is not the same as "the kernel captured nothing".
        Some(t) if size_total == 0 => decode_data(t, &[]).0,
        Some(t) if !data.is_empty() => {
            let (v, cut) = decode_data(t, &data);
            truncated |= cut;
            v
        }
        _ => Value::Null,
    };
    detail.insert("data".into(), shown);
    if let Some(t) = prev_ty {
        let prev = captured(d, "PreviousData");
        let prev_size = d.u64("PreviousDataSize").unwrap_or(0);
        let prev_captured = d
            .u64("PreviousDataCapturedSize")
            .unwrap_or(prev.len() as u64);
        let mut prev_trunc = prev_captured < prev_size;
        let v = if prev.is_empty() {
            Value::Null
        } else {
            let (v, cut) = decode_data(t, &prev);
            prev_trunc |= cut;
            v
        };
        detail.insert("previous_data".into(), v);
        truncated |= prev_trunc;
    }
    if truncated {
        detail.insert("truncated".into(), json!(true));
    }
}

#[cfg(test)]
mod tests;
