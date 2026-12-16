//! The state a renderer reads: store + filter + the filtered index + pause/scroll + aggregates.
//!
//! The filtered view is an index kept per sealed chunk (positions of the matching events), so a
//! frame never re-filters the store. A filter edit rebuilds the index off the lock: the store seals
//! its tail, the rebuild runs over the (immutable) sealed chunks while capture goes on, and a short
//! catch-up under the lock covers what arrived meanwhile before the new index is swapped in. The old
//! index stays visible until then. Renderers call [`ViewState::snapshot`] (terminal) or
//! [`ViewState::fill_rows`] (table) at a fixed rate and use [`ViewState::generation`] to skip frames
//! when nothing changed.

use crate::aggregate::{Aggregates, RateHistory, TopEntry};
use crate::filter::{Memo, ViewFilter};
use crate::heat::{BUCKETS, Heat, LaneSpec};
use crate::packed::{Chunk, EventView, PackedRef};
use crate::store::{DEFAULT_CHUNK_EVENTS, EventStore, Rolled};
use crate::style::{Severity, failure_str, severity};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use tracer_engine::model::{Event, Kind, Op};

#[derive(Debug, Clone)]
pub struct ViewConfig {
    /// Byte budget of the event store (chunks plus interned strings).
    pub store_bytes: usize,
    /// Seconds of events/s history (sparkline width).
    pub history_secs: usize,
    /// Entries in each top list.
    pub top_n: usize,
    /// Events per store chunk (also the granularity of eviction).
    pub chunk_events: usize,
}

impl Default for ViewConfig {
    fn default() -> Self {
        ViewConfig {
            store_bytes: 32 * 1024 * 1024,
            history_secs: 120,
            top_n: 10,
            chunk_events: DEFAULT_CHUNK_EVENTS,
        }
    }
}

/// A short text kept inline (no allocation): the result column. Longer text is cut at a character
/// boundary; it is a display label, the full status stays in the event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Label {
    len: u8,
    buf: [u8; 31],
}

impl Label {
    pub fn new(s: &str) -> Self {
        let mut n = s.len().min(31);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        let mut buf = [0; 31];
        buf[..n].copy_from_slice(&s.as_bytes()[..n]);
        Label { len: n as u8, buf }
    }
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// One table row as the table reads it: plain data and shared strings, no allocation to produce.
#[derive(Debug, Clone)]
pub struct RowData {
    pub seq: u64,
    pub ts: i64,
    pub pid: u32,
    pub tid: u32,
    pub process: Option<Arc<str>>,
    pub path: Option<Arc<str>>,
    pub kind: Kind,
    pub op: Op,
    pub unresolved: bool,
    /// Failure text for the result column; empty on success.
    pub result: Label,
    pub severity: Severity,
    /// A highlight rule matches this row.
    pub highlight: bool,
}

fn row_data(r: &PackedRef<'_>, rules: &crate::rules::RuleSet) -> RowData {
    RowData {
        seq: r.seq(),
        ts: r.ts(),
        pid: r.pid(),
        tid: r.tid(),
        process: r.process_arc().cloned(),
        path: r.path_arc().cloned(),
        kind: r.kind(),
        op: r.op(),
        unresolved: r.unresolved(),
        result: failure_str(r).map(Label::new).unwrap_or_default(),
        severity: severity(r),
        highlight: rules.highlighted(r),
    }
}

/// One table row for the terminal, ready to draw (the renderer only shortens and colours it).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub seq: u64,
    pub ts: i64,
    pub pid: u32,
    pub process: String,
    pub kind: Kind,
    pub op: Op,
    pub path: String,
    pub unresolved: bool,
    /// Failure text for the result column, `None` on success.
    pub result: Option<String>,
    pub severity: Severity,
}

fn to_row(d: &RowData) -> Row {
    Row {
        seq: d.seq,
        ts: d.ts,
        pid: d.pid,
        process: d.process.as_deref().unwrap_or("?").to_owned(),
        kind: d.kind,
        op: d.op,
        path: d.path.as_deref().unwrap_or_default().to_owned(),
        unresolved: d.unresolved,
        result: (!d.result.is_empty()).then(|| d.result.as_str().to_owned()),
        severity: d.severity,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// The visible window, oldest first.
    pub rows: Vec<Row>,
    /// Events matching the filter that are in the store.
    pub matching: usize,
    /// 1-based position of the last visible row among the matching ones (0 when none).
    pub position: usize,
    pub following: bool,
    pub paused: bool,
    /// Events that arrived (matching or not) since the pause started.
    pub arrived_while_paused: u64,
    pub stored: usize,
    pub store_bytes: usize,
    pub store_budget: usize,
    pub evicted: u64,
    pub total_seen: u64,
    pub eps_now: u64,
    pub eps_peak: u64,
    pub eps_history: Vec<u64>,
    pub top_processes: Vec<TopEntry>,
    pub top_paths: Vec<TopEntry>,
    pub filter: ViewFilter,
}

/// The counters a status bar shows (cheap: no allocation, unlike a [`Snapshot`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewStats {
    pub stored: usize,
    pub evicted: u64,
    pub store_bytes: usize,
    pub store_budget: usize,
    pub total_seen: u64,
    pub eps_now: u64,
    pub paused: bool,
    pub arrived_while_paused: u64,
}

/// The matching positions of one sealed chunk.
#[derive(Clone)]
pub struct ChunkIdx {
    first_seq: u64,
    end_seq: u64,
    matches: Arc<[u32]>,
}

fn index_chunk(c: &Chunk, f: &ViewFilter, memo: &mut Memo) -> ChunkIdx {
    let matches: Vec<u32> = (0..c.len())
        .filter(|&i| f.matches_with(&c.get(i), Some(memo)))
        .map(|i| i as u32)
        .collect();
    ChunkIdx {
        first_seq: c.first_seq(),
        end_seq: c.end_seq(),
        matches: matches.into(),
    }
}

/// Rebuilds spread over at most this many threads (the rest of the machine stays for capture and UI).
const MAX_REBUILD_THREADS: usize = 8;
/// A worker needs at least this many chunks to be worth starting.
const MIN_CHUNKS_PER_THREAD: usize = 8;

/// A filter rebuild that runs without any lock (see [`ViewState::begin_filter_edit`]).
pub struct FilterJob {
    token: u64,
    cancel: Arc<AtomicU64>,
    filter: ViewFilter,
    chunks: Vec<Arc<Chunk>>,
    end_seq: u64,
}

impl FilterJob {
    /// Indexes every chunk the store had when the edit began. `None` when a newer edit (or a clear)
    /// made this one obsolete; it stops at the next chunk.
    pub fn run(&self) -> Option<Vec<ChunkIdx>> {
        self.run_with(MAX_REBUILD_THREADS)
    }

    /// [`FilterJob::run`] with an explicit thread limit (1 = on the calling thread; for measuring).
    pub fn run_with(&self, max_threads: usize) -> Option<Vec<ChunkIdx>> {
        let n = self.chunks.len();
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(max_threads)
            .min(n / MIN_CHUNKS_PER_THREAD);
        if threads <= 1 {
            let mut memo = Memo::default();
            let mut out = Vec::with_capacity(n);
            for c in &self.chunks {
                if self.cancelled() {
                    return None;
                }
                out.push(index_chunk(c, &self.filter, &mut memo));
            }
            return Some(out);
        }
        // Chunks are independent: workers claim them one by one (each with its own memo).
        let slots: Vec<OnceLock<ChunkIdx>> = (0..n).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let mut memo = Memo::default();
                    loop {
                        let i = next.fetch_add(1, Relaxed);
                        if i >= n || self.cancelled() {
                            return;
                        }
                        let _ = slots[i].set(index_chunk(&self.chunks[i], &self.filter, &mut memo));
                    }
                });
            }
        });
        slots.into_iter().map(OnceLock::into_inner).collect()
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed) != self.token
    }
}

/// The side-panel counts for the sealed chunks of a finished rebuild, computed off the lock.
pub struct AggJob {
    token: u64,
    cancel: Arc<AtomicU64>,
    parts: Vec<(Arc<Chunk>, Arc<[u32]>)>,
}

impl AggJob {
    pub fn run(&self) -> Option<Aggregates> {
        let mut agg = Aggregates::default();
        for (c, m) in &self.parts {
            if self.cancel.load(Relaxed) != self.token {
                return None;
            }
            for &i in m.iter() {
                let r = c.get(i as usize);
                agg.add(r.pid(), r.process_arc(), r.path_arc());
            }
        }
        Some(agg)
    }
}

/// A chunk and, for a filtered export, the positions in it to write (`None` = all of it).
type ExportPart = (Arc<Chunk>, Option<Arc<[u32]>>);

/// Events to write to a file (see [`ViewState::export_job`]).
pub struct ExportJob {
    parts: Vec<ExportPart>,
}

impl ExportJob {
    /// Number of events that will be written.
    pub fn len(&self) -> usize {
        self.parts
            .iter()
            .map(|(c, m)| m.as_ref().map_or(c.len(), |m| m.len()))
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Writes `header` as the first line, then one JSON line per event in the CLI's schema, in stored
    /// order (which, like the CLI's output, is not strictly ordered by `ts`). Stops early, with
    /// `Ok(written)`, when `cancel` is set.
    pub fn write_jsonl(
        &self,
        w: &mut dyn Write,
        header: &str,
        cancel: &AtomicBool,
    ) -> std::io::Result<u64> {
        writeln!(w, "{header}")?;
        let mut n = 0;
        for (chunk, matches) in &self.parts {
            if cancel.load(Relaxed) {
                break;
            }
            let mut put = |i: usize| -> std::io::Result<()> {
                serde_json::to_writer(&mut *w, &chunk.get(i).to_event())?;
                w.write_all(b"\n")?;
                n += 1;
                Ok(())
            };
            match matches {
                Some(m) => m.iter().try_for_each(|&i| put(i as usize))?,
                None => (0..chunk.len()).try_for_each(&mut put)?,
            }
        }
        w.flush()?;
        Ok(n)
    }
}

pub struct ViewState {
    cfg: ViewConfig,
    store: EventStore,
    filter: ViewFilter,
    /// One entry per sealed chunk of the store (same order), then `tail_matches` for the tail.
    index: VecDeque<ChunkIdx>,
    tail_matches: Vec<u32>,
    total_matching: usize,
    agg: Aggregates,
    heat: Heat,
    rate: RateHistory,
    top_procs: Vec<TopEntry>,
    top_paths: Vec<TopEntry>,
    /// While paused: events with `seq >= paused_at` are not shown.
    paused_at: Option<u64>,
    /// Rows between the bottom of the window and the newest visible event (0 = following).
    scroll_back: usize,
    total_seen: u64,
    /// Bumped on every change a renderer would show (lock-free to read through a handle).
    gen_counter: Arc<AtomicU64>,
    /// Newest filter edit; a rebuild whose token differs is obsolete.
    edit_token: Arc<AtomicU64>,
    agg_token: Arc<AtomicU64>,
    /// Remote hosts per program, bytes written, alerts (M8).
    pub insights: crate::insights::Insights,
    index_pending: bool,
    /// The filter of the newest edit while its rebuild is still running (`None` otherwise).
    requested: Option<ViewFilter>,
}

impl ViewState {
    pub fn new(cfg: ViewConfig) -> Self {
        ViewState {
            store: EventStore::with_chunk_events(cfg.store_bytes, cfg.chunk_events),
            rate: RateHistory::new(cfg.history_secs),
            cfg,
            filter: ViewFilter::default(),
            index: VecDeque::new(),
            tail_matches: Vec::new(),
            total_matching: 0,
            agg: Aggregates::default(),
            heat: Heat::new(vec![LaneSpec::all("All processes")]),
            insights: Default::default(),
            top_procs: Vec::new(),
            top_paths: Vec::new(),
            paused_at: None,
            scroll_back: 0,
            total_seen: 0,
            gen_counter: Arc::new(AtomicU64::new(0)),
            edit_token: Arc::new(AtomicU64::new(0)),
            agg_token: Arc::new(AtomicU64::new(0)),
            index_pending: false,
            requested: None,
        }
    }

    /// Changes whenever something a renderer shows changed; compare with the last value drawn.
    pub fn generation(&self) -> u64 {
        self.gen_counter.load(Relaxed)
    }

    /// The same counter without taking the lock (for a renderer deciding whether to repaint).
    pub fn generation_handle(&self) -> Arc<AtomicU64> {
        self.gen_counter.clone()
    }

    fn bump(&self) {
        self.gen_counter.fetch_add(1, Relaxed);
    }

    pub fn push(&mut self, ev: Event) {
        self.push_inner(ev);
        self.bump();
    }

    fn push_inner(&mut self, ev: Event) {
        self.total_seen += 1;
        self.insights.observe(&ev);
        self.rate.count();
        let tail_first = self.store.tail().first_seq();
        let r = self.store.append(ev);
        self.heat.record(r.ts(), r.process(), r.pid());
        let matched = self.filter.matches_with(&r, None);
        if matched {
            self.agg.add(r.pid(), r.process_arc(), r.path_arc());
            self.tail_matches.push((r.seq() - tail_first) as u32);
            self.total_matching += 1;
            // Keep the viewport still while the user reads older rows.
            if self.scroll_back > 0 && self.paused_at.is_none() {
                self.scroll_back += 1;
            }
        }
        let rolled = self.store.roll();
        self.sync_roll(rolled);
    }

    /// Keeps the per-chunk index aligned with the store's chunk list.
    fn sync_roll(&mut self, rolled: Rolled) {
        if let Some((first_seq, end_seq)) = rolled.sealed {
            self.index.push_back(ChunkIdx {
                first_seq,
                end_seq,
                matches: std::mem::take(&mut self.tail_matches).into(),
            });
        }
        for _ in 0..rolled.evicted_chunks {
            if let Some(c) = self.index.pop_front() {
                self.total_matching -= c.matches.len();
            }
        }
        debug_assert_eq!(self.index.len(), self.store.sealed().len());
    }

    pub fn push_batch(&mut self, evs: impl IntoIterator<Item = Event>) {
        for e in evs {
            self.push_inner(e);
        }
        self.bump();
    }

    /// Once a second: closes the events/s sample and refreshes the top lists.
    pub fn tick(&mut self) {
        let before = self.rate.last();
        self.rate.tick();
        self.tick_lists();
        // An idle second (0 events/s again) changes nothing a renderer shows: no repaint needed.
        if self.rate.last() != before {
            self.bump();
        }
    }

    pub fn filter(&self) -> &ViewFilter {
        &self.filter
    }

    /// Applies `f` to a copy of the filter and, if it changed, rebuilds the index and the
    /// aggregates right here (the caller holds the lock for the whole rebuild; terminal use and
    /// tests). Interactive front ends use [`ViewState::begin_filter_edit`] instead.
    pub fn edit_filter(&mut self, f: impl FnOnce(&mut ViewFilter)) {
        if let Some(job) = self.begin_filter_edit(f)
            && let Some(built) = job.run()
            && let Some(agg_job) = self.finish_filter_edit(&job, built)
            && let Some(agg) = agg_job.run()
        {
            self.finish_agg(&agg_job, agg);
        }
    }

    /// Starts a filter edit: seals the tail (so every stored event sits in an immutable chunk) and
    /// returns the work to run off the lock with [`FilterJob::run`]. `None` when nothing changes.
    /// Capture goes on meanwhile and the old filter stays in force until
    /// [`ViewState::finish_filter_edit`].
    pub fn begin_filter_edit(&mut self, f: impl FnOnce(&mut ViewFilter)) -> Option<FilterJob> {
        // Build on the latest REQUEST (a rebuild may still be running for it), not on what is applied
        // yet: otherwise a second quick edit would silently drop the first.
        let base = self.requested.as_ref().unwrap_or(&self.filter);
        let mut next = base.clone();
        f(&mut next);
        if next == *base {
            return None;
        }
        if next == self.filter {
            // Edited back to what is applied: whatever is pending is obsolete.
            self.edit_token.fetch_add(1, Relaxed);
            self.index_pending = false;
            self.requested = None;
            return None;
        }
        if let Some(range) = self.store.seal_now() {
            self.sync_roll(Rolled {
                sealed: Some(range),
                evicted_chunks: 0,
            });
        }
        let token = self.edit_token.fetch_add(1, Relaxed) + 1;
        self.index_pending = true;
        self.requested = Some(next.clone());
        Some(FilterJob {
            token,
            cancel: self.edit_token.clone(),
            filter: next,
            chunks: self.store.sealed().iter().cloned().collect(),
            end_seq: self.store.next_seq(),
        })
    }

    /// Swaps in the rebuilt index after a short catch-up (chunks sealed since the edit began, the
    /// tail). `None` when the edit was superseded. On success returns the aggregate work, to run off
    /// the lock and hand to [`ViewState::finish_agg`].
    pub fn finish_filter_edit(&mut self, job: &FilterJob, built: Vec<ChunkIdx>) -> Option<AggJob> {
        if self.edit_token.load(Relaxed) != job.token {
            return None;
        }
        self.index_pending = false;
        self.requested = None;
        let first = self.store.first_seq();
        let mut idx: VecDeque<ChunkIdx> = built.into();
        while idx.front().is_some_and(|c| c.first_seq < first) {
            idx.pop_front();
        }
        let mut memo = Memo::default();
        for c in self.store.sealed() {
            if c.first_seq() >= job.end_seq {
                idx.push_back(index_chunk(c, &job.filter, &mut memo));
            }
        }
        debug_assert_eq!(idx.len(), self.store.sealed().len());
        self.filter = job.filter.clone();
        self.index = idx;
        let tail = self.store.tail();
        self.tail_matches = (0..tail.len())
            .filter(|&i| self.filter.matches_with(&tail.get(i), Some(&mut memo)))
            .map(|i| i as u32)
            .collect();
        self.total_matching =
            self.index.iter().map(|c| c.matches.len()).sum::<usize>() + self.tail_matches.len();
        // The tail's counts are cheap; the sealed chunks' are computed off the lock.
        self.agg.clear();
        for &i in &self.tail_matches {
            let r = tail.get(i as usize);
            self.agg.add(r.pid(), r.process_arc(), r.path_arc());
        }
        self.scroll_back = 0;
        self.tick_lists();
        self.bump();
        let token = self.agg_token.fetch_add(1, Relaxed) + 1;
        Some(AggJob {
            token,
            cancel: self.agg_token.clone(),
            parts: self
                .index
                .iter()
                .zip(self.store.sealed())
                .map(|(i, c)| (c.clone(), i.matches.clone()))
                .collect(),
        })
    }

    /// Adds the counts of the sealed chunks to what live events counted meanwhile.
    pub fn finish_agg(&mut self, job: &AggJob, agg: Aggregates) {
        if self.agg_token.load(Relaxed) == job.token {
            self.agg.merge(agg);
            self.tick_lists();
            self.bump();
        }
    }

    fn tick_lists(&mut self) {
        self.top_procs = self.agg.top_processes(self.cfg.top_n);
        self.top_paths = self.agg.top_paths(self.cfg.top_n);
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }
    pub fn pause(&mut self) {
        if self.paused_at.is_none() {
            self.paused_at = Some(self.store.next_seq());
            self.bump();
        }
    }
    pub fn resume(&mut self) {
        // A scrolled-back viewport must not jump by what arrived during the pause.
        if let Some(limit) = self.paused_at.take() {
            if self.scroll_back > 0 {
                let before = self.rank_before(limit);
                self.scroll_back += self.total_matching - before;
            }
            self.bump();
        }
    }
    pub fn toggle_pause(&mut self) {
        if self.is_paused() {
            self.resume();
        } else {
            self.pause();
        }
    }

    /// Empties the store and the aggregates (capture goes on).
    pub fn clear(&mut self) {
        self.store.clear();
        self.index.clear();
        self.tail_matches.clear();
        self.total_matching = 0;
        self.agg.clear();
        self.insights.clear();
        self.top_procs.clear();
        self.top_paths.clear();
        if self.paused_at.is_some() {
            self.paused_at = Some(self.store.next_seq());
        }
        self.scroll_back = 0;
        // Cancel rebuilds that were working on the chunks just dropped.
        self.edit_token.fetch_add(1, Relaxed);
        self.agg_token.fetch_add(1, Relaxed);
        self.index_pending = false;
        self.requested = None;
        self.bump();
    }

    pub fn scroll_up(&mut self, rows: usize) {
        self.scroll_back = self.scroll_back.saturating_add(rows);
    }
    pub fn scroll_down(&mut self, rows: usize) {
        self.scroll_back = self.scroll_back.saturating_sub(rows);
    }
    /// Jumps to the oldest stored row.
    pub fn scroll_to_start(&mut self) {
        self.scroll_back = usize::MAX / 2;
    }
    /// Follows the newest row again.
    pub fn follow(&mut self) {
        self.scroll_back = 0;
    }

    /// Matching events with a sequence number below `seq`.
    fn rank_before(&self, seq: u64) -> usize {
        let mut n = 0;
        for c in &self.index {
            if c.end_seq <= seq {
                n += c.matches.len();
            } else {
                return n + c
                    .matches
                    .partition_point(|p| c.first_seq + u64::from(*p) < seq);
            }
        }
        let tail_first = self.store.tail().first_seq();
        n + self
            .tail_matches
            .partition_point(|p| tail_first + u64::from(*p) < seq)
    }

    /// Rows a renderer may show: all matching events, or those before the pause point.
    pub fn visible_len(&self) -> usize {
        match self.paused_at {
            Some(limit) => self.rank_before(limit),
            None => self.total_matching,
        }
    }

    /// Fills `out` (cleared first, capacity kept) with up to `count` rows starting at row `first`
    /// of the filtered view, oldest first. Allocation-free once `out` has grown to its size.
    pub fn fill_rows(&self, first: usize, count: usize, out: &mut Vec<RowData>) {
        out.clear();
        let count = count.min(self.visible_len().saturating_sub(first));
        if count == 0 {
            return;
        }
        let mut skip = first;
        for (c, chunk) in self.index.iter().zip(self.store.sealed()) {
            if skip >= c.matches.len() {
                skip -= c.matches.len();
                continue;
            }
            for &p in &c.matches[skip..] {
                out.push(row_data(&chunk.get(p as usize), &self.filter.rules));
                if out.len() == count {
                    return;
                }
            }
            skip = 0;
        }
        let tail = self.store.tail();
        for &p in &self.tail_matches[skip.min(self.tail_matches.len())..] {
            out.push(row_data(&tail.get(p as usize), &self.filter.rules));
            if out.len() == count {
                return;
            }
        }
    }

    /// Replaces the lanes of the thermal strip and refills them from the stored events of the last
    /// minute (so a lane added later still shows its recent past).
    pub fn set_lanes(&mut self, lanes: Vec<LaneSpec>, now_filetime: i64) {
        // Bound the work done under the lock: at most this many of the newest chunks.
        const MAX_SCAN_CHUNKS: usize = 600;
        let mut heat = Heat::new(lanes);
        heat.set_spans(self.heat.spans().to_vec());
        let horizon = now_filetime - BUCKETS as i64 * 2_500_000;
        for r in self.store.tail().iter() {
            if r.ts() >= horizon {
                heat.record(r.ts(), r.process(), r.pid());
            }
        }
        for c in self.store.sealed().iter().rev().take(MAX_SCAN_CHUNKS) {
            if c.iter().map(|r| r.ts()).max().is_none_or(|t| t < horizon) {
                break;
            }
            for r in c.iter().filter(|r| r.ts() >= horizon) {
                heat.record(r.ts(), r.process(), r.pid());
            }
        }
        self.heat = heat;
        self.bump();
    }

    pub fn lanes(&self) -> &[LaneSpec] {
        self.heat.lanes()
    }

    /// Recording began at `filetime` (a capture started, a feed began): the thermal strip shows
    /// "recording" from then on and "not recording" before.
    pub fn mark_recording(&mut self, filetime: i64) {
        self.heat.start_recording(filetime);
        self.bump();
    }

    /// Recording ended at `filetime`.
    pub fn mark_stopped(&mut self, filetime: i64) {
        self.heat.stop_recording(filetime);
        self.bump();
    }

    /// The recording spans, for drawing (cleared and refilled: no allocation once warm).
    pub fn heat_spans(&self, out: &mut Vec<crate::heat::Span>) {
        out.clear();
        out.extend_from_slice(self.heat.spans());
    }

    /// The last minute of every lane (see [`Heat::fill`]); returns the lane count.
    pub fn heat_fill(&self, now_filetime: i64, out: &mut Vec<u32>) -> usize {
        self.heat.fill(now_filetime, out)
    }

    /// Row (among the visible, matching ones) of the first event at or after `filetime`: where a
    /// click on the thermal strip lands. Stored order follows event time closely but not exactly
    /// (file creates are emitted late), so this is the nearest row, not an exact one.
    pub fn rank_for_ts(&self, filetime: i64) -> usize {
        let mut rank = 0usize;
        for (c, chunk) in self.index.iter().zip(self.store.sealed()) {
            let Some(&last) = c.matches.last() else {
                continue;
            };
            if chunk.get(last as usize).ts() < filetime {
                rank += c.matches.len();
                continue;
            }
            let k = c
                .matches
                .partition_point(|p| chunk.get(*p as usize).ts() < filetime);
            return (rank + k).min(self.visible_len().saturating_sub(1));
        }
        let tail = self.store.tail();
        let k = self
            .tail_matches
            .partition_point(|p| tail.get(*p as usize).ts() < filetime);
        (rank + k).min(self.visible_len().saturating_sub(1))
    }

    /// Row (among the visible, matching ones) of the event with sequence number `seq`; `None` when
    /// the filter hides it or it has been evicted. Bookmarks use it to jump.
    pub fn rank_for_seq(&self, seq: u64) -> Option<usize> {
        let mut rank = 0usize;
        for (c, chunk) in self.index.iter().zip(self.store.sealed()) {
            if seq >= chunk.end_seq() {
                rank += c.matches.len();
                continue;
            }
            if seq < chunk.first_seq() {
                return None;
            }
            let local = (seq - chunk.first_seq()) as u32;
            return c.matches.binary_search(&local).ok().map(|k| rank + k);
        }
        let tail = self.store.tail();
        if seq < tail.first_seq() {
            return None;
        }
        let local = (seq - tail.first_seq()) as u32;
        self.tail_matches
            .binary_search(&local)
            .ok()
            .map(|k| rank + k)
    }

    /// The busiest programs among ALL stored events (no filter) with `from <= ts <= to`: the answer to
    /// "what was going on at this moment". One pass over the store, about 1 ms per 100k events.
    pub fn top_processes_between(&self, from: i64, to: i64, limit: usize) -> Vec<(String, u64)> {
        let mut counts: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        let mut visit = |chunk: &crate::packed::Chunk| {
            for i in 0..chunk.len() {
                let e = chunk.get(i);
                if (from..=to).contains(&e.ts()) {
                    *counts
                        .entry(e.process().unwrap_or("?").to_owned())
                        .or_insert(0) += 1;
                }
            }
        };
        for chunk in self.store.sealed() {
            visit(chunk);
        }
        visit(self.store.tail());
        let mut v: Vec<(String, u64)> = counts.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(limit);
        v
    }

    /// Changes the event store budget (a user setting); the oldest chunks go at once if needed.
    pub fn set_store_budget(&mut self, bytes: usize) {
        let evicted_chunks = self.store.set_budget(bytes);
        self.sync_roll(Rolled {
            sealed: None,
            evicted_chunks,
        });
        self.bump();
    }

    /// Everything needed to write the filtered view (`filtered`) or every stored event to a file,
    /// off the lock. Seals the tail so all events sit in immutable chunks.
    pub fn export_job(&mut self, filtered: bool) -> ExportJob {
        if let Some(range) = self.store.seal_now() {
            self.sync_roll(Rolled {
                sealed: Some(range),
                evicted_chunks: 0,
            });
        }
        let parts = self
            .index
            .iter()
            .zip(self.store.sealed())
            .map(|(i, c)| (Arc::clone(c), filtered.then(|| Arc::clone(&i.matches))))
            .collect();
        ExportJob { parts }
    }

    pub fn stats(&self) -> ViewStats {
        ViewStats {
            stored: self.store.len(),
            evicted: self.store.evicted(),
            store_bytes: self.store.bytes(),
            store_budget: self.store.budget(),
            total_seen: self.total_seen,
            eps_now: self.rate.last(),
            paused: self.is_paused(),
            arrived_while_paused: self
                .paused_at
                .map_or(0, |p| self.store.next_seq().saturating_sub(p)),
        }
    }

    pub fn snapshot(&mut self, height: usize) -> Snapshot {
        let visible = self.visible_len();
        // Clamp the scroll offset to what exists (events may have been evicted or filtered away).
        self.scroll_back = self.scroll_back.min(visible.saturating_sub(height));
        let end = visible - self.scroll_back.min(visible);
        let start = end.saturating_sub(height);
        let mut data = Vec::with_capacity(end - start);
        self.fill_rows(start, end - start, &mut data);
        Snapshot {
            matching: visible,
            position: end,
            following: self.scroll_back == 0,
            paused: self.is_paused(),
            arrived_while_paused: self
                .paused_at
                .map_or(0, |p| self.store.next_seq().saturating_sub(p)),
            rows: data.iter().map(to_row).collect(),
            stored: self.store.len(),
            store_bytes: self.store.bytes(),
            store_budget: self.store.budget(),
            evicted: self.store.evicted(),
            total_seen: self.total_seen,
            eps_now: self.rate.last(),
            eps_peak: self.rate.peak(),
            eps_history: self.rate.samples(),
            top_processes: self.top_procs.clone(),
            top_paths: self.top_paths.clone(),
            filter: self.filter.clone(),
        }
    }

    /// The event behind a sequence number (for a details view or an export), if it is still stored.
    pub fn event(&self, seq: u64) -> Option<Event> {
        self.store.get(seq).map(|r| r.to_event())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tests::ev;

    fn state() -> ViewState {
        ViewState::new(ViewConfig::default())
    }

    fn fill(s: &mut ViewState, n: usize) {
        for i in 0..n {
            s.push(ev(Kind::File, Op::Read, &format!("C:\\f{i}"), None));
        }
    }

    #[test]
    fn following_shows_the_newest_rows() {
        let mut s = state();
        fill(&mut s, 10);
        let snap = s.snapshot(3);
        let paths: Vec<_> = snap.rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["C:\\f7", "C:\\f8", "C:\\f9"]);
        assert!(snap.following && snap.position == 10 && snap.matching == 10);
    }

    #[test]
    fn pause_freezes_the_view_but_not_the_capture() {
        let mut s = state();
        fill(&mut s, 5);
        s.pause();
        fill(&mut s, 5);
        let snap = s.snapshot(100);
        assert_eq!(snap.rows.len(), 5, "only what arrived before the pause");
        assert_eq!(snap.arrived_while_paused, 5);
        assert_eq!(snap.total_seen, 10);
        s.resume();
        assert_eq!(s.snapshot(100).rows.len(), 10);
    }

    #[test]
    fn scrolling_back_keeps_the_viewport_still_as_events_arrive() {
        let mut s = state();
        fill(&mut s, 20);
        s.scroll_up(5);
        let before: Vec<_> = s.snapshot(3).rows.iter().map(|r| r.seq).collect();
        fill(&mut s, 7);
        let after: Vec<_> = s.snapshot(3).rows.iter().map(|r| r.seq).collect();
        assert_eq!(before, after);
        s.follow();
        assert!(s.snapshot(3).following);
    }

    #[test]
    fn resuming_while_scrolled_back_keeps_the_viewport_still() {
        let mut s = state();
        fill(&mut s, 20);
        s.scroll_up(5);
        s.pause();
        let before: Vec<_> = s.snapshot(3).rows.iter().map(|r| r.seq).collect();
        fill(&mut s, 40);
        s.resume();
        let after: Vec<_> = s.snapshot(3).rows.iter().map(|r| r.seq).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn scroll_is_clamped_to_the_oldest_row() {
        let mut s = state();
        fill(&mut s, 4);
        s.scroll_to_start();
        let snap = s.snapshot(10);
        assert_eq!(snap.rows.first().map(|r| r.seq), Some(0));
        s.scroll_down(1);
        assert!(s.snapshot(10).rows.len() >= 3);
    }

    #[test]
    fn a_filter_change_rebuilds_the_index_and_the_top_lists() {
        let mut s = state();
        s.push(ev(Kind::File, Op::Read, "C:\\keep", None));
        s.push(ev(Kind::Registry, Op::SetValue, "HKCU\\x", None));
        s.edit_filter(|f| f.set_query("k:reg"));
        let snap = s.snapshot(10);
        assert_eq!(snap.rows.len(), 1);
        assert_eq!(snap.rows[0].kind, Kind::Registry);
        assert_eq!(snap.top_paths[0].label, "HKCU\\x");
        s.edit_filter(|f| f.set_query(""));
        assert_eq!(s.snapshot(10).rows.len(), 2);
    }

    #[test]
    fn eviction_trims_the_filtered_index() {
        let mut s = ViewState::new(ViewConfig {
            store_bytes: 64 * 1024,
            chunk_events: 64,
            ..ViewConfig::default()
        });
        fill(&mut s, 2_000);
        let snap = s.snapshot(5);
        assert!(snap.evicted > 0);
        assert_eq!(snap.matching, snap.stored);
        assert_eq!(snap.rows.len(), 5);
    }

    #[test]
    fn clear_empties_the_view_and_keeps_counting() {
        let mut s = state();
        fill(&mut s, 3);
        s.clear();
        assert!(s.snapshot(5).rows.is_empty());
        fill(&mut s, 1);
        let snap = s.snapshot(5);
        assert_eq!(snap.rows.len(), 1);
        assert_eq!(snap.total_seen, 4);
    }

    #[test]
    fn a_failure_row_carries_its_label_and_severity() {
        let mut s = state();
        s.push(ev(Kind::File, Op::Open, "C:\\x", Some("0xc0000034")));
        let r = &s.snapshot(5).rows[0];
        assert_eq!(r.severity, Severity::Failure);
        assert_eq!(r.result.as_deref(), Some("0xc0000034"));
    }

    fn small() -> ViewState {
        ViewState::new(ViewConfig {
            chunk_events: 64,
            store_bytes: 64 << 20,
            ..ViewConfig::default()
        })
    }

    fn mixed(s: &mut ViewState, from: usize, to: usize) {
        for i in from..to {
            let (k, o, p) = if i % 3 == 0 {
                (Kind::Registry, Op::SetValue, format!("HKCU\\k{}", i % 17))
            } else {
                (
                    Kind::File,
                    Op::Read,
                    format!("C:\\dir{}\\f{}", i % 5, i % 101),
                )
            };
            s.push(ev(k, o, &p, (i % 7 == 0).then_some("0xc0000034")));
        }
    }

    fn rows_of(s: &mut ViewState) -> Vec<u64> {
        let n = s.visible_len();
        let mut v = Vec::new();
        s.fill_rows(0, n, &mut v);
        v.iter().map(|r| r.seq).collect()
    }

    /// Ground truth: every stored event run through the filter one by one.
    fn expected(s: &ViewState) -> Vec<u64> {
        (s.store.first_seq()..s.store.next_seq())
            .filter(|q| s.filter.matches(&s.event(*q).unwrap()))
            .collect()
    }

    #[test]
    fn an_async_rebuild_with_pushes_in_between_equals_a_synchronous_one() {
        for query in ["k:reg", "dir3", "!fail", "p:a.exe path:f1", "zzz"] {
            let mut live = small();
            mixed(&mut live, 0, 5_000);
            let job = live.begin_filter_edit(|f| f.set_query(query)).unwrap();
            // Capture goes on while the rebuild runs (some of it seals chunks).
            mixed(&mut live, 5_000, 8_000);
            let built = job.run().unwrap();
            mixed(&mut live, 8_000, 8_100);
            let agg = live.finish_filter_edit(&job, built).unwrap();
            mixed(&mut live, 8_100, 8_200);
            let counted = agg.run().unwrap();
            live.finish_agg(&agg, counted);

            let mut reference = small();
            mixed(&mut reference, 0, 8_200);
            reference.edit_filter(|f| f.set_query(query));

            assert_eq!(rows_of(&mut live), expected(&live), "{query}");
            assert_eq!(rows_of(&mut live), rows_of(&mut reference), "{query}");
            let (a, b) = (live.snapshot(5), reference.snapshot(5));
            assert_eq!(a.matching, b.matching, "{query}");
            assert_eq!(a.top_paths, b.top_paths, "{query}");
            assert_eq!(a.top_processes, b.top_processes, "{query}");
        }
    }

    #[test]
    fn edits_made_while_a_rebuild_is_pending_build_on_each_other() {
        // A query is requested, and before its rebuild finishes a toggle is requested: the result
        // must have both (the second edit starts from the latest REQUEST, not the applied filter).
        let mut s = small();
        mixed(&mut s, 0, 2_000);
        let first = s.begin_filter_edit(|f| f.set_query("dir1")).unwrap();
        let second = s.begin_filter_edit(|f| f.failures_only = true).unwrap();
        assert!(first.run().is_none(), "the older job is superseded");
        let built = second.run().unwrap();
        s.finish_filter_edit(&second, built).unwrap();
        assert_eq!(s.filter().text, "dir1", "the earlier edit was not lost");
        assert!(s.filter().failures_only);
        assert_eq!(rows_of(&mut s), expected(&s));
        assert!(!rows_of(&mut s).is_empty());
    }

    #[test]
    fn editing_back_to_the_applied_filter_still_cancels_after_chained_edits() {
        let mut s = small();
        mixed(&mut s, 0, 500);
        let a = s.begin_filter_edit(|f| f.set_query("dir1")).unwrap();
        let b = s.begin_filter_edit(|f| f.failures_only = true).unwrap();
        // Undo both: the requested filter equals the applied one again.
        assert!(
            s.begin_filter_edit(|f| f.failures_only = false).is_some(),
            "still differs: the query"
        );
        assert!(
            s.begin_filter_edit(|f| f.set_query("")).is_none(),
            "equal to the applied filter: nothing to do"
        );
        assert!(
            a.run().is_none() && b.run().is_none(),
            "everything pending was cancelled"
        );
        assert!(s.filter().text.is_empty() && !s.filter().failures_only);
    }

    #[test]
    fn the_old_filter_stays_in_force_until_the_rebuild_is_swapped_in() {
        let mut s = small();
        mixed(&mut s, 0, 1_000);
        let before = rows_of(&mut s);
        let job = s.begin_filter_edit(|f| f.set_query("k:reg")).unwrap();
        mixed(&mut s, 1_000, 1_100);
        assert!(s.filter().text.is_empty());
        assert!(
            rows_of(&mut s).starts_with(&before),
            "still the unfiltered view, growing"
        );
        let built = job.run().unwrap();
        s.finish_filter_edit(&job, built).unwrap();
        assert_eq!(s.filter().text, "k:reg");
    }

    #[test]
    fn a_newer_edit_cancels_the_older_one() {
        let mut s = small();
        mixed(&mut s, 0, 2_000);
        let a = s.begin_filter_edit(|f| f.set_query("dir1")).unwrap();
        let b = s.begin_filter_edit(|f| f.set_query("dir2")).unwrap();
        assert!(a.run().is_none(), "the older job stops");
        let built = b.run().unwrap();
        assert!(s.finish_filter_edit(&b, built).is_some());
        assert_eq!(s.filter().text, "dir2");
        assert_eq!(rows_of(&mut s), expected(&s));
    }

    #[test]
    fn editing_back_to_the_applied_filter_cancels_the_pending_one() {
        let mut s = small();
        mixed(&mut s, 0, 500);
        let a = s.begin_filter_edit(|f| f.set_query("dir1")).unwrap();
        assert!(
            s.begin_filter_edit(|f| f.set_query("")).is_none(),
            "nothing to do"
        );
        assert!(a.run().is_none());
        assert!(s.filter().text.is_empty());
    }

    #[test]
    fn clear_during_a_rebuild_drops_its_result() {
        let mut s = small();
        mixed(&mut s, 0, 500);
        let job = s.begin_filter_edit(|f| f.set_query("dir1")).unwrap();
        s.clear();
        assert!(job.run().is_none());
        assert_eq!(s.visible_len(), 0);
    }

    #[test]
    fn eviction_during_a_rebuild_leaves_a_consistent_index() {
        let mut s = ViewState::new(ViewConfig {
            chunk_events: 64,
            store_bytes: 96 * 1024,
            ..ViewConfig::default()
        });
        mixed(&mut s, 0, 3_000);
        let job = s.begin_filter_edit(|f| f.set_query("dir2")).unwrap();
        let built = job.run().unwrap();
        mixed(&mut s, 3_000, 9_000); // evicts what the rebuild indexed
        s.finish_filter_edit(&job, built).unwrap();
        assert!(s.snapshot(5).evicted > 0);
        assert_eq!(rows_of(&mut s), expected(&s));
        mixed(&mut s, 9_000, 9_500);
        assert_eq!(rows_of(&mut s), expected(&s));
    }

    #[test]
    fn filtering_keeps_the_index_aligned_with_eviction_when_live() {
        let mut s = ViewState::new(ViewConfig {
            chunk_events: 64,
            store_bytes: 96 * 1024,
            ..ViewConfig::default()
        });
        s.edit_filter(|f| f.set_query("f1"));
        mixed(&mut s, 0, 20_000);
        assert_eq!(rows_of(&mut s), expected(&s));
    }

    #[test]
    fn fill_rows_serves_any_window_and_respects_the_pause_point() {
        let mut s = small();
        mixed(&mut s, 0, 300);
        let all = rows_of(&mut s);
        let mut v = Vec::new();
        s.fill_rows(100, 7, &mut v);
        assert_eq!(v.iter().map(|r| r.seq).collect::<Vec<_>>(), all[100..107]);
        s.pause();
        mixed(&mut s, 300, 400);
        assert_eq!(s.visible_len(), all.len());
        s.fill_rows(all.len() - 2, 50, &mut v);
        assert_eq!(v.len(), 2, "clamped to the pause point");
        s.fill_rows(10_000, 5, &mut v);
        assert!(v.is_empty());
    }

    #[test]
    fn the_generation_moves_when_the_view_changes() {
        let mut s = small();
        let g0 = s.generation();
        s.push(ev(Kind::File, Op::Read, "C:\\a", None));
        let g1 = s.generation();
        assert!(g1 > g0);
        s.pause();
        assert!(s.generation() > g1);
        let h = s.generation_handle();
        s.tick();
        assert_eq!(h.load(Relaxed), s.generation());
        s.tick(); // 1 -> 0 events/s: a visible change
        let g = s.generation();
        s.tick(); // 0 -> 0: nothing to repaint
        s.tick();
        assert_eq!(
            s.generation(),
            g,
            "an idle tick does not bump the generation"
        );
    }

    #[test]
    fn a_long_result_label_is_cut_on_a_character_boundary() {
        let l = Label::new(&"é".repeat(40));
        assert!(l.as_str().len() <= 31 && l.as_str().chars().all(|c| c == 'é'));
        assert_eq!(
            Label::new("OBJECT_NAME_NOT_FOUND").as_str(),
            "OBJECT_NAME_NOT_FOUND"
        );
        assert!(Label::default().is_empty());
    }

    #[test]
    fn lanes_count_new_events_and_are_refilled_from_the_store() {
        let mut s = small();
        let now = 133_800_000_000_000_000i64;
        for i in 0..400 {
            let mut e = ev(Kind::File, Op::Read, "C:\\x", None);
            e.ts = now - 1_000_000 * (i % 40) as i64;
            e.process = Some(if i % 4 == 0 { "steam.exe" } else { "other.exe" }.to_owned());
            s.push(e);
        }
        s.set_lanes(vec![LaneSpec::target("steam"), LaneSpec::all("all")], now);
        let mut out = Vec::new();
        assert_eq!(s.heat_fill(now, &mut out), 2);
        let sum = |lane: usize| {
            out[lane * BUCKETS..(lane + 1) * BUCKETS]
                .iter()
                .sum::<u32>()
        };
        assert_eq!((sum(0), sum(1)), (100, 400), "history was re-bucketed");
        let mut e = ev(Kind::File, Op::Read, "C:\\x", None);
        e.ts = now;
        e.process = Some("steam.exe".into());
        s.push(e);
        s.heat_fill(now, &mut out);
        assert_eq!(out[..BUCKETS].iter().sum::<u32>(), 101);
    }

    #[test]
    fn rank_for_ts_finds_the_nearest_row_across_chunks() {
        let mut s = small();
        for i in 0..1_000 {
            let mut e = ev(Kind::File, Op::Read, &format!("C:\\f{i}"), None);
            e.ts = 1_000_000 + i as i64 * 10;
            s.push(e);
        }
        for want in [0usize, 1, 63, 64, 500, 999] {
            assert_eq!(s.rank_for_ts(1_000_000 + want as i64 * 10), want);
        }
        assert_eq!(s.rank_for_ts(i64::MAX), 999, "clamped to the last row");
        assert_eq!(s.rank_for_ts(0), 0);
        s.edit_filter(|f| f.set_query("f5"));
        let r = s.rank_for_ts(1_000_000 + 500 * 10);
        let mut v = Vec::new();
        s.fill_rows(r, 1, &mut v);
        assert!(v[0].seq >= 500, "first matching row at or after the time");
    }

    #[test]
    fn a_smaller_budget_evicts_at_once_and_keeps_the_index_aligned() {
        let mut s = small();
        mixed(&mut s, 0, 30_000);
        assert_eq!(s.snapshot(1).evicted, 0);
        s.set_store_budget(100 * 1024);
        assert!(s.snapshot(1).evicted > 0);
        assert_eq!(rows_of(&mut s), expected(&s));
    }

    #[test]
    fn export_writes_the_header_and_the_view_or_everything() {
        let mut s = small();
        mixed(&mut s, 0, 500);
        s.edit_filter(|f| f.set_query("k:reg"));
        let cancel = AtomicBool::new(false);
        let write = |job: &ExportJob| {
            let mut buf = Vec::new();
            let n = job
                .write_jsonl(&mut buf, "{\"schema_version\":1}", &cancel)
                .unwrap();
            (n, String::from_utf8(buf).unwrap())
        };
        let view = s.export_job(true);
        let all = s.export_job(false);
        assert_eq!((view.len(), all.len()), (s.visible_len(), 500));
        let (n, text) = write(&view);
        assert_eq!(n as usize, view.len());
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("{\"schema_version\":1}"));
        for l in lines {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            assert_eq!(v["kind"], "registry");
        }
        let (n, text) = write(&all);
        assert_eq!((n, text.lines().count()), (500, 501));
        cancel.store(true, Relaxed);
        assert_eq!(write(&all).0, 0, "a cancelled export stops");
        // The live state still works after the tail was sealed for the export.
        mixed(&mut s, 500, 600);
        assert_eq!(rows_of(&mut s), expected(&s));
    }

    /// Orientation only (`cargo test --release -p tracer-view throughput -- --ignored --nocapture`):
    /// pushing with a live filter, then snapshotting at 30 fps, must be far below the 10k events/s
    /// the TUI has to sustain.
    #[test]
    #[ignore]
    fn throughput() {
        let mut s = state();
        s.edit_filter(|f| f.set_query("f1 p:a.exe"));
        let n = 2_000_000usize;
        let t = std::time::Instant::now();
        for i in 0..n {
            s.push(ev(
                Kind::File,
                Op::Read,
                &format!("C:\\dir\\f{}", i % 5000),
                None,
            ));
        }
        let push = t.elapsed();
        let t = std::time::Instant::now();
        for _ in 0..1000 {
            s.snapshot(50);
        }
        let snap = t.elapsed() / 1000;
        let t = std::time::Instant::now();
        s.edit_filter(|f| f.set_query("f2"));
        let rebuild = t.elapsed();
        println!(
            "push {:.0} events/s ({:.2} us each), snapshot(50) {:?}, filter rebuild of {} stored events {:?}",
            n as f64 / push.as_secs_f64(),
            push.as_secs_f64() * 1e6 / n as f64,
            snap,
            s.store.len(),
            rebuild
        );
    }
}
