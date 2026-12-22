//! The decode side: `OwnedEvent` -> TDH decode (cached) -> normalize -> filter -> sink.

use crate::attribution::{Attribution, SecondSummary};
use crate::filter::{Early, PathFilter, ProcFilter, ProcessScope};
use crate::model::{Event, Kind};
use crate::normalize::{file, network, normalize, registry};
use crate::state::file::TableSizes;
use crate::state::process::GRACE;
use crate::state::registry::KeySizes;
use crate::state::{ContainerStat, State};
use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use etw_core::queue::{EventReceiver, RecvTimeoutError};
use etw_core::record::OwnedEvent;
use etw_core::tdh::{CacheStats, Decoded, SchemaCache, decode_properties};
use etw_core::time::filetime_to_rfc3339;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

/// Arrival lag of events (decode-thread clock minus the event's own timestamp), in a few buckets.
/// Opt-in measurement for the FLUSH experiment (`Worker::enable_lag`).
#[derive(Debug, Clone, Default)]
pub struct LagHist {
    /// Upper bounds in ms: 25, 50, 100, 250, 500, 1000, 2000, more.
    pub buckets: [u64; 8],
    pub count: u64,
    pub sum_ms: f64,
    pub max_ms: f64,
}

impl LagHist {
    const BOUNDS: [f64; 7] = [25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0];

    fn add(&mut self, ms: f64) {
        let i = Self::BOUNDS.iter().position(|b| ms < *b).unwrap_or(7);
        self.buckets[i] += 1;
        self.count += 1;
        self.sum_ms += ms;
        self.max_ms = self.max_ms.max(ms);
    }

    /// Upper bound (ms) of the bucket holding the `p` quantile (0..1); `max_ms` for the last bucket.
    pub fn quantile_upper_ms(&self, p: f64) -> f64 {
        let want = (self.count as f64 * p).ceil() as u64;
        let mut seen = 0;
        for (i, n) in self.buckets.iter().enumerate() {
            seen += n;
            if seen >= want.max(1) {
                return Self::BOUNDS.get(i).copied().unwrap_or(self.max_ms);
            }
        }
        self.max_ms
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorkerStats {
    /// Arrival lag, when `Worker::enable_lag` was called.
    pub lag: LagHist,
    pub received: u64,
    /// When the first event reached the decode thread (for the startup breakdown in `--stats`).
    pub first_event_at: Option<Instant>,
    /// Largest number of events seen waiting in the queue when the decode thread took one.
    pub peak_queue: usize,
    /// Events skipped BEFORE TDH decoding because their (known) process is not selected.
    pub skipped_prefilter: u64,
    /// Close/CloseKey of unselected processes handled WITHOUT decoding (they only evict an entry).
    pub fast_closes: u64,
    /// Name-bearing events of unselected processes decoded only to feed the path tables.
    pub learned: u64,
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
    /// Every container of the state at the end of the run (length, capacity, estimated bytes).
    pub containers: Vec<ContainerStat>,
    /// The second with the most received events and its busiest processes (only when attribution
    /// was enabled with [`Worker::enable_attribution`]).
    pub busiest: Option<SecondSummary>,
    /// Heap compactions done (see [`Worker::set_heap_compaction`]) and the time they took.
    pub heap_compactions: u64,
    pub heap_compact_ns: u64,
    /// The longest single compaction: it holds the heap lock the ETW callback allocates from.
    pub heap_compact_max_ns: u64,
}

/// Compaction is skipped while more than this many bytes are queued: a backlog means the callback
/// thread is busy allocating, and compaction holds the heap lock.
const COMPACT_QUEUE_LIMIT: usize = 1024 * 1024;

/// What the periodic monitor sees once a second (see [`Worker::set_monitor`]).
pub struct Tick<'a> {
    /// Time since the worker was created.
    pub elapsed: Duration,
    pub queue_bytes: usize,
    pub queue_len: usize,
    pub queue_peak_bytes: usize,
    /// Events received / decoded by the worker so far.
    pub received: u64,
    pub decoded: u64,
    pub containers: &'a [ContainerStat],
    /// Seconds (by event timestamp) that finished since the previous tick.
    pub seconds: &'a [SecondSummary],
}

type Monitor = Box<dyn FnMut(&Tick<'_>) + Send>;

pub struct Worker {
    cfg: WorkerConfig,
    scope: ProcessScope,
    scope_updates: Option<Arc<ScopeUpdates>>,
    cache: SchemaCache,
    pub state: State,
    pub stats: WorkerStats,
    attr: Option<Attribution>,
    monitor: Option<Monitor>,
    created: Instant,
    heap_compaction: bool,
    /// State learning for unselected processes (see `Worker::learns`).
    learn_all: bool,
    measure_lag: bool,
}

pub fn provider_short_name(g: &etw_core::GUID) -> &'static str {
    if *g == KERNEL_PROCESS.guid {
        "Process"
    } else if *g == KERNEL_FILE.guid {
        "File"
    } else if *g == KERNEL_REGISTRY.guid {
        "Registry"
    } else if *g == etw_core::provider::KERNEL_NETWORK.guid {
        "Network"
    } else if *g == etw_core::provider::DNS_CLIENT.guid {
        "DNS"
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

/// A new process selection for a running worker, set from another thread and applied between two
/// events: changing what is watched needs no restart of the ETW session and loses nothing.
#[derive(Default)]
pub struct ScopeUpdates {
    dirty: AtomicBool,
    pending: Mutex<Option<(ProcFilter, bool)>>,
}

impl ScopeUpdates {
    /// Selects `filter` (and with `children`, its descendants) from the next event on.
    pub fn set(&self, filter: ProcFilter, children: bool) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((filter, children));
        self.dirty.store(true, Ordering::Release);
    }

    fn take(&self) -> Option<(ProcFilter, bool)> {
        if !self.dirty.swap(false, Ordering::Acquire) {
            return None;
        }
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Worker {
    /// Replaces the process selection now: rebuilt from the worker's own process table (kept
    /// current by the Kernel-Process events and the startup snapshot), so processes that are already
    /// running are selected at once. Files and keys a newly selected process opened BEFORE this
    /// moment were not learned (the tables learn only from selected processes) and show as
    /// unresolved, as for any process that started before the trace.
    pub fn set_scope(&mut self, filter: ProcFilter, children: bool) {
        self.cfg.filter = filter.clone();
        self.cfg.children = children;
        self.scope = ProcessScope::new(filter, children);
        self.scope.seed(&self.state.processes);
    }

    /// Lets another thread change the selection while the worker runs (see [`ScopeUpdates`]).
    pub fn set_scope_updates(&mut self, updates: Arc<ScopeUpdates>) {
        self.scope_updates = Some(updates);
    }

    /// Applies a pending selection change, if any. Cheap: one atomic load when there is none.
    pub fn apply_scope_updates(&mut self) {
        if let Some((filter, children)) = self.scope_updates.as_ref().and_then(|u| u.take()) {
            self.set_scope(filter, children);
        }
    }

    pub fn new(cfg: WorkerConfig, state: State) -> Self {
        let mut scope = ProcessScope::new(cfg.filter.clone(), cfg.children);
        scope.seed(&state.processes);
        Self {
            cfg,
            scope,
            cache: SchemaCache::new(),
            state,
            stats: WorkerStats::default(),
            attr: None,
            monitor: None,
            created: Instant::now(),
            heap_compaction: false,
            scope_updates: None,
            learn_all: false,
            measure_lag: false,
        }
    }

    /// Hands the memory a burst grew in the process heap back to the OS about once a second (see
    /// [`compact_heap`](Self::compact_heap)). Off by default; the CLI turns it on.
    pub fn set_heap_compaction(&mut self, on: bool) {
        self.heap_compaction = on;
    }

    /// `HeapCompact` on the process heap, if enabled and the queue is nearly empty. M5.1 measured the
    /// heap holding 8-11 MB committed for 0.2-1.5 MB allocated after bursts and idle, because the
    /// allocator keeps freed memory committed. Counts runs and time in the stats.
    pub fn compact_heap(&mut self, queue_bytes: usize) {
        if !self.heap_compaction || queue_bytes > COMPACT_QUEUE_LIMIT {
            return;
        }
        let started = Instant::now();
        let _ = etw_core::winutil::compact_process_heap();
        let took = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.stats.heap_compactions += 1;
        self.stats.heap_compact_ns = self.stats.heap_compact_ns.saturating_add(took);
        self.stats.heap_compact_max_ns = self.stats.heap_compact_max_ns.max(took);
    }

    /// Counts received events per second, process and provider (for the "busiest second" of
    /// `--stats`). Costs one hash update per event, so it is opt-in.
    pub fn enable_attribution(&mut self) {
        self.attr.get_or_insert_with(Attribution::default);
    }

    /// Calls `f` about once a second from the decode thread (also enables attribution).
    pub fn set_monitor(&mut self, f: impl FnMut(&Tick<'_>) + Send + 'static) {
        self.enable_attribution();
        self.monitor = Some(Box::new(f));
    }

    /// Runs the monitor, if any. `queue_*` come from the receiver, which the worker does not own.
    pub fn tick(&mut self, queue_bytes: usize, queue_len: usize, queue_peak_bytes: usize) {
        if self.monitor.is_none() {
            return;
        }
        let containers = self.state.containers();
        let seconds = self
            .attr
            .as_mut()
            .map(Attribution::take_ready)
            .unwrap_or_default();
        let tick = Tick {
            elapsed: self.created.elapsed(),
            queue_bytes,
            queue_len,
            queue_peak_bytes,
            received: self.stats.received,
            decoded: self.stats.decoded,
            containers: &containers,
            seconds: &seconds,
        };
        if let Some(m) = self.monitor.as_mut() {
            m(&tick);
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
        self.state.apply_seed(ev.timestamp());
        if self.measure_lag {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() / 100) as i64
                + 116_444_736_000_000_000;
            self.stats
                .lag
                .add(((now - ev.timestamp()) as f64 / 10_000.0).max(0.0));
        }
        if let Some(a) = &mut self.attr {
            a.record(ev, &self.state.processes);
        }
        // Process filter BEFORE any TDH work. Kernel-Process events are never skipped (they feed
        // the process table and the tracking set); a PID we cannot name is decoded.
        // An OperationEnd that completes a pending Create is kept whatever PID it carries: an
        // asynchronous completion can be logged under another process.
        let completes_pending = ev.provider() == KERNEL_FILE.guid
            && ev.id() == file::EVT_OPERATION_END
            && peek_pointer(&ev.user_data, ev.pointer_size())
                .is_some_and(|irp| self.state.files.pending.contains(irp));
        // Kernel-Network logs most events under System (4); the owner is the payload PID.
        let owner = if ev.provider() == etw_core::provider::KERNEL_NETWORK.guid {
            network::payload_pid(&ev.user_data).unwrap_or_else(|| ev.pid())
        } else {
            ev.pid()
        };
        if ev.provider() != KERNEL_PROCESS.guid
            && !completes_pending
            && self.scope.early(owner, &self.state.processes) == Early::Skip
            && !self.learns(ev)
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
        let mut normalized = normalize(ev, &decoded, &mut self.state, Instant::now());
        // The raw addresses are named at the output. A finished create already carries its opener's
        // stack; the stack of the OperationEnd that finished it is not that.
        if let Some(stack) = &ev.stack
            && !(ev.provider() == KERNEL_FILE.guid && ev.id() == file::EVT_OPERATION_END)
            && let Some(e) = normalized.as_mut()
        {
            e.detail
                .entry("stack")
                .or_insert_with(|| serde_json::json!(stack));
        }
        if ev.provider() == KERNEL_PROCESS.guid {
            self.track_process(ev, &decoded);
            self.state.modules.observe(ev, &decoded);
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

    /// "State learning": with `learn_all` on, the events that name files and keys (file Create/Open
    /// and NameCreate, registry CreateKey/OpenKey) of UNSELECTED processes are decoded too, only to
    /// feed the path tables, so a process added to the selection later already has its paths known.
    /// They are never emitted (`emit_event` still applies the selection). Everything else of an
    /// unselected process stays pre-skipped.
    fn learns(&mut self, ev: &OwnedEvent) -> bool {
        if !self.learn_all {
            return false;
        }
        let g = ev.provider();
        let yes = (g == KERNEL_FILE.guid
            && matches!(ev.id(), file::EVT_CREATE | file::EVT_NAME_CREATE))
            || (g == KERNEL_REGISTRY.guid
                && matches!(ev.id(), registry::EVT_CREATE_KEY | registry::EVT_OPEN_KEY));
        if yes {
            self.stats.learned += 1;
        }
        yes
    }

    /// Records how late events reach the decode thread (see `LagHist`).
    pub fn enable_lag(&mut self) {
        self.measure_lag = true;
    }

    /// Turns state learning for unselected processes on or off (see `learns`).
    pub fn set_learn_all(&mut self, on: bool) {
        self.learn_all = on;
    }

    /// Evicts the object named by a Kernel-File `Close` (14) or Kernel-Registry `CloseKey` (13), or
    /// the key of a Kernel-File `NameDelete` (11), without TDH decoding. Returns `false` for anything
    /// else. The pointer sits at a fixed place (checked against the manifest by a test): `FileObject`
    /// is the 2nd pointer of Close v1 and the 3rd of v0, `KeyObject` the 1st of CloseKey, `FileKey`
    /// the 1st of NameDelete.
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
        } else if ev.provider() == KERNEL_FILE.guid
            && ev.id() == file::EVT_NAME_DELETE
            && let Some(key) = peek_pointer(&ev.user_data, ptr)
        {
            // A NameDelete of an unselected process still ends the life of a key a followed process
            // may have learned; skipping it leaves the key in the map until the cap evicts it.
            self.state.files.table.name_deleted(key);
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
            let mut e = e;
            self.state.modules.name_stack(&mut e);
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
        network::flush_finished(&mut self.state, network::now_filetime());
        self.state.processes.purge(now, GRACE);
        self.scope.purge(now);
        self.state.maintain(now);
        self.drain_queue(out);
    }

    /// End of input: emit whatever is still pending and record the table sizes.
    pub fn finish(&mut self, out: &mut dyn FnMut(Output)) {
        self.state.flush_pending(Instant::now());
        for (k, b) in self.state.net.flush_all() {
            let e = network::bucket_event(&self.state, &k, &b);
            self.state.queue.push(e);
        }
        self.drain_queue(out);
        self.stats.tables = self.state.sizes();
        self.stats.keys = self.state.key_sizes();
        self.stats.containers = self.state.containers();
        if let Some(a) = &mut self.attr {
            a.finish(&self.state.processes);
            self.stats.busiest = a.best.clone();
        }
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
        worker.apply_scope_updates();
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
            worker.tick(rx.queued_bytes(), rx.len(), rx.peak_bytes());
            worker.compact_heap(rx.queued_bytes());
            last_purge = Instant::now();
        }
    }
    worker.stats.peak_queue_bytes = rx.peak_bytes();
    worker.finish(&mut |o| sink.emit(o));
    sink.idle();
}
