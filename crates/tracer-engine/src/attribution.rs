//! Who produced the events: per-second, per-process, per-provider counts of the events the decode
//! thread received, bucketed by EVENT timestamp (not by wall clock, so a lagging decode thread does
//! not smear a burst over several seconds).
//!
//! Purpose: name the process and provider behind a burst. Events dropped at the queue never reach
//! the decode thread, so the counts are of the events that got through (the callback keeps its own
//! per-provider drop counters). Off by default: it costs one small hash update per event.

use crate::state::process::ProcessTable;
use etw_core::consumer::provider_index;
use etw_core::record::OwnedEvent;
use std::collections::HashMap;

/// Processes listed per second.
pub const TOP_N: usize = 5;
/// Finished seconds kept for the next tick (the oldest are dropped past this).
const READY_CAP: usize = 64;
/// FILETIME ticks (100 ns) per second.
const TICKS_PER_SEC: i64 = 10_000_000;

/// Events of one process in one second, per provider (Process, File, Registry, other).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PidCount {
    pub pid: u32,
    /// Name at the time the second was summarized (`None` if the process is unknown by then).
    pub name: Option<String>,
    pub by_provider: [u32; 4],
}

impl PidCount {
    pub fn total(&self) -> u64 {
        self.by_provider.iter().map(|&n| u64::from(n)).sum()
    }
}

/// One finished second.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecondSummary {
    /// FILETIME second: `ts / 10_000_000` (ticks since 1601-01-01).
    pub second: i64,
    pub total: u64,
    pub by_provider: [u64; 4],
    pub distinct_pids: usize,
    /// The busiest processes of that second, most events first.
    pub top: Vec<PidCount>,
}

impl SecondSummary {
    /// The FILETIME tick count of the start of this second (for `filetime_to_rfc3339`).
    pub fn start_ticks(&self) -> i64 {
        self.second.saturating_mul(TICKS_PER_SEC)
    }
}

type Bucket = HashMap<u32, [u32; 4]>;

#[derive(Debug, Default)]
pub struct Attribution {
    /// Seconds still open (events of neighbouring CPUs' buffers arrive slightly out of order).
    open: Vec<(i64, Bucket)>,
    max_second: Option<i64>,
    ready: Vec<SecondSummary>,
    /// The second with the most events seen so far.
    pub best: Option<SecondSummary>,
    /// Events that arrived more than a second after their second was closed (not counted above).
    pub late: u64,
}

impl Attribution {
    /// Counts one received event. Seconds more than one second behind the newest are closed.
    pub fn record(&mut self, ev: &OwnedEvent, names: &ProcessTable) {
        let second = ev.timestamp().div_euclid(TICKS_PER_SEC);
        // Its second was already summarized: counting it would emit a second summary for the same
        // second with a tiny total. It is counted in `late` instead.
        if self.max_second.is_some_and(|m| second < m - 1) {
            self.late += 1;
            return;
        }
        let idx = match self.open.iter().rposition(|(s, _)| *s == second) {
            Some(i) => i,
            None => {
                self.open.push((second, Bucket::new()));
                self.open.len() - 1
            }
        };
        let slot =
            &mut self.open[idx].1.entry(ev.pid()).or_default()[provider_index(&ev.provider())];
        *slot = slot.saturating_add(1);

        if self.max_second.is_none_or(|m| second > m) {
            self.max_second = Some(second);
            self.close_old(names);
        }
    }

    fn close_old(&mut self, names: &ProcessTable) {
        let Some(max) = self.max_second else {
            return;
        };
        let (mut old, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|(s, _)| *s < max - 1);
        self.open = keep;
        old.sort_by_key(|(s, _)| *s);
        for (s, b) in old {
            self.finish_second(s, b, names);
        }
    }

    /// Closes every open second (end of input).
    pub fn finish(&mut self, names: &ProcessTable) {
        let mut all = std::mem::take(&mut self.open);
        all.sort_by_key(|(s, _)| *s);
        for (s, b) in all {
            self.finish_second(s, b, names);
        }
    }

    fn finish_second(&mut self, second: i64, bucket: Bucket, names: &ProcessTable) {
        let mut by_provider = [0u64; 4];
        let mut rows: Vec<PidCount> = bucket
            .into_iter()
            .map(|(pid, c)| {
                for (t, n) in by_provider.iter_mut().zip(c) {
                    *t += u64::from(n);
                }
                PidCount {
                    pid,
                    name: None,
                    by_provider: c,
                }
            })
            .collect();
        let distinct_pids = rows.len();
        rows.sort_by_key(|r| std::cmp::Reverse(r.total()));
        rows.truncate(TOP_N);
        for r in &mut rows {
            r.name = names.lookup(r.pid).map(|p| p.name.clone());
        }
        let summary = SecondSummary {
            second,
            total: by_provider.iter().sum(),
            by_provider,
            distinct_pids,
            top: rows,
        };
        if self.best.as_ref().is_none_or(|b| summary.total > b.total) {
            self.best = Some(summary.clone());
        }
        if self.ready.len() >= READY_CAP {
            self.ready.remove(0);
        }
        self.ready.push(summary);
    }

    /// Seconds finished since the last call.
    pub fn take_ready(&mut self) -> Vec<SecondSummary> {
        std::mem::take(&mut self.ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use etw_core::GUID;
    use etw_core::provider::{KERNEL_FILE, KERNEL_REGISTRY};

    fn ev(provider: GUID, pid: u32, secs: f64) -> OwnedEvent {
        let ts = (secs * TICKS_PER_SEC as f64) as i64;
        OwnedEvent::synthetic(provider, 1, 0, pid, 1, ts)
    }

    #[test]
    fn a_second_closes_only_when_a_later_one_is_two_seconds_ahead() {
        let names = ProcessTable::default();
        let mut a = Attribution::default();
        a.record(&ev(KERNEL_FILE.guid, 10, 100.1), &names);
        a.record(&ev(KERNEL_FILE.guid, 10, 101.1), &names);
        assert!(a.take_ready().is_empty(), "100 may still get late events");
        a.record(&ev(KERNEL_FILE.guid, 10, 102.1), &names);
        let ready = a.take_ready();
        assert_eq!(ready.len(), 1);
        assert_eq!((ready[0].second, ready[0].total), (100, 1));
    }

    #[test]
    fn out_of_order_events_land_in_their_own_second() {
        let names = ProcessTable::default();
        let mut a = Attribution::default();
        a.record(&ev(KERNEL_FILE.guid, 10, 100.9), &names);
        a.record(&ev(KERNEL_FILE.guid, 10, 101.2), &names);
        a.record(&ev(KERNEL_FILE.guid, 11, 100.95), &names); // late, same second as the first
        a.finish(&names);
        let ready = a.take_ready();
        assert_eq!(ready.len(), 2);
        assert_eq!((ready[0].second, ready[0].total), (100, 2));
        assert_eq!((ready[1].second, ready[1].total), (101, 1));
    }

    #[test]
    fn an_event_for_a_closed_second_is_counted_late_not_summarized_twice() {
        let names = ProcessTable::default();
        let mut a = Attribution::default();
        for _ in 0..40 {
            a.record(&ev(KERNEL_FILE.guid, 10, 100.5), &names);
        }
        a.record(&ev(KERNEL_FILE.guid, 10, 103.5), &names); // closes second 100
        a.record(&ev(KERNEL_FILE.guid, 11, 100.7), &names); // two seconds late
        a.finish(&names);
        assert_eq!(a.late, 1);
        let seconds: Vec<(i64, u64)> = a.take_ready().iter().map(|s| (s.second, s.total)).collect();
        assert_eq!(seconds, [(100, 40), (103, 1)], "each second appears once");
    }

    #[test]
    fn top_lists_the_busiest_processes_per_provider() {
        let names = ProcessTable::default();
        let mut a = Attribution::default();
        for _ in 0..5 {
            a.record(&ev(KERNEL_FILE.guid, 7, 50.0), &names);
        }
        for _ in 0..3 {
            a.record(&ev(KERNEL_REGISTRY.guid, 8, 50.0), &names);
        }
        a.record(&ev(KERNEL_FILE.guid, 9, 50.0), &names);
        a.finish(&names);
        let best = a.best.clone().expect("one second was seen");
        assert_eq!(best.total, 9);
        assert_eq!(best.by_provider, [0, 6, 3, 0]);
        assert_eq!(best.distinct_pids, 3);
        assert_eq!(best.top[0].pid, 7);
        assert_eq!(best.top[0].by_provider, [0, 5, 0, 0]);
        assert_eq!(best.top[1].pid, 8);
    }

    #[test]
    fn top_is_limited_and_best_is_the_busiest_second() {
        let names = ProcessTable::default();
        let mut a = Attribution::default();
        for pid in 1..=20u32 {
            a.record(&ev(KERNEL_FILE.guid, pid, 10.0), &names);
        }
        a.record(&ev(KERNEL_FILE.guid, 1, 11.0), &names);
        a.finish(&names);
        let best = a.best.clone().unwrap();
        assert_eq!((best.second, best.total, best.top.len()), (10, 20, TOP_N));
        assert_eq!(best.distinct_pids, 20);
    }

    #[test]
    fn unfinished_work_is_kept_bounded() {
        let names = ProcessTable::default();
        let mut a = Attribution::default();
        for s in 0..(READY_CAP as i64 + 50) {
            a.record(&ev(KERNEL_FILE.guid, 1, s as f64), &names);
        }
        assert!(a.take_ready().len() <= READY_CAP);
    }
}
