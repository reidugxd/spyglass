//! ETW controller: start a real-time session, enable providers, stop it.
//!
//! A *session* (a.k.a. logger) is a kernel object that owns a set of memory buffers.
//! Providers are *enabled* into a session, events land in its buffers, and a consumer
//! reads them. `Session` is the RAII owner: dropping it always stops the session.

use crate::error::{Error, Result, check};
use crate::provider::Provider;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_MORE_DATA, WIN32_ERROR};
use windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, ControlTraceW, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_ENABLE_PROPERTY_STACK_TRACE, EVENT_FILTER_DESCRIPTOR,
    EVENT_FILTER_EVENT_ID, EVENT_FILTER_TYPE_EVENT_ID, EVENT_TRACE_CONTROL_FLUSH,
    EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, QueryAllTracesW, StartTraceW,
    WNODE_FLAG_TRACED_GUID,
};
use windows::core::{GUID, PCWSTR};

/// Counters reported by ETW itself (as opposed to our own drop counters).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EtwStats {
    pub events_lost: u32,
    pub realtime_buffers_lost: u32,
    pub log_buffers_lost: u32,
    pub buffers_written: u32,
    /// Buffers the session has allocated now (between the configured minimum and maximum) and how
    /// many of them are free. The pool grows with bursts and a real-time consumer holds a copy of
    /// each delivered buffer, so this is the first suspect for memory that is not the heap.
    pub number_of_buffers: u32,
    pub free_buffers: u32,
    /// Size of one buffer in KB.
    pub buffer_size_kb: u32,
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub name: String,
    pub buffer_kb: u32,
    pub min_buffers: u32,
    pub max_buffers: u32,
    pub flush_timer_secs: u32,
    /// Providers whose events carry the call stack (`EVENT_ENABLE_PROPERTY_STACK_TRACE`).
    pub stack_providers: Vec<GUID>,
}

impl SessionConfig {
    /// Defaults from CLAUDE.md 5.1: 64 KB buffers, min = 2 x CPUs, max = 4 x min, 1 s flush.
    pub fn new(name: impl Into<String>) -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        let min_buffers = 2 * cpus;
        Self {
            name: name.into(),
            buffer_kb: 64,
            min_buffers,
            max_buffers: 4 * min_buffers,
            flush_timer_secs: 1,
            stack_providers: Vec::new(),
        }
    }
}

/// Max ids ETW accepts in one event-id filter (`MAX_EVENT_FILTER_EVENT_ID_COUNT`).
const MAX_FILTER_IDS: usize = 64;

/// `EVENT_FILTER_EVENT_ID` followed by its ids, in an 8-aligned buffer (filter-in).
pub(crate) fn build_event_id_filter(ids: &[u16]) -> Result<Vec<u64>> {
    if ids.len() > MAX_FILTER_IDS {
        return Err(Error::TooManyFilterEvents(ids.len()));
    }
    let header = std::mem::offset_of!(EVENT_FILTER_EVENT_ID, Events);
    let bytes = header + ids.len().max(1) * 2;
    let mut buf = vec![0u64; bytes.div_ceil(8)];
    // SAFETY: `buf` is zeroed, 8-aligned and `bytes` long, which covers the header and ids.
    let raw = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), bytes) };
    raw[0] = 1; // FilterIn = TRUE
    raw[2..4].copy_from_slice(&(ids.len() as u16).to_le_bytes());
    for (i, id) in ids.iter().enumerate() {
        raw[header + 2 * i..header + 2 * i + 2].copy_from_slice(&id.to_le_bytes());
    }
    Ok(buf)
}

pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Capacity, in UTF-16 units, reserved for each of the logger and log file names.
const NAME_CAP: usize = 1024;

/// `EVENT_TRACE_PROPERTIES` followed by room for the logger name, in one 8-aligned buffer.
pub(crate) struct PropertiesBuffer {
    // u64 elements give the 8-byte alignment EVENT_TRACE_PROPERTIES needs.
    buf: Vec<u64>,
    byte_len: usize,
}

impl PropertiesBuffer {
    pub(crate) fn new(name: &str, cfg: Option<&SessionConfig>) -> Self {
        let header = size_of::<EVENT_TRACE_PROPERTIES>();
        // Room for the logger name AND a log file name (each NAME_CAP wide chars). Control
        // calls on sessions that were created with a log file (e.g. a stale one made by
        // `logman create trace -ets`) need space for both, or ETW answers ERROR_MORE_DATA.
        let byte_len = header + 2 * NAME_CAP * 2;
        let mut b = Self {
            buf: vec![0u64; byte_len.div_ceil(8)],
            byte_len,
        };
        {
            let p = b.props_mut();
            p.Wnode.BufferSize = byte_len as u32;
            p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            p.Wnode.ClientContext = 1; // QPC timestamps
            p.LoggerNameOffset = header as u32;
            if cfg.is_none() {
                p.LogFileNameOffset = (header + NAME_CAP * 2) as u32;
            }
            if let Some(cfg) = cfg {
                p.BufferSize = cfg.buffer_kb;
                p.MinimumBuffers = cfg.min_buffers;
                p.MaximumBuffers = cfg.max_buffers;
                p.FlushTimer = cfg.flush_timer_secs;
                p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
            }
        }
        // Logger name lives right after the struct; the buffer is zeroed so NUL is implicit.
        let name_w: Vec<u16> = name.encode_utf16().take(NAME_CAP - 1).collect();
        let dst = &mut b.bytes_mut()[header..header + name_w.len() * 2];
        for (i, unit) in name_w.iter().enumerate() {
            dst[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        b
    }

    /// The logger name ETW wrote into the buffer (after a query call).
    fn logger_name(&mut self) -> String {
        let off = self.props_mut().LoggerNameOffset as usize;
        let bytes = self.bytes_mut();
        let units: Vec<u16> = bytes
            .get(off..)
            .unwrap_or(&[])
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|u| *u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        let len = self.byte_len;
        // SAFETY: `buf` owns at least `byte_len` initialised bytes; u64 -> u8 has no
        // alignment or validity requirements.
        unsafe { std::slice::from_raw_parts_mut(self.buf.as_mut_ptr().cast::<u8>(), len) }
    }

    fn props_mut(&mut self) -> &mut EVENT_TRACE_PROPERTIES {
        // SAFETY: the buffer is zeroed, 8-aligned and at least size_of::<EVENT_TRACE_PROPERTIES>()
        // long; an all-zero EVENT_TRACE_PROPERTIES is a valid value.
        unsafe { &mut *self.buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>() }
    }

    pub(crate) fn as_mut_ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
        self.buf.as_mut_ptr().cast()
    }

    fn stats(&mut self) -> EtwStats {
        let p = self.props_mut();
        EtwStats {
            events_lost: p.EventsLost,
            realtime_buffers_lost: p.RealTimeBuffersLost,
            log_buffers_lost: p.LogBuffersLost,
            buffers_written: p.BuffersWritten,
            number_of_buffers: p.NumberOfBuffers,
            free_buffers: p.FreeBuffers,
            buffer_size_kb: p.BufferSize,
        }
    }
}

/// Reads the ETW-side counters of a running session by name (`ControlTraceW` QUERY, no handle
/// needed). `Ok(None)` if no such session exists. Cheap enough to call once a second.
pub fn query_session_by_name(name: &str) -> Result<Option<EtwStats>> {
    let mut props = PropertiesBuffer::new(name, None);
    let wname = to_wide(name);
    // SAFETY: a zero handle selects the session by name; `wname` is NUL-terminated and
    // `props` is a correctly sized EVENT_TRACE_PROPERTIES buffer, both live for the call.
    let rc = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(wname.as_ptr()),
            props.as_mut_ptr(),
            EVENT_TRACE_CONTROL_QUERY,
        )
    };
    match check("ControlTraceW(query by name)", rc) {
        Ok(()) => Ok(Some(props.stats())),
        Err(Error::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Asks ETW to hand over the buffers it holds right now (`ControlTraceW` FLUSH, by name), instead of
/// waiting for the session's flush timer. `Ok(false)` if the session no longer exists.
pub fn flush_session_by_name(name: &str) -> Result<bool> {
    let mut props = PropertiesBuffer::new(name, None);
    let wname = to_wide(name);
    // SAFETY: as in `query_session_by_name`: a zero handle selects the session by name, `wname` is
    // NUL-terminated and `props` is a correctly sized EVENT_TRACE_PROPERTIES buffer.
    let rc = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(wname.as_ptr()),
            props.as_mut_ptr(),
            EVENT_TRACE_CONTROL_FLUSH,
        )
    };
    match check("ControlTraceW(flush by name)", rc) {
        Ok(()) => Ok(true),
        Err(Error::NotFound) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The names of every ETW session running on the machine (not only ours).
pub fn list_session_names() -> Result<Vec<String>> {
    // Windows allows 64 loggers; leave room for any growth.
    const MAX: usize = 128;
    let mut bufs: Vec<PropertiesBuffer> =
        (0..MAX).map(|_| PropertiesBuffer::new("", None)).collect();
    let mut ptrs: Vec<*mut EVENT_TRACE_PROPERTIES> =
        bufs.iter_mut().map(PropertiesBuffer::as_mut_ptr).collect();
    let mut count = 0u32;
    // SAFETY: `ptrs` holds MAX pointers to distinct, correctly sized and initialised
    // EVENT_TRACE_PROPERTIES buffers (each with its logger-name offset set) that outlive the call;
    // `count` is a valid out-pointer.
    let rc = unsafe { QueryAllTracesW(&mut ptrs, &mut count) };
    check("QueryAllTracesW", rc)?;
    Ok(bufs
        .iter_mut()
        .take(count as usize)
        .map(PropertiesBuffer::logger_name)
        .collect())
}

/// Stops a session by name. `Ok(None)` if no such session exists.
///
/// Used for stale-session cleanup and from the panic hook, where we have no handle.
pub fn stop_session_by_name(name: &str) -> Result<Option<EtwStats>> {
    let mut props = PropertiesBuffer::new(name, None);
    let wname = to_wide(name);
    // SAFETY: a zero handle selects the session by name; `wname` is NUL-terminated and
    // `props` is a correctly sized EVENT_TRACE_PROPERTIES buffer, both live for the call.
    let rc = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(wname.as_ptr()),
            props.as_mut_ptr(),
            EVENT_TRACE_CONTROL_STOP,
        )
    };
    match check("ControlTraceW(stop)", rc) {
        Ok(()) => Ok(Some(props.stats())),
        Err(Error::NotFound) => Ok(None),
        // The session was stopped; only the returned properties were truncated.
        Err(Error::Win32 { code, .. }) if code == ERROR_MORE_DATA.0 => Ok(None),
        Err(e) => Err(e),
    }
}

/// RAII owner of a running real-time ETW session.
pub struct Session {
    name: String,
    handle: CONTROLTRACE_HANDLE,
    stopped: bool,
}

impl Session {
    /// Starts the session and enables `providers`. If a stale session with the same name
    /// exists, it is stopped and the start retried once.
    pub fn start(cfg: &SessionConfig, providers: &[Provider]) -> Result<Self> {
        let wname = to_wide(&cfg.name);
        let mut handle = CONTROLTRACE_HANDLE::default();

        let start = |handle: &mut CONTROLTRACE_HANDLE| -> WIN32_ERROR {
            let mut props = PropertiesBuffer::new(&cfg.name, Some(cfg));
            // SAFETY: `handle` is a valid out-pointer, `wname` is NUL-terminated and `props`
            // is a correctly sized, initialised EVENT_TRACE_PROPERTIES buffer.
            unsafe { StartTraceW(handle, PCWSTR(wname.as_ptr()), props.as_mut_ptr()) }
        };

        let mut rc = start(&mut handle);
        if rc == ERROR_ALREADY_EXISTS {
            tracing::warn!(session = %cfg.name, "stale session found; stopping it and retrying");
            stop_session_by_name(&cfg.name)?;
            rc = start(&mut handle);
        }
        check("StartTraceW", rc)?;

        // From here on, Drop guarantees the session is stopped even if enabling fails.
        let session = Session {
            name: cfg.name.clone(),
            handle,
            stopped: false,
        };
        for p in providers {
            // The filter buffers must outlive the EnableTraceEx2 call below.
            let filter_buf = if p.event_ids.is_empty() {
                None
            } else {
                Some(build_event_id_filter(p.event_ids)?)
            };
            let mut desc = EVENT_FILTER_DESCRIPTOR::default();
            let mut params = ENABLE_TRACE_PARAMETERS {
                Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
                ..ENABLE_TRACE_PARAMETERS::default()
            };
            if cfg.stack_providers.contains(&p.guid) {
                params.EnableProperty = EVENT_ENABLE_PROPERTY_STACK_TRACE;
            }
            if let Some(buf) = &filter_buf {
                desc.Ptr = buf.as_ptr() as u64;
                desc.Size = (std::mem::offset_of!(EVENT_FILTER_EVENT_ID, Events)
                    + p.event_ids.len() * 2) as u32;
                desc.Type = EVENT_FILTER_TYPE_EVENT_ID;
                params.EnableFilterDesc = &mut desc;
                params.FilterDescCount = 1;
            }
            // SAFETY: `session.handle` is a live session handle; `p.guid`, `params`, `desc`
            // and `filter_buf` all outlive the call, and `desc` points at `filter_buf`.
            let rc = unsafe {
                EnableTraceEx2(
                    session.handle,
                    &p.guid,
                    EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                    p.level,
                    p.keywords,
                    0,
                    0,
                    Some(&params),
                )
            };
            check("EnableTraceEx2", rc)?;
            tracing::debug!(
                provider = p.name,
                keywords = format_args!("{:#x}", p.keywords),
                filtered_ids = p.event_ids.len(),
                "enabled"
            );
        }
        Ok(session)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Current ETW-side counters of the running session.
    pub fn query(&self) -> Result<EtwStats> {
        let mut props = PropertiesBuffer::new(&self.name, None);
        // SAFETY: valid handle, buffer sized for the logger name; null instance name is
        // allowed when a handle is given.
        let rc = unsafe {
            ControlTraceW(
                self.handle,
                PCWSTR::null(),
                props.as_mut_ptr(),
                EVENT_TRACE_CONTROL_QUERY,
            )
        };
        check("ControlTraceW(query)", rc)?;
        Ok(props.stats())
    }

    /// Stops the session. Idempotent; a session already stopped elsewhere (e.g. by the
    /// panic hook) yields `Ok(None)`.
    pub fn stop(&mut self) -> Result<Option<EtwStats>> {
        if self.stopped {
            return Ok(None);
        }
        self.stopped = true;
        stop_session_by_name(&self.name)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            tracing::error!(error = %e, session = %self.name, "failed to stop ETW session");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_layout_is_correct() {
        let cfg = SessionConfig::new("Spyglass-Trace");
        let mut b = PropertiesBuffer::new(&cfg.name, Some(&cfg));
        let header = size_of::<EVENT_TRACE_PROPERTIES>();
        let expected = header + 2 * NAME_CAP * 2;
        assert_eq!(b.byte_len, expected);
        let (name_off, wnode_len, mode, clock, flags) = {
            let p = b.props_mut();
            (
                p.LoggerNameOffset as usize,
                p.Wnode.BufferSize as usize,
                p.LogFileMode,
                p.Wnode.ClientContext,
                p.Wnode.Flags,
            )
        };
        assert_eq!(name_off, header);
        assert_eq!(wnode_len, expected);
        assert_eq!(mode, EVENT_TRACE_REAL_TIME_MODE);
        assert_eq!(clock, 1);
        assert_eq!(flags, WNODE_FLAG_TRACED_GUID);
        let bytes = b.bytes_mut();
        let name: Vec<u16> = bytes[header..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(String::from_utf16_lossy(&name[..14]), "Spyglass-Trace");
        assert_eq!(name[14], 0, "name must be NUL-terminated");
    }

    #[test]
    fn event_id_filter_layout() {
        let buf = build_event_id_filter(&[12, 14, 24]).unwrap();
        // SAFETY: the buffer is 8-aligned, zero-initialised and big enough for the header.
        let f = unsafe { &*buf.as_ptr().cast::<EVENT_FILTER_EVENT_ID>() };
        assert_eq!((f.FilterIn, f.Reserved, f.Count), (1, 0, 3));
        // SAFETY: the Vec<u64> owns `len * 8` initialised bytes.
        let bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), buf.len() * 8) };
        let ids: Vec<u16> = bytes[4..10]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(ids, [12, 14, 24]);
    }

    #[test]
    fn event_id_filter_rejects_more_than_64() {
        let ids: Vec<u16> = (0..65).collect();
        assert!(matches!(
            build_event_id_filter(&ids),
            Err(Error::TooManyFilterEvents(65))
        ));
        assert!(build_event_id_filter(&ids[..64]).is_ok());
    }

    #[test]
    fn buffer_is_eight_aligned() {
        let mut b = PropertiesBuffer::new("x", None);
        assert_eq!(b.as_mut_ptr() as usize % 8, 0);
    }

    #[test]
    fn default_config_follows_spec() {
        let c = SessionConfig::new("n");
        assert_eq!(c.buffer_kb, 64);
        assert_eq!(c.max_buffers, 4 * c.min_buffers);
        assert_eq!(c.flush_timer_secs, 1);
    }
}
