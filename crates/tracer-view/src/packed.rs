//! Compact storage of events (M7 S1).
//!
//! A decoded [`Event`] costs about 900 bytes on the heap (a `serde_json` map per event, an owned
//! `String` per path), which makes a million stored events unaffordable. Here an event becomes a
//! fixed 64-byte [`Packed`] record: the process name and the path are interned `Arc<str>`s (shared
//! by every event that mentions them) and the `detail` map is encoded into a byte arena owned by
//! the chunk. The conversion is lossless: [`PackedRef::to_event`] returns an `Event` equal to the one
//! that was packed, so export and the details panel are unchanged.

use serde_json::{Map, Number, Value};
use std::collections::HashSet;
use std::sync::Arc;
use tracer_engine::model::{Event, Kind, Op};

/// A status string meaning success (`STATUS_SUCCESS`).
pub const SUCCESS: &str = "0x00000000";

/// What `detail.status` looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusVal<'a> {
    /// No `status` key at all.
    Absent,
    /// A `status` key that is not text (a timed-out create carries `null`).
    NotText,
    Text(&'a str),
}

/// What the filter and the styling need to know about an event, so they work on a decoded
/// [`Event`] and on a stored [`PackedRef`] alike.
pub trait EventView {
    fn kind(&self) -> Kind;
    fn op(&self) -> Op;
    fn pid(&self) -> u32;
    fn process(&self) -> Option<&str>;
    fn path(&self) -> Option<&str>;
    fn unresolved(&self) -> bool;
    fn status(&self) -> StatusVal<'_>;
    fn status_name(&self) -> Option<&str>;
    fn old_path(&self) -> Option<&str>;
    /// A paging I/O operation (`detail.paging`): the memory manager moving pages, not the program.
    fn paging(&self) -> bool;
    /// Identity of the (interned) process name, for memoizing string matches; `None` when the
    /// string is not interned.
    fn process_key(&self) -> Option<usize> {
        None
    }
    fn path_key(&self) -> Option<usize> {
        None
    }
    /// The event time (FILETIME ticks) when the form stores one; time-range rules need it.
    fn timestamp(&self) -> Option<i64> {
        None
    }
    /// `true` when the operation reported a failing status. Overridden by the stored form, which
    /// classified the status once at push time.
    fn failed(&self) -> bool
    where
        Self: Sized,
    {
        crate::style::failure_str(self).is_some()
    }
}

impl EventView for Event {
    fn kind(&self) -> Kind {
        self.kind
    }
    fn op(&self) -> Op {
        self.op
    }
    fn pid(&self) -> u32 {
        self.pid
    }
    fn process(&self) -> Option<&str> {
        self.process.as_deref()
    }
    fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }
    fn unresolved(&self) -> bool {
        self.unresolved
    }
    fn status(&self) -> StatusVal<'_> {
        match self.detail.get("status") {
            None => StatusVal::Absent,
            Some(v) => v.as_str().map_or(StatusVal::NotText, StatusVal::Text),
        }
    }
    fn status_name(&self) -> Option<&str> {
        self.detail.get("status_name").and_then(Value::as_str)
    }
    fn old_path(&self) -> Option<&str> {
        self.detail.get("old_path").and_then(Value::as_str)
    }
    fn paging(&self) -> bool {
        self.detail.get("paging") == Some(&Value::Bool(true))
    }
}

/// The status of a stored event, decided once when it is pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusClass {
    /// No `status` key.
    None,
    Ok,
    Failed,
    /// A `status` that is not text: shown as `no status`, counted as a failure.
    NoStatus,
}

// ---- string interning ------------------------------------------------------------------------

/// Estimated heap cost of one interned string besides its bytes (Arc counters, set slot, malloc).
const INTERN_OVERHEAD: usize = 48;

/// Shares one `Arc<str>` per distinct string. Entries nobody else references are dropped by
/// [`Interner::sweep`].
#[derive(Default)]
pub struct Interner {
    set: HashSet<Arc<str>>,
    bytes: usize,
    at_last_sweep: usize,
}

impl Interner {
    pub fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(a) = self.set.get(s) {
            return a.clone();
        }
        let a: Arc<str> = Arc::from(s);
        self.bytes += INTERN_OVERHEAD + s.len();
        self.set.insert(a.clone());
        a
    }

    /// Estimated bytes held by the interned strings (including ones nobody uses until the next sweep).
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    /// Drops the strings only the interner still references.
    pub fn sweep(&mut self) {
        let mut freed = 0;
        self.set.retain(|a| {
            let keep = Arc::strong_count(a) > 1;
            if !keep {
                freed += INTERN_OVERHEAD + a.len();
            }
            keep
        });
        self.bytes -= freed;
        self.at_last_sweep = self.bytes;
    }

    /// Sweeps once the table has grown by a quarter since the last sweep (amortized O(1) per string).
    pub fn maybe_sweep(&mut self) {
        if self.bytes > self.at_last_sweep + self.at_last_sweep / 4 + (64 << 10) {
            self.sweep();
        }
    }
}

// ---- detail codec ----------------------------------------------------------------------------

/// Keys the normalizers emit; encoded as one byte. Any other key is stored by name.
const KNOWN_KEYS: [&str; 25] = [
    "status",
    "status_name",
    "old_path",
    "offset",
    "size",
    "flags",
    "value",
    "value_type",
    "disposition",
    "file_object",
    "key_object",
    "base_object",
    "relative_name",
    "ppid",
    "via",
    "paging",
    "no_cache",
    "truncated",
    "delete_on_close",
    "attributes",
    "data",
    "previous_type",
    "previous_data",
    "image_base",
    "create_options",
];
const KEY_BY_NAME: u8 = 255;

const V_NULL: u8 = 0;
const V_FALSE: u8 = 1;
const V_TRUE: u8 = 2;
const V_U64: u8 = 3;
const V_I64: u8 = 4;
const V_F64: u8 = 5;
const V_STR: u8 = 6;
const V_JSON: u8 = 7;

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(buf: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn get_str<'a>(buf: &mut &'a [u8]) -> Option<&'a str> {
    let n = get_varint(buf)? as usize;
    if buf.len() < n {
        return None;
    }
    let (s, rest) = buf.split_at(n);
    *buf = rest;
    std::str::from_utf8(s).ok()
}

fn encode_detail(map: &Map<String, Value>, out: &mut Vec<u8>) {
    for (k, v) in map {
        match KNOWN_KEYS.iter().position(|n| n == k) {
            Some(i) => out.push(i as u8),
            None => {
                out.push(KEY_BY_NAME);
                put_str(out, k);
            }
        }
        match v {
            Value::Null => out.push(V_NULL),
            Value::Bool(false) => out.push(V_FALSE),
            Value::Bool(true) => out.push(V_TRUE),
            Value::Number(n) => {
                if let Some(u) = n.as_u64() {
                    out.push(V_U64);
                    put_varint(out, u);
                } else if let Some(i) = n.as_i64() {
                    out.push(V_I64);
                    put_varint(out, ((i << 1) ^ (i >> 63)) as u64);
                } else {
                    out.push(V_F64);
                    out.extend_from_slice(&n.as_f64().unwrap_or(0.0).to_bits().to_le_bytes());
                }
            }
            Value::String(s) => {
                out.push(V_STR);
                put_str(out, s);
            }
            Value::Array(_) | Value::Object(_) => {
                out.push(V_JSON);
                put_str(out, &v.to_string());
            }
        }
    }
}

/// One decoded `detail` value, borrowed from the arena.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValRef<'a> {
    Null,
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(&'a str),
    /// An array or object, as JSON text.
    Json(&'a str),
}

impl ValRef<'_> {
    pub fn to_value(self) -> Value {
        match self {
            ValRef::Null => Value::Null,
            ValRef::Bool(b) => Value::Bool(b),
            ValRef::U64(u) => Value::from(u),
            ValRef::I64(i) => Value::from(i),
            ValRef::F64(f) => Number::from_f64(f).map_or(Value::Null, Value::Number),
            ValRef::Str(s) => Value::String(s.to_owned()),
            ValRef::Json(j) => serde_json::from_str(j).unwrap_or(Value::Null),
        }
    }
}

/// Walks an encoded `detail` in its original order.
pub struct DetailIter<'a> {
    buf: &'a [u8],
}

impl<'a> Iterator for DetailIter<'a> {
    type Item = (&'a str, ValRef<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let (&tag, rest) = self.buf.split_first()?;
        self.buf = rest;
        let key: &'a str = if tag == KEY_BY_NAME {
            get_str(&mut self.buf)?
        } else {
            KNOWN_KEYS.get(tag as usize)?
        };
        let (&vt, rest) = self.buf.split_first()?;
        self.buf = rest;
        let val = match vt {
            V_NULL => ValRef::Null,
            V_FALSE => ValRef::Bool(false),
            V_TRUE => ValRef::Bool(true),
            V_U64 => ValRef::U64(get_varint(&mut self.buf)?),
            V_I64 => {
                let z = get_varint(&mut self.buf)?;
                ValRef::I64(((z >> 1) as i64) ^ -((z & 1) as i64))
            }
            V_F64 => {
                let (b, rest) = self.buf.split_first_chunk::<8>()?;
                self.buf = rest;
                ValRef::F64(f64::from_bits(u64::from_le_bytes(*b)))
            }
            V_STR => ValRef::Str(get_str(&mut self.buf)?),
            V_JSON => ValRef::Json(get_str(&mut self.buf)?),
            _ => return None,
        };
        Some((key, val))
    }
}

// ---- the packed record and its chunk -----------------------------------------------------------

const F_UNRESOLVED: u8 = 1;
const F_OLD_PATH: u8 = 2;
const F_PAGING: u8 = 4;

/// One stored event: 64 bytes.
pub struct Packed {
    ts: i64,
    pid: u32,
    tid: u32,
    process: Option<Arc<str>>,
    path: Option<Arc<str>>,
    d_off: u32,
    d_len: u32,
    kind: Kind,
    op: Op,
    flags: u8,
    status: StatusClass,
}

/// Bytes one stored event occupies in a chunk (before its detail bytes and shared strings).
pub const PACKED_SIZE: usize = std::mem::size_of::<Packed>();

/// A run of consecutive events. A chunk is filled while it is the store's tail and never changes
/// once sealed, so readers can hold it in an `Arc` without a lock.
pub struct Chunk {
    first_seq: u64,
    events: Vec<Packed>,
    detail: Vec<u8>,
}

impl Chunk {
    pub fn with_capacity(first_seq: u64, events: usize) -> Self {
        Chunk {
            first_seq,
            events: Vec::with_capacity(events),
            detail: Vec::with_capacity(events * 24),
        }
    }

    pub fn first_seq(&self) -> u64 {
        self.first_seq
    }

    pub fn end_seq(&self) -> u64 {
        self.first_seq + self.events.len() as u64
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Heap bytes of the chunk itself (the interned strings are accounted by the interner).
    pub fn heap_bytes(&self) -> usize {
        self.events.capacity() * PACKED_SIZE + self.detail.capacity()
    }

    pub fn get(&self, i: usize) -> PackedRef<'_> {
        PackedRef { chunk: self, i }
    }

    pub fn iter(&self) -> impl Iterator<Item = PackedRef<'_>> {
        (0..self.events.len()).map(|i| self.get(i))
    }

    pub(crate) fn push(&mut self, ev: &Event, interner: &mut Interner) {
        let d_off = self.detail.len() as u32;
        encode_detail(&ev.detail, &mut self.detail);
        let d_len = self.detail.len() as u32 - d_off;
        let status = match ev.status() {
            StatusVal::Absent => StatusClass::None,
            StatusVal::NotText => StatusClass::NoStatus,
            StatusVal::Text(SUCCESS) => StatusClass::Ok,
            StatusVal::Text(_) => StatusClass::Failed,
        };
        let mut flags = 0;
        if ev.unresolved {
            flags |= F_UNRESOLVED;
        }
        if ev.old_path().is_some() {
            flags |= F_OLD_PATH;
        }
        if ev.paging() {
            flags |= F_PAGING;
        }
        self.events.push(Packed {
            ts: ev.ts,
            pid: ev.pid,
            tid: ev.tid,
            process: ev.process.as_deref().map(|s| interner.intern(s)),
            path: ev.path.as_deref().map(|s| interner.intern(s)),
            d_off,
            d_len,
            kind: ev.kind,
            op: ev.op,
            flags,
            status,
        });
    }

    /// Gives back the spare capacity of a chunk that will not grow any more.
    pub(crate) fn seal(&mut self) {
        self.events.shrink_to_fit();
        self.detail.shrink_to_fit();
    }
}

/// A borrowed view of one stored event.
#[derive(Clone, Copy)]
pub struct PackedRef<'a> {
    chunk: &'a Chunk,
    i: usize,
}

impl<'a> PackedRef<'a> {
    fn p(&self) -> &'a Packed {
        &self.chunk.events[self.i]
    }

    pub fn seq(&self) -> u64 {
        self.chunk.first_seq + self.i as u64
    }
    pub fn ts(&self) -> i64 {
        self.p().ts
    }
    pub fn tid(&self) -> u32 {
        self.p().tid
    }
    pub fn process_arc(&self) -> Option<&'a Arc<str>> {
        self.p().process.as_ref()
    }
    pub fn path_arc(&self) -> Option<&'a Arc<str>> {
        self.p().path.as_ref()
    }
    pub fn status_class(&self) -> StatusClass {
        self.p().status
    }

    /// The encoded `detail` entries in their original order.
    pub fn detail(&self) -> DetailIter<'a> {
        let p = self.p();
        let (o, l) = (p.d_off as usize, p.d_len as usize);
        DetailIter {
            buf: self.chunk.detail.get(o..o + l).unwrap_or(&[]),
        }
    }

    fn detail_str(&self, key: &str) -> Option<&'a str> {
        self.detail().find_map(|(k, v)| match v {
            ValRef::Str(s) if k == key => Some(s),
            _ => None,
        })
    }

    /// Rebuilds the exact `Event` that was stored.
    pub fn to_event(&self) -> Event {
        let p = self.p();
        let mut detail = Map::new();
        for (k, v) in self.detail() {
            detail.insert(k.to_owned(), v.to_value());
        }
        Event {
            ts: p.ts,
            pid: p.pid,
            tid: p.tid,
            process: p.process.as_deref().map(str::to_owned),
            kind: p.kind,
            op: p.op,
            path: p.path.as_deref().map(str::to_owned),
            detail,
            unresolved: p.flags & F_UNRESOLVED != 0,
        }
    }
}

fn arc_key(a: &Arc<str>) -> usize {
    Arc::as_ptr(a).cast::<u8>() as usize
}

impl EventView for PackedRef<'_> {
    fn timestamp(&self) -> Option<i64> {
        Some(self.p().ts)
    }
    fn kind(&self) -> Kind {
        self.p().kind
    }
    fn op(&self) -> Op {
        self.p().op
    }
    fn pid(&self) -> u32 {
        self.p().pid
    }
    fn process(&self) -> Option<&str> {
        self.p().process.as_deref()
    }
    fn path(&self) -> Option<&str> {
        self.p().path.as_deref()
    }
    fn unresolved(&self) -> bool {
        self.p().flags & F_UNRESOLVED != 0
    }
    fn status(&self) -> StatusVal<'_> {
        match self.p().status {
            StatusClass::None => StatusVal::Absent,
            StatusClass::NoStatus => StatusVal::NotText,
            _ => self
                .detail_str("status")
                .map_or(StatusVal::NotText, StatusVal::Text),
        }
    }
    fn status_name(&self) -> Option<&str> {
        self.detail_str("status_name")
    }
    fn old_path(&self) -> Option<&str> {
        if self.p().flags & F_OLD_PATH == 0 {
            return None;
        }
        self.detail_str("old_path")
    }
    fn paging(&self) -> bool {
        self.p().flags & F_PAGING != 0
    }
    fn process_key(&self) -> Option<usize> {
        self.p().process.as_ref().map(arc_key)
    }
    fn path_key(&self) -> Option<usize> {
        self.p().path.as_ref().map(arc_key)
    }
    fn failed(&self) -> bool {
        matches!(self.p().status, StatusClass::Failed | StatusClass::NoStatus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(detail: Value) -> Event {
        Event {
            ts: 123,
            pid: 7,
            tid: 8,
            process: Some("a.exe".into()),
            kind: Kind::File,
            op: Op::Open,
            path: Some("C:\\x".into()),
            detail: detail.as_object().cloned().unwrap_or_default(),
            unresolved: true,
        }
    }

    fn round_trip(e: &Event) -> Event {
        let mut i = Interner::default();
        let mut c = Chunk::with_capacity(10, 4);
        c.push(e, &mut i);
        c.get(0).to_event()
    }

    #[test]
    fn every_value_type_survives_the_codec() {
        let e = event(json!({
            "status": "0xc0000034", "status_name": "OBJECT_NAME_NOT_FOUND", "size": 4096,
            "neg": -5, "big": u64::MAX, "min": i64::MIN, "f": 1.5, "t": true, "f2": false,
            "n": null, "arr": [1, "two", {"k": 3}], "obj": {"a": {"b": []}}, "": "empty key",
            "uni": "ünï\u{1F600}"
        }));
        assert_eq!(round_trip(&e), e);
    }

    #[test]
    fn empty_detail_and_missing_strings_round_trip() {
        let mut e = event(json!({}));
        e.process = None;
        e.path = None;
        e.unresolved = false;
        assert_eq!(round_trip(&e), e);
    }

    #[test]
    fn the_stored_form_serializes_like_the_original() {
        let e = event(json!({"status": "0x0", "old_path": "C:\\old", "size": 1}));
        let a = serde_json::to_string(&e).unwrap();
        let b = serde_json::to_string(&round_trip(&e)).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn status_is_classified_once_and_agrees_with_the_decoded_event() {
        let mut i = Interner::default();
        let mut c = Chunk::with_capacity(0, 8);
        let cases = [
            (json!({}), StatusClass::None),
            (json!({"status": "0x00000000"}), StatusClass::Ok),
            (json!({"status": "0xc0000034"}), StatusClass::Failed),
            (json!({"status": null}), StatusClass::NoStatus),
        ];
        for (d, _) in &cases {
            c.push(&event(d.clone()), &mut i);
        }
        for (n, (d, class)) in cases.iter().enumerate() {
            let r = c.get(n);
            assert_eq!(r.status_class(), *class);
            assert_eq!(r.failed(), event(d.clone()).failed(), "{d}");
        }
    }

    #[test]
    fn equal_strings_share_one_allocation_and_unused_ones_are_swept() {
        let mut i = Interner::default();
        let mut c = Chunk::with_capacity(0, 4);
        c.push(&event(json!({})), &mut i);
        c.push(&event(json!({})), &mut i);
        assert!(Arc::ptr_eq(
            c.get(0).path_arc().unwrap(),
            c.get(1).path_arc().unwrap()
        ));
        assert_eq!(i.len(), 2, "one process name and one path");
        i.sweep();
        assert_eq!(i.len(), 2, "still referenced by the chunk");
        drop(c);
        i.sweep();
        assert!(i.is_empty());
        assert_eq!(i.bytes(), 0);
    }

    #[test]
    fn a_packed_record_stays_64_bytes() {
        assert_eq!(PACKED_SIZE, 64);
    }
}
