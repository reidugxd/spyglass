//! ETW consumer: `OpenTraceW` + `ProcessTrace` on a dedicated thread.
//!
//! A *consumer* attaches to a session by name and receives its events through a callback.
//! `ProcessTrace` blocks, so it runs on its own thread; it returns once the session stops
//! or the trace handle is closed. The callback is copy-and-count only (no allocation, no
//! locks, no panics).

use crate::error::{Error, Result};
use crate::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use crate::queue::{EventSender, SendFailure};
use crate::record::OwnedEvent;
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
    /// Events copied into the channel.
    forwarded: AtomicU64,
    /// Events discarded because the queue budget was exhausted (never blocks the callback).
    channel_drops: AtomicU64,
    /// Events dropped because they came from our own process.
    excluded_self: AtomicU64,
    /// `channel_drops` split by provider (see [`provider_index`]).
    drops: [AtomicU64; 4],
}

/// Slot of a provider in per-provider arrays: 0 Process, 1 File, 2 Registry, 3 anything else.
pub fn provider_index(provider: &GUID) -> usize {
    if *provider == KERNEL_PROCESS.guid {
        0
    } else if *provider == KERNEL_FILE.guid {
        1
    } else if *provider == KERNEL_REGISTRY.guid {
        2
    } else {
        3
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CounterSnapshot {
    pub process: u64,
    pub file: u64,
    pub registry: u64,
    pub other: u64,
    pub forwarded: u64,
    pub channel_drops: u64,
    pub excluded_self: u64,
    /// `channel_drops` per provider, indexed as [`provider_index`] (Process, File, Registry, other).
    pub drops: [u64; 4],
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
            forwarded: self.forwarded.load(Ordering::Relaxed),
            channel_drops: self.channel_drops.load(Ordering::Relaxed),
            excluded_self: self.excluded_self.load(Ordering::Relaxed),
            drops: std::array::from_fn(|i| self.drops[i].load(Ordering::Relaxed)),
        }
    }
}

/// How events are handed to the decode side.
#[derive(Debug, Clone)]
pub struct EventStream {
    /// Byte budget of the queue (sum of the copied events in flight); beyond it events are
    /// dropped and counted, never blocking the callback.
    pub budget_bytes: usize,
    /// Only events of these providers are copied into the channel (all are still counted).
    pub forward: Vec<GUID>,
    /// Events whose header PID equals this are dropped (self-exclusion); 0 disables.
    pub exclude_pid: u32,
}

pub(crate) struct Sink {
    pub(crate) tx: EventSender,
    forward: Vec<GUID>,
    exclude_pid: u32,
}

impl Sink {
    pub(crate) fn new(tx: EventSender, cfg: &EventStream) -> Self {
        Self {
            tx,
            forward: cfg.forward.clone(),
            exclude_pid: cfg.exclude_pid,
        }
    }
}

/// State shared with the ETW callback via `EVENT_RECORD.UserContext`. The `Sink` (and so the
/// channel's `Sender`) is dropped exactly when this is freed, after the consumer thread has
/// been joined; the receiving side then sees the channel disconnect and can finish.
pub(crate) struct Shared {
    pub(crate) counters: Arc<Counters>,
    pub(crate) sink: Option<Sink>,
}

impl Shared {
    /// Runs on the ETW callback thread: count, then copy-and-push. Never blocks.
    #[inline]
    fn on_event(&self, rec: &EVENT_RECORD) {
        let hdr = &rec.EventHeader;
        self.counters.record(&hdr.ProviderId);
        let Some(sink) = &self.sink else {
            return;
        };
        if sink.exclude_pid != 0 && hdr.ProcessId == sink.exclude_pid {
            self.counters.excluded_self.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if !sink.forward.contains(&hdr.ProviderId) {
            return;
        }
        // Budget first, copy second: an event that does not fit is dropped without any allocation.
        let len = usize::from(rec.UserDataLength);
        let slot = match sink.tx.try_send_with(len, || OwnedEvent::from_record(rec)) {
            Ok(()) => &self.counters.forwarded,
            Err(SendFailure::OverBudget | SendFailure::Disconnected) => {
                self.counters.drops[provider_index(&hdr.ProviderId)]
                    .fetch_add(1, Ordering::Relaxed);
                &self.counters.channel_drops
            }
        };
        slot.fetch_add(1, Ordering::Relaxed);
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
        let ctx = rec.UserContext.cast::<Shared>().cast_const();
        // SAFETY: `UserContext` is the `Arc<Shared>` pointer we stored in
        // `EVENT_TRACE_LOGFILEW.Context`; it is only released after ProcessTrace has
        // returned and the consumer thread has been joined. Null is handled by `as_ref`.
        let Some(shared) = (unsafe { ctx.as_ref() }) else {
            return;
        };
        shared.on_event(rec);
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
    ctx: Option<*const Shared>,
}

// SAFETY: the only non-`Send` field is the `Arc::into_raw` pointer `ctx`. It is never dereferenced
// through the `Consumer`: the callback thread (which gets it from ETW) reads `Shared` by shared
// reference, and `shutdown` only turns it back into the `Arc<Shared>` it came from, after that
// thread has been joined. `Shared` is `Send + Sync` (asserted below), so that last step may run on
// any thread.
unsafe impl Send for Consumer {}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Shared>();
};

impl Consumer {
    /// Attaches to the (already started) session `logger_name` and starts the thread.
    pub(crate) fn open(logger_name: &str, shared: &Arc<Shared>) -> Result<Self> {
        let mut wname = to_wide(logger_name);
        // SAFETY: EVENT_TRACE_LOGFILEW is plain data; all-zero is a valid initial value.
        let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        logfile.LoggerName = PWSTR(wname.as_mut_ptr());
        // No RAW_TIMESTAMP flag: TimeStamp comes back as FILETIME.
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(event_record_callback);
        let ctx = Arc::into_raw(Arc::clone(shared));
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
