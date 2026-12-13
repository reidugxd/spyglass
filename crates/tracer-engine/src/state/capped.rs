//! Bounded building blocks shared by the file and registry tables: a string interner, a map that
//! evicts its oldest entry past a cap, and tombstones for out-of-order `Close` events.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOMBSTONE_TTL: Duration = Duration::from_secs(10);
const TOMBSTONE_CAP: usize = 10_000;

/// Shares one allocation between equal paths. Strings nobody else references are swept.
#[derive(Debug, Default)]
pub(crate) struct Interner {
    set: HashSet<Arc<str>>,
    since_sweep: usize,
    sweep_every: usize,
}

impl Interner {
    pub(crate) fn new(sweep_every: usize) -> Self {
        Self {
            sweep_every: sweep_every.max(64),
            ..Self::default()
        }
    }

    pub(crate) fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(a) = self.set.get(s) {
            return Arc::clone(a);
        }
        let a: Arc<str> = Arc::from(s);
        self.set.insert(Arc::clone(&a));
        self.since_sweep += 1;
        if self.since_sweep >= self.sweep_every {
            self.set.retain(|a| Arc::strong_count(a) > 1);
            self.since_sweep = 0;
        }
        a
    }

    pub(crate) fn len(&self) -> usize {
        self.set.len()
    }
}

// ---------------------------------------------------------------- capped map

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
        if self.order.len() > 4 * self.cap + 16 {
            let map = &self.map;
            self.order
                .retain(|(k, s)| map.get(k).is_some_and(|(_, cur)| cur == s));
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
