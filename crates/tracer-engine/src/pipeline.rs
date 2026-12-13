//! The decode side: `OwnedEvent` -> TDH decode (cached) -> normalize -> filter -> sink.

use crate::filter::{Early, PathFilter, ProcFilter, ProcessScope};
use crate::model::{Event, Kind};
use crate::normalize::{file, normalize};
use crate::state::State;
use crate::state::file::TableSizes;
use crate::state::process::GRACE;
use crate::state::registry::KeySizes;
use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use etw_core::queue::{EventReceiver, RecvTimeoutError};
use etw_core::record::OwnedEvent;
use etw_core::tdh::{CacheStats, Decoded, SchemaCache, decode_properties};
use etw_core::time::filetime_to_rfc3339;
use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

/// A decoded event as TDH sees it, for `--raw` debugging.
#[derive(Debug, Clone)]
pub struct RawRecord {
    pub ts: i64,
    pub pid: u32,
    pub tid: u32,
    pub provider: String,
    pub task: String,
    pub id: u16,
    pub version: u8,
    pub opcode: u8,
    pub decoded: Option<Decoded>,
    pub error: Option<String>,
    /// Payload bytes the schema did not account for.
    pub trailing: usize,
}

impl fmt::Display for RawRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}:{} {}/{} id={} v={} op={}",
            filetime_to_rfc3339(self.ts),
            self.pid,
            self.tid,
            self.provider,
            self.task,
            self.id,
            self.version,
            self.opcode
        )?;
        if let Some(d) = &self.decoded {
            for (k, v) in &d.props {
                write!(f, " {k}={v}")?;
            }
        }
        if self.trailing > 0 {
            write!(f, " [+{} undecoded bytes]", self.trailing)?;
        }
        if let Some(e) = &self.error {
            write!(f, " [ERROR: {e}]")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum Output {
    Event(Event),
    Raw(RawRecord),
}

pub trait Sink {
    fn emit(&mut self, out: Output);
    /// Called when the channel is idle (a good moment to flush) and once at the end.
    fn idle(&mut self);
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Emit `Output::Raw` for every received event instead of normalized events.
    pub raw: bool,
    pub filter: ProcFilter,
    /// `--children`: also select the descendants of the selected processes.
    pub children: bool,
    /// `--path`: substring the event's path must contain.
    pub path: PathFilter,
    /// Kinds that are printed. Events of other kinds are still normalized (they keep the
    /// process and file tables current) but not emitted: e.g. `-o file` needs process start
    /// events to learn process names, without printing them.
    pub kinds: Vec<Kind>,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            raw: false,
            filter: ProcFilter::default(),
            children: false,
            path: PathFilter::default(),
            kinds: vec![
                Kind::Process,
                Kind::Image,
                Kind::File,
                Kind::Registry,
                Kind::Network,
            ],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorkerStats {
    pub received: u64,
    /// When the first event reached the decode thread (for the startup breakdown in `--stats`).
    pub first_event_at: Option<Instant>,
    /// Largest number of events seen waiting in the queue when the decode thread took one.
    pub peak_queue: usize,
    /// Events skipped BEFORE TDH decoding because their (known) process is not selected.
    pub skipped_prefilter: u64,
    /// Close/CloseKey of unselected processes handled WITHOUT decoding (they only evict an entry).
    pub fast_closes: u64,
    /// Highest number of bytes of copied events in flight (the queue budget is measured in these).
    pub peak_queue_bytes: usize,
    /// Total time spent inside `Worker::handle` (TDH decode + normalize + filter), in nanoseconds.
    pub busy_ns: u64,
    pub decoded: u64,
    pub no_schema: u64,
    pub decode_errors: u64,
    /// Decoded events whose schema left payload bytes unaccounted for.
    pub trailing_bytes_events: u64,
    pub emitted: u64,
    pub filtered_out: u64,
    /// Normalized events of kinds that were not requested (state-only providers).
    pub suppressed_kind: u64,
    /// OperationEnd events dropped before decoding because no create was waiting for them.
    pub op_end_skipped: u64,
    /// Correlation table sizes at the end of the run.
    pub tables: TableSizes,
    /// Registry key table sizes at the end of the run.
    pub keys: KeySizes,
    /// `"provider id vN"` -> count, for events that failed to decode.
    pub failures_by_event: BTreeMap<String, u64>,
    pub schema_cache: CacheStats,
}

pub struct Worker {
    cfg: WorkerConfig,
    scope: ProcessScope,
    cache: SchemaCache,
    pub state: State,
    pub stats: WorkerStats,
}

pub fn provider_short_name(g: &etw_core::GUID) -> &'static str {
    if *g == KERNEL_PROCESS.guid {
        "Process"
    } else if *g == KERNEL_FILE.guid {
        "File"
    } else if *g == KERNEL_REGISTRY.guid {
        "Registry"
    } else {
        "Other"
    }
}

impl WorkerStats {
    /// Average time per handled event in microseconds (decode + normalize + filter).
    pub fn busy_us_per_event(&self) -> f64 {
        if self.received == 0 {
            0.0
        } else {
            self.busy_ns as f64 / 1000.0 / self.received as f64
        }
    }
}

impl Worker {
    pub fn new(cfg: WorkerConfig, state: State) -> Self {
        let mut scope = ProcessScope::new(cfg.filter.clone(), cfg.children);
        scope.seed(&state.processes);
        Self {
            cfg,
            scope,
            cache: SchemaCache::new(),
            state,
            stats: WorkerStats::default(),
        }
    }

    fn fail(&mut self, ev: &OwnedEvent) {
        let key = format!(
            "{} id={} v{}",
            provider_short_name(&ev.provider()),
            ev.id(),
            ev.version()
        );
        *self.stats.failures_by_event.entry(key).or_default() += 1;
    }

    pub fn handle(&mut self, ev: &OwnedEvent, out: &mut dyn FnMut(Output)) {
        let started = Instant::now();
        self.handle_inner(ev, out);
        self.stats.busy_ns += u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    }

    fn handle_inner(&mut self, ev: &OwnedEvent, out: &mut dyn FnMut(Output)) {
        self.stats.received += 1;
        // Process filter BEFORE any TDH work. Kernel-Process events are never skipped (they feed
        // the process table and the tracking set); a PID we cannot name is decoded.
        // An OperationEnd that completes a pending Create is kept whatever PID it carries: an
        // asynchronous completion can be logged under another process.
        let completes_pending = ev.provider() == KERNEL_FILE.guid
            && ev.id() == file::EVT_OPERATION_END
            && peek_pointer(&ev.user_data, ev.pointer_size())
                .is_some_and(|irp| self.state.files.pending.contains(irp));
        if ev.provider() != KERNEL_PROCESS.guid
            && !completes_pending
            && self.scope.early(ev.pid(), &self.state.processes) == Early::Skip
        {
            // A Close can be logged under another process (System, the cache manager) than the
            // one that opened the object. Skipping it would leave a followed process' entry in
            // the table forever, so closes are evicted from a raw peek at the object pointer.
            if self.fast_close(ev) {
                self.stats.fast_closes += 1;
            } else {
                self.stats.skipped_prefilter += 1;
            }
            return;
        }
        // OperationEnd is by far the most frequent file event and only matters when a Create
        // is waiting for it. `Irp` is its first property (a pointer; verified against the
        // manifest by a test), so peek at it and drop the rest before any TDH work.
        if !self.cfg.raw
            && ev.provider() == KERNEL_FILE.guid
            && ev.id() == file::EVT_OPERATION_END
            && !peek_pointer(&ev.user_data, ev.pointer_size())
                .is_some_and(|irp| self.state.files.pending.contains(irp))
        {
            self.stats.op_end_skipped += 1;
            return;
        }
        let schema = self.cache.get(ev);
        self.stats.schema_cache = self.cache.stats;
        let Some(schema) = schema else {
            self.stats.no_schema += 1;
            self.fail(ev);
            if self.cfg.raw {
                out(Output::Raw(raw_record(
                    ev,
                    "",
                    None,
                    Some("no TDH schema".into()),
                    0,
                )));
            }
            return;
        };
        let decoded = match decode_properties(&schema, &ev.user_data, ev.pointer_size()) {
            Ok(d) => d,
            Err(e) => {
                self.stats.decode_errors += 1;
                self.fail(ev);
                if self.cfg.raw {
                    out(Output::Raw(raw_record(
                        ev,
                        &schema.task_name,
                        None,
                        Some(e.to_string()),
                        0,
                    )));
                }
                return;
            }
        };
        self.stats.decoded += 1;
        let trailing = ev.user_data.len().saturating_sub(decoded.consumed);
        if trailing > 0 {
            self.stats.trailing_bytes_events += 1;
        }

        // Always run the normalizers: they keep the process table current.
        let normalized = normalize(ev, &decoded, &mut self.state, Instant::now());
        if ev.provider() == KERNEL_PROCESS.guid {
            self.track_process(ev, &decoded);
        }

        if self.cfg.raw {
            if self.raw_matches(ev, &decoded) {
                self.stats.emitted += 1;
                out(Output::Raw(raw_record(
                    ev,
                    &schema.task_name,
                    Some(decoded),
                    None,
                    trailing,
                )));
            } else {
                self.stats.filtered_out += 1;
            }
        } else {
            if let Some(e) = normalized {
                self.emit_event(e, out);
            }
            self.drain_queue(out);
        }
    }

    /// Evicts the object named by a Kernel-File `Close` (14) or Kernel-Registry `CloseKey` (13)
    /// without TDH decoding. Returns `false` for anything else. The object pointer sits at a fixed
    /// place (checked against the manifest by a test): `FileObject` is the 2nd pointer of Close v1
    /// and the 3rd of v0, `KeyObject` the 1st of CloseKey.
    fn fast_close(&mut self, ev: &OwnedEvent) -> bool {
        let ptr = ev.pointer_size();
        if ev.provider() == KERNEL_FILE.guid && ev.id() == file::EVT_CLOSE {
            let slot = match ev.version() {
                0 => 2,
                1 => 1,
                _ => return false,
            };
            if let Some(object) = peek_pointer(ev.user_data.get(slot * ptr..).unwrap_or(&[]), ptr) {
                self.state.files.table.on_close_quiet(object);
                return true;
            }
        } else if ev.provider() == KERNEL_REGISTRY.guid
            && ev.id() == 13
            && let Some(key) = peek_pointer(&ev.user_data, ptr)
        {
            self.state.registry.on_close_quiet(key);
            return true;
        }
        false
    }

    /// Keeps the tracking set current from process start/rundown/stop events.
    fn track_process(&mut self, ev: &OwnedEvent, d: &Decoded) {
        let Some(pid) = d.u64("ProcessID").and_then(|v| u32::try_from(v).ok()) else {
            return;
        };
        match ev.id() {
            1 | 15 => {
                if let Some(info) = self.state.processes.lookup(pid).cloned() {
                    self.scope.on_start(&info);
                }
            }
            2 => self.scope.on_stop(pid, Instant::now()),
            _ => {}
        }
    }

    fn emit_event(&mut self, e: Event, out: &mut dyn FnMut(Output)) {
        if !self.cfg.kinds.contains(&e.kind) {
            self.stats.suppressed_kind += 1;
        } else if self.scope.selects(e.pid, e.process.as_deref()) && self.cfg.path.matches(&e) {
            self.stats.emitted += 1;
            out(Output::Event(e));
        } else {
            self.stats.filtered_out += 1;
        }
    }

    /// Events produced as a side effect (timed-out or replaced pending creates).
    fn drain_queue(&mut self, out: &mut dyn FnMut(Output)) {
        if self.state.queue.is_empty() {
            return;
        }
        for e in std::mem::take(&mut self.state.queue) {
            if !self.cfg.raw {
                self.emit_event(e, out);
            }
        }
    }

    /// For `--raw` the header PID may be the creator and the payload PID the subject; accept either.
    fn raw_matches(&self, ev: &OwnedEvent, d: &Decoded) -> bool {
        if self.scope.selects_all() {
            return true;
        }
        let name_of = |pid: u32| self.state.processes.lookup(pid).map(|p| p.name.clone());
        let header = ev.pid();
        let payload = d.u64("ProcessID").and_then(|v| u32::try_from(v).ok());
        self.scope.selects(header, name_of(header).as_deref())
            || payload.is_some_and(|p| self.scope.selects(p, name_of(p).as_deref()))
    }

    /// Housekeeping (process grace period, tombstones, pending-create timeouts).
    pub fn purge(&mut self, now: Instant, out: &mut dyn FnMut(Output)) {
        self.state.processes.purge(now, GRACE);
        self.scope.purge(now);
        self.state.maintain(now);
        self.drain_queue(out);
    }

    /// End of input: emit whatever is still pending and record the table sizes.
    pub fn finish(&mut self, out: &mut dyn FnMut(Output)) {
        self.state.flush_pending(Instant::now());
        self.drain_queue(out);
        self.stats.tables = self.state.sizes();
        self.stats.keys = self.state.key_sizes();
    }
}

/// First `ptr_size` bytes of a payload as a little-endian integer.
fn peek_pointer(data: &[u8], ptr_size: usize) -> Option<u64> {
    let b = data.get(..ptr_size)?;
    Some(b.iter().rev().fold(0u64, |a, &x| (a << 8) | u64::from(x)))
}

fn raw_record(
    ev: &OwnedEvent,
    task: &str,
    decoded: Option<Decoded>,
    error: Option<String>,
    trailing: usize,
) -> RawRecord {
    RawRecord {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        provider: provider_short_name(&ev.provider()).to_owned(),
        task: task.to_owned(),
        id: ev.id(),
        version: ev.version(),
        opcode: ev.opcode(),
        decoded,
        error,
        trailing,
    }
}

/// Runs until the sender side of the channel is gone and the channel is drained.
pub fn run(rx: &EventReceiver, worker: &mut Worker, sink: &mut dyn Sink) {
    let mut last_purge = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                worker.stats.first_event_at.get_or_insert_with(Instant::now);
                worker.stats.peak_queue = worker.stats.peak_queue.max(rx.len() + 1);
                worker.handle(&ev, &mut |o| sink.emit(o));
            }
            Err(RecvTimeoutError::Timeout) => sink.idle(),
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if last_purge.elapsed() >= Duration::from_secs(1) {
            worker.purge(Instant::now(), &mut |o| sink.emit(o));
            last_purge = Instant::now();
        }
    }
    worker.stats.peak_queue_bytes = rx.peak_bytes();
    worker.finish(&mut |o| sink.emit(o));
    sink.idle();
}
