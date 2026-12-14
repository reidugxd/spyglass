//! TDH (Trace Data Helper): turns a raw event payload into named, typed properties.
//!
//! Every manifest-based event has a *schema* (names and types of its payload fields).
//! `TdhGetEventInformation` returns it as a `TRACE_EVENT_INFO` blob. Asking TDH for every
//! event is slow, so schemas are parsed once into our own [`Schema`] and cached by
//! `(provider, event id, version, opcode)`. The payload is then decoded by a small
//! hand-written offset walker ([`decode_properties`]), which is pure and unit-testable.

use crate::record::OwnedEvent;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Diagnostics::Etw::*;
use windows::core::GUID;

// ---------------------------------------------------------------- schema

const F_STRUCT: i32 = 0x1;
const F_PARAM_LENGTH: i32 = 0x2;
const F_PARAM_COUNT: i32 = 0x4;
const F_FIXED_LENGTH: i32 = 0x10;
const F_FIXED_COUNT: i32 = 0x20;

/// Max nesting of struct properties we are willing to follow.
const MAX_DEPTH: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropSchema {
    pub name: String,
    pub in_type: u16,
    pub out_type: u16,
    pub flags: i32,
    /// Element count, or the index of the property holding it (`F_PARAM_COUNT`).
    pub count: u16,
    /// Length in bytes, or the index of the property holding it (`F_PARAM_LENGTH`).
    pub length: u16,
    pub struct_start: u16,
    pub struct_members: u16,
}

impl PropSchema {
    pub fn is_struct(&self) -> bool {
        self.flags & F_STRUCT != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Schema {
    pub provider_name: String,
    pub task_name: String,
    pub opcode_name: String,
    pub props: Vec<PropSchema>,
    /// The first `top_level` entries of `props` are the event's own fields; the rest are
    /// struct members referenced by index.
    pub top_level: usize,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TdhError {
    #[error("{api} failed with Win32 error {code}")]
    Api { api: &'static str, code: u32 },
    #[error("malformed TRACE_EVENT_INFO: {0}")]
    BadSchema(&'static str),
    #[error("payload too short: property '{prop}' needs {need} bytes at offset {at}, {have} left")]
    Truncated {
        prop: String,
        need: usize,
        at: usize,
        have: usize,
    },
    #[error("unsupported in-type {in_type} for property '{prop}'")]
    UnknownInType { prop: String, in_type: u16 },
    #[error("property '{prop}' refers to missing or non-numeric property index {index}")]
    BadReference { prop: String, index: u16 },
    #[error("struct nesting too deep in property '{0}'")]
    TooDeep(String),
}

/// 8-aligned byte buffer that TDH writes a `TRACE_EVENT_INFO` into.
struct TdhBuffer {
    words: Vec<u64>,
    len: usize,
}

impl TdhBuffer {
    fn with_len(len: usize) -> Self {
        Self {
            words: vec![0u64; len.div_ceil(8).max(1)],
            len,
        }
    }
    fn as_mut_info(&mut self) -> *mut TRACE_EVENT_INFO {
        self.words.as_mut_ptr().cast()
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: `words` owns at least `len` initialised bytes; u64 -> u8 is always valid.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), self.len) }
    }
}

/// Attempts of the size-query/fill protocol before giving up: the required size can change
/// between the two calls (TDH loads provider manifests lazily and other threads may be doing the
/// same), so a second `ERROR_INSUFFICIENT_BUFFER` is retried with the new size.
const TDH_MAX_ATTEMPTS: usize = 8;

/// Runs the TDH size-query + fill protocol, retrying while the buffer keeps being too small.
fn fetch_info(
    mut call: impl FnMut(Option<*mut TRACE_EVENT_INFO>, *mut u32) -> u32,
    api: &'static str,
) -> Result<TdhBuffer, TdhError> {
    let mut size = 0u32;
    let mut buf: Option<TdhBuffer> = None;
    for _ in 0..TDH_MAX_ATTEMPTS {
        let rc = match buf.as_mut() {
            None => call(None, &mut size),
            Some(b) => call(Some(b.as_mut_info()), &mut size),
        };
        if rc == ERROR_INSUFFICIENT_BUFFER.0 {
            buf = Some(TdhBuffer::with_len(size as usize));
            continue;
        }
        return match (rc, buf) {
            (rc, Some(mut b)) if rc == ERROR_SUCCESS.0 => {
                b.len = (size as usize).min(b.words.len() * 8);
                Ok(b)
            }
            (rc, _) => Err(TdhError::Api { api, code: rc }),
        };
    }
    Err(TdhError::Api {
        api,
        code: ERROR_INSUFFICIENT_BUFFER.0,
    })
}

fn read_wstr(bytes: &[u8], offset: u32) -> Option<String> {
    let start = offset as usize;
    if start == 0 || start >= bytes.len() {
        return None;
    }
    let mut units = Vec::new();
    for pair in bytes[start..].as_chunks::<2>().0 {
        let u = u16::from_le_bytes(*pair);
        if u == 0 {
            return Some(String::from_utf16_lossy(&units));
        }
        units.push(u);
    }
    None // not terminated inside the buffer
}

fn parse_schema(buf: &TdhBuffer) -> Result<Schema, TdhError> {
    let bytes = buf.bytes();
    let array_off = std::mem::offset_of!(TRACE_EVENT_INFO, EventPropertyInfoArray);
    if bytes.len() < array_off {
        return Err(TdhError::BadSchema(
            "buffer shorter than TRACE_EVENT_INFO header",
        ));
    }
    // SAFETY: the buffer is 8-aligned and at least `array_off` bytes long, which covers every
    // field of the fixed header we read through this reference.
    let info = unsafe { &*buf.words.as_ptr().cast::<TRACE_EVENT_INFO>() };
    let count = info.PropertyCount as usize;
    let top_level = info.TopLevelPropertyCount as usize;
    let needed = count
        .checked_mul(size_of::<EVENT_PROPERTY_INFO>())
        .and_then(|n| n.checked_add(array_off))
        .ok_or(TdhError::BadSchema("property count overflow"))?;
    if needed > bytes.len() {
        return Err(TdhError::BadSchema("property array exceeds buffer"));
    }
    if top_level > count {
        return Err(TdhError::BadSchema(
            "top-level count exceeds property count",
        ));
    }
    let mut props = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: `i < count` and the bounds check above guarantees element `i` lies inside
        // the buffer; EVENT_PROPERTY_INFO has alignment 4, satisfied by the 8-aligned base.
        let p = unsafe { &*info.EventPropertyInfoArray.as_ptr().add(i) };
        let flags = p.Flags.0;
        // SAFETY: reading plain-integer union fields; every bit pattern is valid.
        let (in_type, out_type, struct_start, struct_members, count_f, length_f) = unsafe {
            if flags & F_STRUCT != 0 {
                (
                    0,
                    0,
                    p.Anonymous1.structType.StructStartIndex,
                    p.Anonymous1.structType.NumOfStructMembers,
                    p.Anonymous2.count,
                    p.Anonymous3.length,
                )
            } else {
                (
                    p.Anonymous1.nonStructType.InType,
                    p.Anonymous1.nonStructType.OutType,
                    0,
                    0,
                    p.Anonymous2.count,
                    p.Anonymous3.length,
                )
            }
        };
        if flags & F_STRUCT != 0 && usize::from(struct_start) + usize::from(struct_members) > count
        {
            return Err(TdhError::BadSchema("struct members exceed property array"));
        }
        props.push(PropSchema {
            name: read_wstr(bytes, p.NameOffset).unwrap_or_else(|| format!("prop{i}")),
            in_type,
            out_type,
            flags,
            count: count_f,
            length: length_f,
            struct_start,
            struct_members,
        });
    }
    Ok(Schema {
        provider_name: read_wstr(bytes, info.ProviderNameOffset).unwrap_or_default(),
        task_name: read_wstr(bytes, info.TaskNameOffset).unwrap_or_default(),
        opcode_name: read_wstr(bytes, info.OpcodeNameOffset).unwrap_or_default(),
        props,
        top_level,
    })
}

/// Schema of a live event, via `TdhGetEventInformation`.
pub fn schema_for_event(ev: &OwnedEvent) -> Result<Schema, TdhError> {
    let rec = ev.to_event_record();
    let buf = fetch_info(
        |b, size| {
            // SAFETY: `rec` points into `ev`, which outlives the call; `b`/`size` follow the
            // documented two-call protocol managed by `fetch_info`.
            unsafe { TdhGetEventInformation(&rec, None, b, size) }
        },
        "TdhGetEventInformation",
    )?;
    parse_schema(&buf)
}

/// Schema straight from the provider manifest, without a live event (works unelevated).
pub fn schema_from_manifest(provider: &GUID, desc: &EVENT_DESCRIPTOR) -> Result<Schema, TdhError> {
    let buf = fetch_info(
        |b, size| {
            // SAFETY: both pointers reference locals/borrows that outlive the call.
            unsafe { TdhGetManifestEventInformation(provider, desc, b, size) }
        },
        "TdhGetManifestEventInformation",
    )?;
    parse_schema(&buf)
}

/// An event descriptor as found in a manifest, for code (tests, benches) that builds synthetic
/// events without depending on the `windows` crate.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct PublicDescriptor(pub EVENT_DESCRIPTOR);

/// All event descriptors a provider manifest declares.
pub fn manifest_events(provider: &GUID) -> Result<Vec<EVENT_DESCRIPTOR>, TdhError> {
    const API: &str = "TdhEnumerateManifestProviderEvents";
    let mut size = 0u32;
    let mut words: Vec<u64> = Vec::new();
    for _ in 0..TDH_MAX_ATTEMPTS {
        let info = if words.is_empty() {
            None
        } else {
            Some(words.as_mut_ptr().cast::<PROVIDER_EVENT_INFO>())
        };
        // SAFETY: with `info` set, `words` is 8-aligned and `size` bytes long as requested by the
        // previous call; without it this is the documented size query.
        let rc = unsafe { TdhEnumerateManifestProviderEvents(provider, info, &mut size) };
        if rc == ERROR_INSUFFICIENT_BUFFER.0 {
            words = vec![0u64; (size as usize).div_ceil(8).max(1)];
            continue;
        }
        if rc != ERROR_SUCCESS.0 || words.is_empty() {
            return Err(TdhError::Api { api: API, code: rc });
        }
        let info = words.as_ptr().cast::<PROVIDER_EVENT_INFO>();
        // SAFETY: the call succeeded, so the header is initialised.
        let n = unsafe { (*info).NumberOfEvents } as usize;
        let need = std::mem::offset_of!(PROVIDER_EVENT_INFO, EventDescriptorsArray)
            + n * size_of::<EVENT_DESCRIPTOR>();
        if need > words.len() * 8 {
            return Err(TdhError::BadSchema("event descriptor array exceeds buffer"));
        }
        // SAFETY: `first..first+n` lies inside `words`, checked just above.
        let first = unsafe { (*info).EventDescriptorsArray.as_ptr() };
        // SAFETY: as above.
        return Ok(unsafe { std::slice::from_raw_parts(first, n) }.to_vec());
    }
    Err(TdhError::Api {
        api: API,
        code: ERROR_INSUFFICIENT_BUFFER.0,
    })
}

/// Manifest schema of one event id/version (the highest version when `version` is `None`).
pub fn manifest_schema(provider: &GUID, id: u16, version: Option<u8>) -> Result<Schema, TdhError> {
    let desc = manifest_events(provider)?
        .into_iter()
        .filter(|d| d.Id == id && version.is_none_or(|v| d.Version == v))
        .max_by_key(|d| d.Version)
        .ok_or(TdhError::Api {
            api: "manifest_schema",
            code: 1168,
        })?;
    schema_from_manifest(provider, &desc)
}

// ---------------------------------------------------------------- cache

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SchemaKey {
    provider: u128,
    id: u16,
    version: u8,
    opcode: u8,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub failures: u64,
}

/// Schema cache keyed by `(provider GUID, event id, version, opcode)`. Failed lookups are
/// cached too, so an event without a schema costs one TDH call, not one per event.
#[derive(Default)]
pub struct SchemaCache {
    map: HashMap<SchemaKey, Option<Arc<Schema>>>,
    pub stats: CacheStats,
}

impl SchemaCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&mut self, ev: &OwnedEvent) -> Option<Arc<Schema>> {
        self.get_with(ev, schema_for_event)
    }

    /// Cached entries (including the definitive "no schema" ones).
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `get` with an injectable fetcher (tests). Only a definitive "no such schema"
    /// (`ERROR_NOT_FOUND`) is cached as a failure; any other error may be transient and is retried
    /// on the next event of that kind.
    fn get_with(
        &mut self,
        ev: &OwnedEvent,
        fetch: impl FnOnce(&OwnedEvent) -> Result<Schema, TdhError>,
    ) -> Option<Arc<Schema>> {
        let key = SchemaKey {
            provider: ev.provider().to_u128(),
            id: ev.id(),
            version: ev.version(),
            opcode: ev.opcode(),
        };
        if let Some(hit) = self.map.get(&key) {
            self.stats.hits += 1;
            return hit.clone();
        }
        self.stats.misses += 1;
        match fetch(ev) {
            Ok(s) => {
                let schema = Arc::new(s);
                self.map.insert(key, Some(Arc::clone(&schema)));
                Some(schema)
            }
            Err(e) => {
                self.stats.failures += 1;
                tracing::debug!(error = %e, id = ev.id(), version = ev.version(), "no TDH schema");
                if matches!(e, TdhError::Api { code, .. } if code == ERROR_NOT_FOUND.0) {
                    self.map.insert(key, None);
                }
                None
            }
        }
    }
}

// ---------------------------------------------------------------- values

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Unsigned(u64),
    Signed(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Guid(GUID),
    /// Raw FILETIME ticks (convert with [`crate::time::filetime_to_rfc3339`]).
    FileTime(i64),
    /// Already-formatted `YYYY-MM-DDTHH:MM:SS.mmmZ`.
    SystemTime(String),
    Sid(String),
    Hex(u64),
    Pointer(u64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Struct(Vec<(String, Value)>),
}

impl Value {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Unsigned(v) | Value::Hex(v) | Value::Pointer(v) => Some(*v),
            Value::Signed(v) => u64::try_from(*v).ok(),
            Value::Bool(b) => Some(u64::from(*b)),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Sid(s) | Value::SystemTime(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_filetime(&self) -> Option<i64> {
        match self {
            Value::FileTime(t) => Some(*t),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Unsigned(v) => write!(f, "{v}"),
            Value::Signed(v) => write!(f, "{v}"),
            Value::Float(v) => write!(f, "{v}"),
            Value::Bool(v) => write!(f, "{v}"),
            Value::Str(s) | Value::Sid(s) | Value::SystemTime(s) => write!(f, "{s:?}"),
            Value::Guid(g) => write!(f, "{g:?}"),
            Value::FileTime(t) => write!(f, "{}", crate::time::filetime_to_rfc3339(*t)),
            Value::Hex(v) | Value::Pointer(v) => write!(f, "{v:#x}"),
            Value::Bytes(b) => {
                write!(f, "[")?;
                for (i, byte) in b.iter().take(32).enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    write!(f, "{byte:02x}")?;
                }
                if b.len() > 32 {
                    write!(f, " ... ({} bytes)", b.len())?;
                }
                write!(f, "]")
            }
            Value::List(items) => {
                write!(f, "[")?;
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "]")
            }
            Value::Struct(fields) => {
                write!(f, "{{")?;
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}={v}")?;
                }
                write!(f, "}}")
            }
        }
    }
}

/// Decoded payload: ordered `(name, value)` pairs plus how many payload bytes were consumed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Decoded {
    pub props: Vec<(String, Value)>,
    pub consumed: usize,
}

impl Decoded {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.props.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
    pub fn u64(&self, name: &str) -> Option<u64> {
        self.get(name).and_then(Value::as_u64)
    }
    pub fn str(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Value::as_str)
    }
}

// ---------------------------------------------------------------- decoder

const T_UNICODESTRING: u16 = TDH_INTYPE_UNICODESTRING.0 as u16;
const T_ANSISTRING: u16 = TDH_INTYPE_ANSISTRING.0 as u16;
const T_INT8: u16 = TDH_INTYPE_INT8.0 as u16;
const T_UINT8: u16 = TDH_INTYPE_UINT8.0 as u16;
const T_INT16: u16 = TDH_INTYPE_INT16.0 as u16;
const T_UINT16: u16 = TDH_INTYPE_UINT16.0 as u16;
const T_INT32: u16 = TDH_INTYPE_INT32.0 as u16;
const T_UINT32: u16 = TDH_INTYPE_UINT32.0 as u16;
const T_INT64: u16 = TDH_INTYPE_INT64.0 as u16;
const T_UINT64: u16 = TDH_INTYPE_UINT64.0 as u16;
const T_FLOAT: u16 = TDH_INTYPE_FLOAT.0 as u16;
const T_DOUBLE: u16 = TDH_INTYPE_DOUBLE.0 as u16;
const T_BOOLEAN: u16 = TDH_INTYPE_BOOLEAN.0 as u16;
const T_BINARY: u16 = TDH_INTYPE_BINARY.0 as u16;
const T_GUID: u16 = TDH_INTYPE_GUID.0 as u16;
const T_POINTER: u16 = TDH_INTYPE_POINTER.0 as u16;
const T_FILETIME: u16 = TDH_INTYPE_FILETIME.0 as u16;
const T_SYSTEMTIME: u16 = TDH_INTYPE_SYSTEMTIME.0 as u16;
const T_SID: u16 = TDH_INTYPE_SID.0 as u16;
const T_HEXINT32: u16 = TDH_INTYPE_HEXINT32.0 as u16;
const T_HEXINT64: u16 = TDH_INTYPE_HEXINT64.0 as u16;
const T_MANIFEST_COUNTEDSTRING: u16 = TDH_INTYPE_MANIFEST_COUNTEDSTRING.0 as u16;
const T_MANIFEST_COUNTEDANSISTRING: u16 = TDH_INTYPE_MANIFEST_COUNTEDANSISTRING.0 as u16;
const T_MANIFEST_COUNTEDBINARY: u16 = TDH_INTYPE_MANIFEST_COUNTEDBINARY.0 as u16;
const T_COUNTEDSTRING: u16 = TDH_INTYPE_COUNTEDSTRING.0 as u16;
const T_COUNTEDANSISTRING: u16 = TDH_INTYPE_COUNTEDANSISTRING.0 as u16;
const T_REVERSEDCOUNTEDSTRING: u16 = TDH_INTYPE_REVERSEDCOUNTEDSTRING.0 as u16;
const T_REVERSEDCOUNTEDANSISTRING: u16 = TDH_INTYPE_REVERSEDCOUNTEDANSISTRING.0 as u16;
const T_NONNULLTERMINATEDSTRING: u16 = TDH_INTYPE_NONNULLTERMINATEDSTRING.0 as u16;
const T_NONNULLTERMINATEDANSISTRING: u16 = TDH_INTYPE_NONNULLTERMINATEDANSISTRING.0 as u16;
const T_UNICODECHAR: u16 = TDH_INTYPE_UNICODECHAR.0 as u16;
const T_ANSICHAR: u16 = TDH_INTYPE_ANSICHAR.0 as u16;
const T_SIZET: u16 = TDH_INTYPE_SIZET.0 as u16;
const T_HEXDUMP: u16 = TDH_INTYPE_HEXDUMP.0 as u16;
const T_WBEMSID: u16 = TDH_INTYPE_WBEMSID.0 as u16;
const T_NULL: u16 = TDH_INTYPE_NULL.0 as u16;

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize, prop: &str) -> Result<&'a [u8], TdhError> {
        let have = self.data.len().saturating_sub(self.pos);
        if n > have {
            return Err(TdhError::Truncated {
                prop: prop.to_owned(),
                need: n,
                at: self.pos,
                have,
            });
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn rest(&self) -> &'a [u8] {
        &self.data[self.pos.min(self.data.len())..]
    }
}

fn le_uint(b: &[u8]) -> u64 {
    b.iter()
        .rev()
        .fold(0u64, |acc, &x| (acc << 8) | u64::from(x))
}

fn sign_extend(v: u64, bytes: usize) -> i64 {
    let shift = 64 - 8 * bytes as u32;
    ((v << shift) as i64) >> shift
}

fn utf16_lossy(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Formats a binary SID as `S-1-5-21-...`.
pub fn format_sid(sid: &[u8]) -> Option<String> {
    let (&revision, &subs) = (sid.first()?, sid.get(1)?);
    let len = 8 + 4 * usize::from(subs);
    if sid.len() < len {
        return None;
    }
    let auth = sid
        .get(2..8)?
        .iter()
        .fold(0u64, |a, &x| (a << 8) | u64::from(x));
    let mut s = format!("S-{revision}-{auth}");
    for chunk in sid.get(8..len)?.as_chunks::<4>().0 {
        s.push_str(&format!("-{}", u32::from_le_bytes(*chunk)));
    }
    Some(s)
}

fn sid_len(rest: &[u8]) -> Option<usize> {
    Some(8 + 4 * usize::from(*rest.get(1)?))
}

fn systemtime_string(b: &[u8]) -> String {
    let w = |i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    // SYSTEMTIME: year, month, dayOfWeek, day, hour, minute, second, ms
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        w(0),
        w(1),
        w(3),
        w(4),
        w(5),
        w(6),
        w(7)
    )
}

/// Decodes one scalar element. `len` is the explicit length in bytes, if the schema has one.
fn decode_scalar(
    prop: &PropSchema,
    len: Option<usize>,
    cur: &mut Cursor<'_>,
    ptr_size: usize,
) -> Result<Value, TdhError> {
    let name = prop.name.as_str();
    let unsigned = |cur: &mut Cursor<'_>, n: usize| -> Result<u64, TdhError> {
        Ok(le_uint(cur.take(n, name)?))
    };
    Ok(match prop.in_type {
        T_NULL => Value::Bytes(Vec::new()),
        T_UINT8 => Value::Unsigned(unsigned(cur, 1)?),
        T_UINT16 => Value::Unsigned(unsigned(cur, 2)?),
        T_UINT32 => Value::Unsigned(unsigned(cur, 4)?),
        T_UINT64 => Value::Unsigned(unsigned(cur, 8)?),
        T_INT8 => Value::Signed(sign_extend(unsigned(cur, 1)?, 1)),
        T_INT16 => Value::Signed(sign_extend(unsigned(cur, 2)?, 2)),
        T_INT32 => Value::Signed(sign_extend(unsigned(cur, 4)?, 4)),
        T_INT64 => Value::Signed(unsigned(cur, 8)? as i64),
        T_FLOAT => Value::Float(f64::from(f32::from_bits(unsigned(cur, 4)? as u32))),
        T_DOUBLE => Value::Float(f64::from_bits(unsigned(cur, 8)?)),
        T_BOOLEAN => Value::Bool(unsigned(cur, 4)? != 0),
        T_HEXINT32 => Value::Hex(unsigned(cur, 4)?),
        T_HEXINT64 => Value::Hex(unsigned(cur, 8)?),
        T_POINTER => Value::Pointer(unsigned(cur, ptr_size)?),
        T_SIZET => Value::Unsigned(unsigned(cur, ptr_size)?),
        T_FILETIME => Value::FileTime(unsigned(cur, 8)? as i64),
        T_UNICODECHAR => Value::Str(utf16_lossy(cur.take(2, name)?)),
        T_ANSICHAR => Value::Str(String::from_utf8_lossy(cur.take(1, name)?).into_owned()),
        T_GUID => {
            let b = cur.take(16, name)?;
            let mut d4 = [0u8; 8];
            d4.copy_from_slice(&b[8..16]);
            Value::Guid(GUID::from_values(
                le_uint(&b[0..4]) as u32,
                le_uint(&b[4..6]) as u16,
                le_uint(&b[6..8]) as u16,
                d4,
            ))
        }
        T_SYSTEMTIME => Value::SystemTime(systemtime_string(cur.take(16, name)?)),
        T_SID | T_WBEMSID => {
            if prop.in_type == T_WBEMSID {
                cur.take(2 * ptr_size, name)?; // TOKEN_USER prefix: Sid pointer + attributes
            }
            let n = sid_len(cur.rest()).ok_or_else(|| TdhError::Truncated {
                prop: name.to_owned(),
                need: 8,
                at: cur.pos,
                have: cur.rest().len(),
            })?;
            let raw = cur.take(n, name)?;
            Value::Sid(format_sid(raw).unwrap_or_default())
        }
        T_UNICODESTRING => {
            let raw = match len {
                Some(n) => cur.take(n, name)?,
                None => {
                    // NUL-terminated; tolerate a missing terminator by taking the rest.
                    let rest = cur.rest();
                    let end = rest
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .position(|p| *p == [0, 0])
                        .map_or(rest.len() & !1, |i| i * 2);
                    let s = cur.take(end, name)?;
                    if cur.rest().len() >= 2 {
                        cur.take(2, name)?;
                    }
                    s
                }
            };
            Value::Str(utf16_lossy(raw).trim_end_matches('\0').to_owned())
        }
        T_ANSISTRING => {
            let raw = match len {
                Some(n) => cur.take(n, name)?,
                None => {
                    let rest = cur.rest();
                    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
                    let s = cur.take(end, name)?;
                    if !cur.rest().is_empty() {
                        cur.take(1, name)?;
                    }
                    s
                }
            };
            // The ANSI code page is not recorded in the event; UTF-8 lossy is exact for ASCII.
            Value::Str(
                String::from_utf8_lossy(raw)
                    .trim_end_matches('\0')
                    .to_owned(),
            )
        }
        T_MANIFEST_COUNTEDSTRING
        | T_COUNTEDSTRING
        | T_REVERSEDCOUNTEDSTRING
        | T_MANIFEST_COUNTEDANSISTRING
        | T_COUNTEDANSISTRING
        | T_REVERSEDCOUNTEDANSISTRING
        | T_MANIFEST_COUNTEDBINARY => {
            let hdr = cur.take(2, name)?;
            let n = if matches!(
                prop.in_type,
                T_REVERSEDCOUNTEDSTRING | T_REVERSEDCOUNTEDANSISTRING
            ) {
                usize::from(u16::from_be_bytes([hdr[0], hdr[1]]))
            } else {
                usize::from(u16::from_le_bytes([hdr[0], hdr[1]]))
            };
            let raw = cur.take(n, name)?;
            match prop.in_type {
                T_MANIFEST_COUNTEDSTRING | T_COUNTEDSTRING | T_REVERSEDCOUNTEDSTRING => {
                    Value::Str(utf16_lossy(raw))
                }
                T_MANIFEST_COUNTEDBINARY => Value::Bytes(raw.to_vec()),
                _ => Value::Str(String::from_utf8_lossy(raw).into_owned()),
            }
        }
        T_NONNULLTERMINATEDSTRING | T_NONNULLTERMINATEDANSISTRING => {
            let n = len.unwrap_or_else(|| cur.rest().len());
            let raw = cur.take(n, name)?;
            if prop.in_type == T_NONNULLTERMINATEDSTRING {
                Value::Str(utf16_lossy(raw))
            } else {
                Value::Str(String::from_utf8_lossy(raw).into_owned())
            }
        }
        T_BINARY | T_HEXDUMP => {
            let n = len.unwrap_or_else(|| cur.rest().len());
            Value::Bytes(cur.take(n, name)?.to_vec())
        }
        other => {
            return Err(TdhError::UnknownInType {
                prop: name.to_owned(),
                in_type: other,
            });
        }
    })
}

fn reference(nums: &[Option<u64>], prop: &PropSchema, index: u16) -> Result<usize, TdhError> {
    nums.get(usize::from(index))
        .copied()
        .flatten()
        .map(|v| v as usize)
        .ok_or_else(|| TdhError::BadReference {
            prop: prop.name.clone(),
            index,
        })
}

fn decode_prop(
    schema: &Schema,
    idx: usize,
    cur: &mut Cursor<'_>,
    ptr_size: usize,
    nums: &mut [Option<u64>],
    depth: u32,
) -> Result<Value, TdhError> {
    let Some(prop) = schema.props.get(idx) else {
        return Err(TdhError::BadSchema("property index out of range"));
    };
    if depth > MAX_DEPTH {
        return Err(TdhError::TooDeep(prop.name.clone()));
    }
    let is_array = prop.flags & (F_PARAM_COUNT | F_FIXED_COUNT) != 0;
    let count = if prop.flags & F_PARAM_COUNT != 0 {
        reference(nums, prop, prop.count)?
    } else if is_array {
        usize::from(prop.count)
    } else {
        1
    };
    // Even the smallest element consumes a byte (NUL terminators), so a count beyond the
    // remaining payload is malformed. This also bounds zero-size elements (NULL in-type).
    let remaining = cur.data.len().saturating_sub(cur.pos);
    if count > remaining + 1 {
        return Err(TdhError::Truncated {
            prop: prop.name.clone(),
            need: count,
            at: cur.pos,
            have: remaining,
        });
    }
    let len = if prop.flags & F_PARAM_LENGTH != 0 {
        Some(reference(nums, prop, prop.length)?)
    } else if prop.flags & F_FIXED_LENGTH != 0 || prop.length != 0 {
        Some(usize::from(prop.length))
    } else {
        None
    };

    let mut items = Vec::new();
    for _ in 0..count {
        let v = if prop.is_struct() {
            let start = usize::from(prop.struct_start);
            let mut fields = Vec::with_capacity(usize::from(prop.struct_members));
            for m in start..start + usize::from(prop.struct_members) {
                let child = decode_prop(schema, m, cur, ptr_size, nums, depth + 1)?;
                let name = schema
                    .props
                    .get(m)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                fields.push((name, child));
            }
            Value::Struct(fields)
        } else {
            decode_scalar(prop, len, cur, ptr_size)?
        };
        items.push(v);
    }
    let value = if is_array {
        Value::List(items)
    } else {
        items.pop().unwrap_or(Value::Bytes(Vec::new()))
    };
    if let Some(slot) = nums.get_mut(idx) {
        *slot = value.as_u64();
    }
    Ok(value)
}

/// Walks the payload with the schema. Stops at the first problem (unknown type, truncated
/// data, bad reference): guessing offsets would silently produce wrong values.
pub fn decode_properties(
    schema: &Schema,
    data: &[u8],
    ptr_size: usize,
) -> Result<Decoded, TdhError> {
    let mut cur = Cursor { data, pos: 0 };
    let mut nums = vec![None; schema.props.len()];
    let mut props = Vec::with_capacity(schema.top_level);
    for idx in 0..schema.top_level {
        let v = decode_prop(schema, idx, &mut cur, ptr_size, &mut nums, 0)?;
        let name = schema
            .props
            .get(idx)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        props.push((name, v));
    }
    Ok(Decoded {
        props,
        consumed: cur.pos,
    })
}

/// Convenience: schema lookup (cached) + decode of a live event.
pub fn decode_event(
    cache: &mut SchemaCache,
    ev: &OwnedEvent,
) -> Result<(Arc<Schema>, Decoded), TdhError> {
    let schema = cache.get(ev).ok_or(TdhError::Api {
        api: "TdhGetEventInformation",
        code: 1168,
    })?;
    let decoded = decode_properties(&schema, &ev.user_data, ev.pointer_size())?;
    Ok((schema, decoded))
}

#[cfg(test)]
mod tests;
