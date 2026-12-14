//! Counters behind the side panel: busiest processes, busiest paths and an events/s history.
//! Both maps are bounded; when full they drop the entries seen only once (then, if still full,
//! everything), so the top lists are approximate on a very diverse capture.

use std::collections::{HashMap, VecDeque};
use tracer_engine::model::Event;

const MAX_PROCS: usize = 4_096;
const MAX_PATHS: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopEntry {
    pub label: String,
    pub count: u64,
}

#[derive(Default)]
pub struct Aggregates {
    procs: HashMap<u32, (String, u64)>,
    paths: HashMap<String, u64>,
}

impl Aggregates {
    pub fn add(&mut self, e: &Event) {
        let name = e.process.as_deref().unwrap_or("?");
        match self.procs.get_mut(&e.pid) {
            Some((n, c)) => {
                *c += 1;
                if n != name {
                    name.clone_into(n);
                }
            }
            None => {
                if self.procs.len() >= MAX_PROCS {
                    self.procs.retain(|_, (_, c)| *c > 1);
                    if self.procs.len() >= MAX_PROCS {
                        self.procs.clear();
                    }
                }
                self.procs.insert(e.pid, (name.to_owned(), 1));
            }
        }
        if let Some(p) = e.path.as_deref() {
            match self.paths.get_mut(p) {
                Some(c) => *c += 1,
                None => {
                    if self.paths.len() >= MAX_PATHS {
                        self.paths.retain(|_, c| *c > 1);
                        if self.paths.len() >= MAX_PATHS {
                            self.paths.clear();
                        }
                    }
                    self.paths.insert(p.to_owned(), 1);
                }
            }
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
            .map(|(pid, (name, c))| (format!("{name} ({pid})"), *c))
            .collect();
        top(&mut v, n)
    }

    pub fn top_paths(&self, n: usize) -> Vec<TopEntry> {
        let mut v: Vec<_> = self.paths.iter().map(|(p, c)| (p.clone(), *c)).collect();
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
    use crate::style::tests::ev;
    use tracer_engine::model::{Kind, Op};

    #[test]
    fn top_lists_are_sorted_and_bounded() {
        let mut a = Aggregates::default();
        for _ in 0..3 {
            a.add(&ev(Kind::File, Op::Read, "C:\\hot", None));
        }
        a.add(&ev(Kind::File, Op::Read, "C:\\cold", None));
        let t = a.top_paths(5);
        assert_eq!(t[0].label, "C:\\hot");
        assert_eq!(t[0].count, 3);
        assert_eq!(t.len(), 2);
        assert_eq!(a.top_processes(1)[0].count, 4);
        assert_eq!(a.top_paths(0).len(), 0);
    }

    #[test]
    fn the_path_map_never_exceeds_its_cap() {
        let mut a = Aggregates::default();
        for i in 0..(MAX_PATHS * 2 + 10) {
            a.add(&ev(Kind::File, Op::Read, &format!("C:\\f{i}"), None));
        }
        assert!(a.paths.len() <= MAX_PATHS);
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
