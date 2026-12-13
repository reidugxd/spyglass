//! Bounded building blocks shared by the file and registry tables: a string interner, a map that
//! evicts its oldest entry past a cap, and tombstones for out-of-order `Close` events.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOMBSTONE_TTL: Duration = Duration::from_secs(10);
const TOMBSTONE_CAP: usize = 10_000;

/// Shares one allocation between equal paths. Strings nobody else references are swept whenever the
/// set has doubled since the last sweep, so its size stays proportional to the strings in use (not to
/// the table cap).
#[derive(Debug, Default)]
pub(crate) struct Interner {
    set: HashSet<Arc<str>>,
    /// Sweep when the set grows beyond this many strings.
    sweep_at: usize,
}

/// Smallest set that is worth sweeping.
const MIN_SWEEP: usize = 128;

impl Interner {
    pub(crate) fn new(_cap: usize) -> Self {
        Self {
            set: HashSet::new(),
            sweep_at: MIN_SWEEP,
        }
    }

    pub(crate) fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(a) = self.set.get(s) {
            return Arc::clone(a);
        }
        let a: Arc<str> = Arc::from(s);
        self.set.insert(Arc::clone(&a));
        if self.set.len() > self.sweep_at {
            self.set.retain(|a| Arc::strong_count(a) > 1);
            self.set.shrink_to_fit();
            self.sweep_at = (self.set.len() * 2).max(MIN_SWEEP);
        }
        a
    }

    pub(crate) fn len(&self) -> usize {
        self.set.len()
    }
}

/// Map that evicts its oldest-inserted entry once `cap` is exceeded.
#[derive(Debug)]
pub(crate) struct Capped<V> {
    pub(crate) map: HashMap<u64, (V, u64)>,
    order: VecDeque<(u64, u64)>,
    seq: u64,
    cap: usize,
    pub(crate) evictions: u64,
}

impl<V> Capped<V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            seq: 0,
            cap: cap.max(1),
            evictions: 0,
        }
    }

    pub(crate) fn insert(&mut self, key: u64, v: V) {
        self.seq += 1;
        self.map.insert(key, (v, self.seq));
        self.order.push_back((key, self.seq));
        while self.map.len() > self.cap {
            self.evict_one();
        }
        // The eviction queue holds one entry per insert; drop the stale ones as soon as they
        // outnumber the live ones (not only at the cap), so memory follows the live entries.
        if self.order.len() > 2 * self.map.len() + 1024 {
            let map = &self.map;
            self.order
                .retain(|(k, s)| map.get(k).is_some_and(|(_, cur)| cur == s));
            self.order.shrink_to(self.order.len() * 2);
        }
    }

    pub(crate) fn evict_one(&mut self) {
        while let Some((k, s)) = self.order.pop_front() {
            if self.map.get(&k).is_some_and(|(_, cur)| *cur == s) {
                self.map.remove(&k);
                self.evictions += 1;
                return;
            }
        }
    }

    pub(crate) fn get(&self, key: u64) -> Option<&V> {
        self.map.get(&key).map(|(v, _)| v)
    }

    pub(crate) fn remove(&mut self, key: u64) -> Option<V> {
        self.map.remove(&key).map(|(v, _)| v)
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// Entries in the eviction queue, live and stale (for tests).
    #[cfg(test)]
    pub(crate) fn queue_len(&self) -> usize {
        self.order.len()
    }
}

/// Remembers, for a few seconds, that an object was closed at `ts`. Real-time ETW can deliver
/// events from different per-CPU buffers out of order, so a `Close` may arrive before the (older)
/// `Create`/`Open` of the same object; the tombstone stops that late event from adding it back.
#[derive(Debug, Default)]
pub(crate) struct Tombstones {
    map: HashMap<u64, (i64, Instant)>,
    order: VecDeque<(u64, Instant)>,
}

impl Tombstones {
    pub(crate) fn insert(&mut self, key: u64, ts: i64, now: Instant) {
        self.map.insert(key, (ts, now));
        self.order.push_back((key, now));
        while self.map.len() > TOMBSTONE_CAP {
            match self.order.pop_front() {
                Some((k, at)) => {
                    if self.map.get(&k).is_some_and(|&(_, rec)| rec == at) {
                        self.map.remove(&k);
                    }
                }
                None => break,
            }
        }
    }

    /// `true` if a Close newer than `ts` was already seen for `key`.
    pub(crate) fn is_stale(&self, key: u64, ts: i64) -> bool {
        self.map
            .get(&key)
            .is_some_and(|&(close_ts, _)| ts < close_ts)
    }

    pub(crate) fn clear(&mut self, key: u64) {
        self.map.remove(&key);
    }

    pub(crate) fn expire(&mut self, now: Instant) {
        while let Some(&(k, at)) = self.order.front() {
            if now.saturating_duration_since(at) <= TOMBSTONE_TTL {
                break;
            }
            self.order.pop_front();
            // Remove only if the map still holds THIS tombstone (a newer Close replaced it otherwise).
            if self.map.get(&k).is_some_and(|&(_, rec)| rec == at) {
                self.map.remove(&k);
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_queue_stays_proportional_to_live_entries_not_to_the_cap() {
        // A huge cap, a handful of live keys rewritten over and over: the stale queue entries must be
        // compacted long before they reach 4 x cap.
        let mut m: Capped<u32> = Capped::new(50_000);
        for i in 0..200_000u64 {
            m.insert(i % 10, i as u32);
        }
        assert_eq!(m.len(), 10);
        assert!(
            m.queue_len() <= 2 * 10 + 1024 + 1,
            "queue_len={}",
            m.queue_len()
        );
    }

    #[test]
    fn eviction_order_survives_compaction() {
        let mut m: Capped<u64> = Capped::new(3);
        for i in 0..5_000u64 {
            m.insert(i, i);
        }
        assert_eq!(m.len(), 3);
        assert!(m.get(4_999).is_some() && m.get(4_997).is_some() && m.get(4_996).is_none());
    }

    #[test]
    fn interner_stays_proportional_to_the_strings_in_use() {
        let mut i = Interner::new(50_000);
        let keep: Vec<Arc<str>> = (0..10).map(|n| i.intern(&format!("keep{n}"))).collect();
        for n in 0..50_000 {
            i.intern(&format!("transient{n}")); // nobody keeps these
        }
        assert!(i.len() <= 2 * (10 + 128) + 128, "interned={}", i.len());
        assert_eq!(keep.len(), 10);
        assert!(
            Arc::ptr_eq(&i.intern("keep3"), &keep[3]),
            "strings still in use keep their identity"
        );
    }
}
