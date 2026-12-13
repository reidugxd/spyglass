//! Bounded building blocks shared by the file and registry tables: a string interner, a map that
//! evicts its oldest entry past a cap, and tombstones for out-of-order `Close` events.

use std::collections::{HashMap, HashSet, VecDeque};
use std::mem::size_of;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOMBSTONE_TTL: Duration = Duration::from_secs(10);
const TOMBSTONE_CAP: usize = 10_000;

/// Length, capacity and estimated heap size of one container (`--stats`, `--mem-log`).
///
/// `cap` is what the container has reserved: containers never give capacity back after a burst,
/// so `cap` far above `len` is memory held for nothing. `est_bytes` is an ESTIMATE from `cap` and
/// the entry size (hash tables: x8/7 for the load factor plus one control byte per slot; string
/// payloads are included where the container owns them). It is not an allocator measurement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContainerStat {
    pub name: &'static str,
    pub len: usize,
    pub cap: usize,
    pub est_bytes: usize,
}

/// Estimated bytes of a hash table with room for `cap` entries of `entry` bytes.
pub(crate) fn hash_bytes(cap: usize, entry: usize) -> usize {
    cap.saturating_mul(entry + 1).saturating_mul(8) / 7
}

pub(crate) fn deque_bytes<T>(cap: usize) -> usize {
    cap.saturating_mul(size_of::<T>())
}

/// A container is "sparse" when it has reserved more than 4x what it holds (plus a floor, so small
/// ones are left alone): after a burst the capacity would otherwise stay for the rest of the run.
fn is_sparse(len: usize, cap: usize) -> bool {
    cap > len.saturating_mul(4).saturating_add(1024)
}

/// Gives back the capacity of a map that a burst grew and that is now mostly empty. Shrinks to twice
/// the live size (so it does not shrink again on the next small change); a no-op unless sparse.
pub(crate) fn shrink_map<K: std::hash::Hash + Eq, V>(m: &mut HashMap<K, V>) {
    if is_sparse(m.len(), m.capacity()) {
        m.shrink_to(m.len() * 2 + 256);
    }
}

/// Same as [`shrink_map`] for a queue.
pub(crate) fn shrink_deque<T>(d: &mut VecDeque<T>) {
    if is_sparse(d.len(), d.capacity()) {
        d.shrink_to(d.len() * 2 + 256);
    }
}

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

    /// The set itself plus the string payloads it owns (`Arc` counters + bytes).
    pub(crate) fn stats(&self, name: &'static str, out: &mut Vec<ContainerStat>) {
        let strings: usize = self.set.iter().map(|s| s.len() + 16).sum();
        out.push(ContainerStat {
            name,
            len: self.set.len(),
            cap: self.set.capacity(),
            est_bytes: hash_bytes(self.set.capacity(), size_of::<Arc<str>>()) + strings,
        });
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

    /// Returns capacity that a burst grew and that is no longer needed (see [`shrink_map`]).
    pub(crate) fn shrink_if_sparse(&mut self) {
        // `remove` leaves its eviction-queue entry behind and compaction otherwise runs only on
        // insert, so after a burst of closes the queue can be all stale: compact it first.
        if self.order.len() > 2 * self.map.len() + 1024 {
            let map = &self.map;
            self.order
                .retain(|(k, s)| map.get(k).is_some_and(|(_, cur)| cur == s));
        }
        shrink_map(&mut self.map);
        shrink_deque(&mut self.order);
    }

    /// Inserts made since `key` was last inserted (0 = the newest insert), `None` if absent.
    /// A measure of how long an entry has been sitting in the map, in the map's own clock.
    pub(crate) fn age(&self, key: u64) -> Option<u64> {
        self.map.get(&key).map(|(_, s)| self.seq - s)
    }

    pub(crate) fn remove(&mut self, key: u64) -> Option<V> {
        self.map.remove(&key).map(|(v, _)| v)
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// The map and its eviction queue (live and stale entries).
    pub(crate) fn stats(
        &self,
        map_name: &'static str,
        order_name: &'static str,
        out: &mut Vec<ContainerStat>,
    ) {
        out.push(ContainerStat {
            name: map_name,
            len: self.map.len(),
            cap: self.map.capacity(),
            est_bytes: hash_bytes(self.map.capacity(), size_of::<(u64, (V, u64))>()),
        });
        out.push(ContainerStat {
            name: order_name,
            len: self.order.len(),
            cap: self.order.capacity(),
            est_bytes: deque_bytes::<(u64, u64)>(self.order.capacity()),
        });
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
        // Object addresses are reused constantly, so the same few keys can be closed over and over
        // while the 10 s TTL keeps every one of those pushes in the queue: bound the queue by the
        // number of live tombstones, not by the event rate. Stale entries (replaced or cleared
        // tombstones) go as soon as they outnumber the live ones.
        if self.order.len() > 2 * self.map.len() + 1024 {
            let map = &self.map;
            self.order
                .retain(|(k, at)| map.get(k).is_some_and(|&(_, rec)| rec == *at));
        }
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

    /// Returns capacity that a burst grew and that is no longer needed (see [`shrink_map`]).
    pub(crate) fn shrink_if_sparse(&mut self) {
        shrink_map(&mut self.map);
        shrink_deque(&mut self.order);
    }

    /// The map and its time-ordered queue (one entry per insert until it expires).
    pub(crate) fn stats(
        &self,
        map_name: &'static str,
        order_name: &'static str,
        out: &mut Vec<ContainerStat>,
    ) {
        out.push(ContainerStat {
            name: map_name,
            len: self.map.len(),
            cap: self.map.capacity(),
            est_bytes: hash_bytes(self.map.capacity(), size_of::<(u64, (i64, Instant))>()),
        });
        out.push(ContainerStat {
            name: order_name,
            len: self.order.len(),
            cap: self.order.capacity(),
            est_bytes: deque_bytes::<(u64, Instant)>(self.order.capacity()),
        });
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
    fn stats_report_capacity_that_does_not_come_back_after_a_burst() {
        // The premise of the M5.1 memory work: a map that held N entries keeps room for N.
        let mut m: Capped<u32> = Capped::new(50_000);
        for i in 0..5_000u64 {
            m.insert(i, 0);
        }
        for i in 0..5_000u64 {
            m.remove(i);
        }
        let mut v = Vec::new();
        m.stats("m", "m.order", &mut v);
        assert_eq!((v[0].name, v[0].len), ("m", 0));
        assert!(v[0].cap >= 5_000, "cap={}", v[0].cap);
        assert!(v[0].est_bytes > 0);
        assert_eq!(v[1].name, "m.order");
        assert!(
            v[1].cap >= v[1].len && v[1].len > 0,
            "stale order entries are still queued"
        );
    }

    #[test]
    fn tombstone_queue_is_bounded_by_live_tombstones_not_by_the_event_rate() {
        // A few object addresses closed over and over inside the 10 s TTL (addresses are reused).
        let mut t = Tombstones::default();
        let now = Instant::now();
        for i in 0..300_000u64 {
            t.insert(i % 20, i as i64, now + Duration::from_nanos(i));
        }
        assert_eq!(t.len(), 20);
        assert!(
            t.order.len() <= 2 * 20 + 1024 + 1,
            "queue grew to {}",
            t.order.len()
        );
        // Expiry still works on the compacted queue: only the newest push of each key is live.
        t.expire(now + Duration::from_secs(60));
        assert_eq!(t.len(), 0);
    }

    #[test]
    fn sparse_containers_give_their_capacity_back_and_dense_ones_are_left_alone() {
        let mut m: Capped<u32> = Capped::new(100_000);
        for i in 0..40_000u64 {
            m.insert(i, 0);
        }
        for i in 0..39_990u64 {
            m.remove(i);
        }
        let before = m.map.capacity();
        assert!(before >= 40_000);
        m.shrink_if_sparse();
        assert!(
            m.map.capacity() < before / 8,
            "{} -> {}",
            before,
            m.map.capacity()
        );
        assert!(
            m.order.capacity() < 5_000,
            "order cap {}",
            m.order.capacity()
        );
        assert_eq!(m.len(), 10);
        assert!(m.get(39_995).is_some(), "live entries survive a shrink");
        // A dense one is not touched (no pointless rehash every second).
        let mut d: Capped<u32> = Capped::new(100_000);
        for i in 0..5_000u64 {
            d.insert(i, 0);
        }
        let cap = d.map.capacity();
        d.shrink_if_sparse();
        assert_eq!(d.map.capacity(), cap);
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
