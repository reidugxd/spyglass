//! ETW consumer: `OpenTraceW` + `ProcessTrace` on a dedicated thread.
//!
//! A *consumer* attaches to a session by name and receives its events through a callback.
//! `ProcessTrace` blocks, so it runs on its own thread; it returns once the session stops
//! or the trace handle is closed. The callback is copy-and-count only (no allocation, no
//! locks, no panics).

use crate::error::{Error, Result};
use crate::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use crate::session::to_wide;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_CTX_CLOSE_PENDING, ERROR_SUCCESS, GetLastError};
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, EVENT_RECORD, EVENT_TRACE_LOGFILEW, OpenTraceW, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, PROCESSTRACE_HANDLE, ProcessTrace,
};
use windows::core::{GUID, PWSTR};

/// Callback panics caught by the `catch_unwind` backstop (should always be 0).
static CALLBACK_PANICS: AtomicU64 = AtomicU64::new(0);

pub fn callback_panics() -> u64 {
    CALLBACK_PANICS.load(Ordering::Relaxed)
}

/// Per-provider event counters, updated from the ETW callback thread.
#[derive(Debug, Default)]
pub struct Counters {
    process: AtomicU64,
    file: AtomicU64,
    registry: AtomicU64,
    other: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CounterSnapshot {
    pub process: u64,
    pub file: u64,
    pub registry: u64,
    pub other: u64,
}

impl CounterSnapshot {
    pub fn total(&self) -> u64 {
        self.process + self.file + self.registry + self.other
    }
}

impl Counters {
    #[inline]
    fn record(&self, provider: &GUID) {
        let slot = if *provider == KERNEL_PROCESS.guid {
            &self.process
        } else if *provider == KERNEL_FILE.guid {
            &self.file
        } else if *provider == KERNEL_REGISTRY.guid {
            &self.registry
        } else {
            &self.other
        };
        slot.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> CounterSnapshot {
        CounterSnapshot {
            process: self.process.load(Ordering::Relaxed),
            file: self.file.load(Ordering::Relaxed),
            registry: self.registry.load(Ordering::Relaxed),
            other: self.other.load(Ordering::Relaxed),
        }
    }
}

/// The ETW event callback. Must never panic across the FFI boundary: a panic escaping an
/// `extern "system"` fn aborts the process and skips every `Drop` (leaking the session).
/// The body therefore has no `unwrap`/`expect`/indexing and is wrapped in `catch_unwind`
/// as a backstop.
unsafe extern "system" fn event_record_callback(record: *mut EVENT_RECORD) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: ETW passes a valid EVENT_RECORD for the duration of the callback; a null
        // pointer is handled by `as_ref`.
        let Some(rec) = (unsafe { record.as_ref() }) else {
            return;
        };
        let ctx = rec.UserContext.cast::<Counters>().cast_const();
        // SAFETY: `UserContext` is the `Arc<Counters>` pointer we stored in
        // `EVENT_TRACE_LOGFILEW.Context`; it is only released after ProcessTrace has
        // returned and the consumer thread has been joined. Null is handled by `as_ref`.
        let Some(counters) = (unsafe { ctx.as_ref() }) else {
            return;
        };
        counters.record(&rec.EventHeader.ProviderId);
    }));
    if result.is_err() {
        CALLBACK_PANICS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Closes the trace handle at most once, whichever thread gets there first.
fn close_once(handle: PROCESSTRACE_HANDLE, closed: &AtomicBool) {
    if !closed.swap(true, Ordering::AcqRel) {
        // SAFETY: `handle` came from a successful OpenTraceW and the `closed` flag
        // guarantees this runs only once.
        let rc = unsafe { CloseTrace(handle) };
        if rc != ERROR_SUCCESS && rc != ERROR_CTX_CLOSE_PENDING {
            tracing::debug!(code = rc.0, "CloseTrace returned an error");
        }
    }
}

pub(crate) struct Consumer {
    handle: PROCESSTRACE_HANDLE,
    thread: Option<JoinHandle<()>>,
    done: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    /// `Arc::into_raw` pointer handed to ETW as the callback context; reclaimed in `shutdown`.
    ctx: Option<*const Counters>,
}

impl Consumer {
    /// Attaches to the (already started) session `logger_name` and starts the thread.
    pub(crate) fn open(logger_name: &str, counters: &Arc<Counters>) -> Result<Self> {
        let mut wname = to_wide(logger_name);
        // SAFETY: EVENT_TRACE_LOGFILEW is plain data; all-zero is a valid initial value.
        let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        logfile.LoggerName = PWSTR(wname.as_mut_ptr());
        // No RAW_TIMESTAMP flag: TimeStamp comes back as FILETIME.
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(event_record_callback);
        let ctx = Arc::into_raw(Arc::clone(counters));
        logfile.Context = ctx.cast_mut().cast::<c_void>();

        // SAFETY: `logfile` is fully initialised and `wname` stays alive across the call;
        // OpenTraceW copies what it needs.
        let handle = unsafe { OpenTraceW(&mut logfile) };
        if handle.Value == u64::MAX {
            // SAFETY: undo the into_raw above; ETW never saw a usable handle.
            drop(unsafe { Arc::from_raw(ctx) });
            // SAFETY: trivially safe FFI call reading the thread's last error.
            let code = unsafe { GetLastError() };
            return Err(Error::from_win32("OpenTraceW", code));
        }

        let done = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicBool::new(false));
        let (t_done, t_closed) = (Arc::clone(&done), Arc::clone(&closed));
        let spawned = std::thread::Builder::new()
            .name("etw-consumer".into())
            .spawn(move || {
                // SAFETY: `handle` is a valid, open trace handle used only by this call
                // and by `close_once`, which is idempotent.
                let rc = unsafe { ProcessTrace(&[handle], None, None) };
                if rc != ERROR_SUCCESS {
                    tracing::warn!(code = rc.0, "ProcessTrace returned an error");
                }
                close_once(handle, &t_closed);
                t_done.store(true, Ordering::Release);
            });
        match spawned {
            Ok(thread) => Ok(Self {
                handle,
                thread: Some(thread),
                done,
                closed,
                ctx: Some(ctx),
            }),
            Err(e) => {
                close_once(handle, &closed);
                // SAFETY: no thread was started, so nothing else can touch the context.
                drop(unsafe { Arc::from_raw(ctx) });
                Err(Error::Thread(e))
            }
        }
    }

    /// `true` once `ProcessTrace` has returned, i.e. the session was stopped (by us or by
    /// someone else) and no more events will arrive.
    pub(crate) fn is_finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// Call AFTER the session has been stopped. Waits for `ProcessTrace` to return (the
    /// thread then closes the handle), forces `CloseTrace` if it does not within `grace`,
    /// joins the thread, and finally frees the callback context.
    pub(crate) fn shutdown(&mut self, grace: Duration) {
        let deadline = Instant::now() + grace;
        while !self.done.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if !self.done.load(Ordering::Acquire) {
            tracing::warn!(
                "ProcessTrace did not return after the session stopped; closing the trace"
            );
            close_once(self.handle, &self.closed);
        }
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("consumer thread panicked");
        }
        if let Some(ctx) = self.ctx.take() {
            // SAFETY: the consumer thread has been joined, so no callback can run any more;
            // this balances the `Arc::into_raw` in `open`, once.
            drop(unsafe { Arc::from_raw(ctx) });
        }
    }
}
