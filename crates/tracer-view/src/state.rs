//! The state a renderer reads: store + filter + the filtered index + pause/scroll + aggregates.
//!
//! The filtered view is an index of sequence numbers kept up to date incrementally, so a frame never
//! re-filters the store. Renderers call [`ViewState::snapshot`] at a fixed rate (about 30 fps).

use crate::aggregate::{Aggregates, RateHistory, TopEntry};
use crate::filter::ViewFilter;
use crate::store::EventStore;
use crate::style::{Severity, failure_label, severity};
use std::collections::VecDeque;
use tracer_engine::model::{Event, Kind, Op};

#[derive(Debug, Clone)]
pub struct ViewConfig {
    /// Byte budget of the event store (estimated heap cost).
    pub store_bytes: usize,
    /// Seconds of events/s history (sparkline width).
    pub history_secs: usize,
    /// Entries in each top list.
    pub top_n: usize,
}

impl Default for ViewConfig {
    fn default() -> Self {
        ViewConfig {
            store_bytes: 32 * 1024 * 1024,
            history_secs: 120,
            top_n: 10,
        }
    }
}

/// One table row, ready to draw (the renderer only shortens and colours it).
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

pub struct ViewState {
    cfg: ViewConfig,
    store: EventStore,
    filter: ViewFilter,
    /// Sequence numbers of the stored events that match the filter (ascending).
    filtered: VecDeque<u64>,
    agg: Aggregates,
    rate: RateHistory,
    top_procs: Vec<TopEntry>,
    top_paths: Vec<TopEntry>,
    /// While paused: events with `seq >= paused_at` are not shown.
    paused_at: Option<u64>,
    /// Rows between the bottom of the window and the newest visible event (0 = following).
    scroll_back: usize,
    total_seen: u64,
}

impl ViewState {
    pub fn new(cfg: ViewConfig) -> Self {
        ViewState {
            store: EventStore::new(cfg.store_bytes),
            rate: RateHistory::new(cfg.history_secs),
            cfg,
            filter: ViewFilter::default(),
            filtered: VecDeque::new(),
            agg: Aggregates::default(),
            top_procs: Vec::new(),
            top_paths: Vec::new(),
            paused_at: None,
            scroll_back: 0,
            total_seen: 0,
        }
    }

    pub fn push(&mut self, ev: Event) {
        self.total_seen += 1;
        self.rate.count();
        let matches = self.filter.matches(&ev);
        if matches {
            self.agg.add(&ev);
        }
        let seq = self.store.push(ev);
        if matches {
            self.filtered.push_back(seq);
            // Keep the viewport still while the user reads older rows.
            if self.scroll_back > 0 && self.paused_at.is_none() {
                self.scroll_back += 1;
            }
        }
        let first = self.store.first_seq();
        while self.filtered.front().is_some_and(|s| *s < first) {
            self.filtered.pop_front();
        }
    }

    pub fn push_batch(&mut self, evs: impl IntoIterator<Item = Event>) {
        for e in evs {
            self.push(e);
        }
    }

    /// Once a second: closes the events/s sample and refreshes the top lists.
    pub fn tick(&mut self) {
        self.rate.tick();
        self.top_procs = self.agg.top_processes(self.cfg.top_n);
        self.top_paths = self.agg.top_paths(self.cfg.top_n);
    }

    pub fn filter(&self) -> &ViewFilter {
        &self.filter
    }

    /// Applies `f` to a copy of the filter and rebuilds the index (and the aggregates) if it changed.
    pub fn edit_filter(&mut self, f: impl FnOnce(&mut ViewFilter)) {
        let mut next = self.filter.clone();
        f(&mut next);
        if next != self.filter {
            self.filter = next;
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        self.filtered.clear();
        self.agg.clear();
        for s in self.store.iter() {
            if self.filter.matches(&s.ev) {
                self.filtered.push_back(s.seq);
                self.agg.add(&s.ev);
            }
        }
        self.scroll_back = 0;
        self.tick_lists();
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
        }
    }
    pub fn resume(&mut self) {
        // A scrolled-back viewport must not jump by what arrived during the pause.
        if let Some(limit) = self.paused_at.take()
            && self.scroll_back > 0
        {
            let before = self.filtered.partition_point(|s| *s < limit);
            self.scroll_back += self.filtered.len() - before;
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
        self.filtered.clear();
        self.agg.clear();
        self.top_procs.clear();
        self.top_paths.clear();
        if self.paused_at.is_some() {
            self.paused_at = Some(self.store.next_seq());
        }
        self.scroll_back = 0;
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

    /// Index one past the last visible matching entry (respects the pause point).
    fn visible_end(&self) -> usize {
        match self.paused_at {
            Some(limit) => self.filtered.partition_point(|s| *s < limit),
            None => self.filtered.len(),
        }
    }

    pub fn snapshot(&mut self, height: usize) -> Snapshot {
        let visible = self.visible_end();
        // Clamp the scroll offset to what exists (events may have been evicted or filtered away).
        self.scroll_back = self.scroll_back.min(visible.saturating_sub(height));
        let end = visible - self.scroll_back.min(visible);
        let start = end.saturating_sub(height);
        let rows: Vec<Row> = (start..end)
            .filter_map(|i| self.store.get(self.filtered[i]))
            .map(|s| to_row(s.seq, &s.ev))
            .collect();
        Snapshot {
            matching: visible,
            position: end,
            following: self.scroll_back == 0,
            paused: self.is_paused(),
            arrived_while_paused: self
                .paused_at
                .map_or(0, |p| self.store.next_seq().saturating_sub(p)),
            rows,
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

    /// The event behind a sequence number (for a details view), if it is still stored.
    pub fn event(&self, seq: u64) -> Option<&Event> {
        self.store.get(seq).map(|s| &s.ev)
    }
}

fn to_row(seq: u64, e: &Event) -> Row {
    Row {
        seq,
        ts: e.ts,
        pid: e.pid,
        process: e.process.clone().unwrap_or_else(|| "?".to_owned()),
        kind: e.kind,
        op: e.op,
        path: e.path.clone().unwrap_or_default(),
        unresolved: e.unresolved,
        result: failure_label(e),
        severity: severity(e),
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
