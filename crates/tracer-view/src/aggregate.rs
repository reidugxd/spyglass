//! Counters behind the side panel: busiest processes, busiest paths and an events/s history.
//! Both maps are bounded; when full they drop the entries seen only once (then, if still full,
//! everything), so the top lists are approximate on a very diverse capture.

use crate::filter::{PidMap, PtrMap};
use std::collections::VecDeque;
use std::sync::Arc;

const MAX_PROCS: usize = 4_096;
const MAX_PATHS: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopEntry {
    pub label: String,
    pub count: u64,
}

fn key(a: &Arc<str>) -> usize {
    Arc::as_ptr(a).cast::<u8>() as usize
}

/// Counts per process and per path. Strings must come from one interner (equal text, one `Arc`):
/// the path map is keyed by the string's address, which makes counting a million events cheap.
#[derive(Default)]
pub struct Aggregates {
    procs: PidMap<(Option<Arc<str>>, u64)>,
    paths: PtrMap<(Arc<str>, u64)>,
}

impl Aggregates {
    pub fn add(&mut self, pid: u32, process: Option<&Arc<str>>, path: Option<&Arc<str>>) {
        self.bump_proc(pid, process, 1);
        if let Some(p) = path {
            self.bump_path(p, 1);
        }
    }

    fn bump_proc(&mut self, pid: u32, name: Option<&Arc<str>>, n: u64) {
        match self.procs.get_mut(&pid) {
            Some((cur, c)) => {
                *c += n;
                let same = match (cur.as_ref(), name) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    cur.clone_from(&name.cloned());
                }
            }
            None => {
                if self.procs.len() >= MAX_PROCS {
                    self.procs.retain(|_, (_, c)| *c > 1);
                    if self.procs.len() >= MAX_PROCS {
                        self.procs.clear();
                    }
                }
                self.procs.insert(pid, (name.cloned(), n));
            }
        }
    }

    fn bump_path(&mut self, p: &Arc<str>, n: u64) {
        match self.paths.get_mut(&key(p)) {
            Some((_, c)) => *c += n,
            None => {
                if self.paths.len() >= MAX_PATHS {
                    self.paths.retain(|_, (_, c)| *c > 1);
                    if self.paths.len() >= MAX_PATHS {
                        self.paths.clear();
                    }
                }
                self.paths.insert(key(p), (p.clone(), n));
            }
        }
    }

    /// Adds another set of counts (a background rebuild finishing while live events kept counting).
    pub fn merge(&mut self, other: Aggregates) {
        for (pid, (name, c)) in other.procs {
            self.bump_proc(pid, name.as_ref(), c);
        }
        for (_, (p, c)) in other.paths {
            self.bump_path(&p, c);
        }
    }

    pub fn clear(&mut self) {
        self.procs.clear();
        self.paths.clear();
    }

    pub fn top_processes(&self, n: usize) -> Vec<TopEntry> {
        let mut v: Vec<_> = self
            .procs
            .iter()
            .map(|(pid, (name, c))| (format!("{} ({pid})", name.as_deref().unwrap_or("?")), *c))
            .collect();
        top(&mut v, n)
    }

    pub fn top_paths(&self, n: usize) -> Vec<TopEntry> {
        let mut v: Vec<_> = self
            .paths
            .values()
            .map(|(p, c)| (p.to_string(), *c))
            .collect();
        top(&mut v, n)
    }
}

fn top(v: &mut [(String, u64)], n: usize) -> Vec<TopEntry> {
    let n = n.min(v.len());
    if n == 0 {
        return Vec::new();
    }
    // Ties broken by label so the list does not flicker between frames.
    let by = |a: &(String, u64), b: &(String, u64)| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0));
    v.select_nth_unstable_by(n - 1, by);
    v[..n].sort_by(by);
    v[..n]
        .iter()
        .map(|(label, count)| TopEntry {
            label: label.clone(),
            count: *count,
        })
        .collect()
}

/// Events per second for the last `cap` seconds (oldest first).
pub struct RateHistory {
    samples: VecDeque<u64>,
    cap: usize,
    current: u64,
}

impl RateHistory {
    pub fn new(cap: usize) -> Self {
        RateHistory {
            samples: VecDeque::with_capacity(cap),
            cap: cap.max(2),
            current: 0,
        }
    }
    pub fn count(&mut self) {
        self.current += 1;
    }
    pub fn count_n(&mut self, n: u64) {
        self.current += n;
    }
    /// Closes the current second.
    pub fn tick(&mut self) {
        if self.samples.len() == self.cap {
            self.samples.pop_front();
        }
        self.samples.push_back(self.current);
        self.current = 0;
    }
    pub fn samples(&self) -> Vec<u64> {
        self.samples.iter().copied().collect()
    }
    pub fn last(&self) -> u64 {
        self.samples.back().copied().unwrap_or(0)
    }
    pub fn peak(&self) -> u64 {
        self.samples.iter().copied().max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packed::Interner;
    use crate::style::tests::ev;
    use tracer_engine::model::{Event, Kind, Op};

    fn add(a: &mut Aggregates, i: &mut Interner, e: &Event) {
        let p = e.process.as_deref().map(|s| i.intern(s));
        let q = e.path.as_deref().map(|s| i.intern(s));
        a.add(e.pid, p.as_ref(), q.as_ref());
    }

    #[test]
    fn top_lists_are_sorted_and_bounded() {
        let (mut a, mut i) = (Aggregates::default(), Interner::default());
        for _ in 0..3 {
            add(&mut a, &mut i, &ev(Kind::File, Op::Read, "C:\\hot", None));
        }
        add(&mut a, &mut i, &ev(Kind::File, Op::Read, "C:\\cold", None));
        let t = a.top_paths(5);
        assert_eq!(t[0].label, "C:\\hot");
        assert_eq!(t[0].count, 3);
        assert_eq!(t.len(), 2);
        assert_eq!(a.top_processes(1)[0].count, 4);
        assert_eq!(a.top_paths(0).len(), 0);
    }

    #[test]
    fn the_path_map_never_exceeds_its_cap() {
        let (mut a, mut i) = (Aggregates::default(), Interner::default());
        for n in 0..(MAX_PATHS * 2 + 10) {
            add(
                &mut a,
                &mut i,
                &ev(Kind::File, Op::Read, &format!("C:\\f{n}"), None),
            );
        }
        assert!(a.paths.len() <= MAX_PATHS);
    }

    #[test]
    fn merging_adds_counts() {
        let mut i = Interner::default();
        let (mut a, mut b) = (Aggregates::default(), Aggregates::default());
        add(&mut a, &mut i, &ev(Kind::File, Op::Read, "C:\\x", None));
        add(&mut b, &mut i, &ev(Kind::File, Op::Read, "C:\\x", None));
        add(&mut b, &mut i, &ev(Kind::File, Op::Read, "C:\\y", None));
        a.merge(b);
        let t = a.top_paths(5);
        assert_eq!((t[0].label.as_str(), t[0].count), ("C:\\x", 2));
        assert_eq!(a.top_processes(1)[0].count, 3);
    }

    #[test]
    fn rate_history_keeps_the_last_seconds() {
        let mut r = RateHistory::new(3);
        for n in [5, 7, 9, 11] {
            r.count_n(n);
            r.tick();
        }
        assert_eq!(r.samples(), vec![7, 9, 11]);
        assert_eq!((r.last(), r.peak()), (11, 11));
    }
}
