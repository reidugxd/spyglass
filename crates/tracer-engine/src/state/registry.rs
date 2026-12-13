//! Registry correlation state: `KeyObject -> path`.
//!
//! Kernel-Registry names keys only when they are opened or created, relative to a base object
//! (`BaseObject` + `RelativeName`); every later event (SetValue, DeleteKey, Close, ...) carries just
//! the `KeyObject` (their `KeyName` field is empty in practice). The table therefore maps each
//! live key object to its full, already-normalized path (`HKLM\...`, `HKCU\...`).

use super::capped::{Capped, ContainerStat, Interner, Tombstones};
use std::sync::Arc;
use std::time::Instant;

pub use super::file::DEFAULT_CAP;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeySizes {
    pub keys: usize,
    pub peak_keys: usize,
    pub tombstones: usize,
    pub interned: usize,
    pub evictions: u64,
    /// Key objects added / closed. `added == closed + evictions + keys` (checked in tests).
    pub added: u64,
    pub closed: u64,
}

#[derive(Debug)]
pub struct KeyTable {
    keys: Capped<Arc<str>>,
    tombstones: Tombstones,
    interner: Interner,
    peak: usize,
    added: u64,
    closed: u64,
}

impl KeyTable {
    pub fn new(cap: usize) -> Self {
        Self {
            keys: Capped::new(cap),
            tombstones: Tombstones::default(),
            interner: Interner::new(cap),
            peak: 0,
            added: 0,
            closed: 0,
        }
    }

    /// Records `key -> path`. Returns `false` (recording nothing) if a Close newer than `ts` was
    /// already seen for this object: the Open arrived out of order.
    pub fn on_open(&mut self, key: u64, path: &str, ts: i64) -> bool {
        if self.tombstones.is_stale(key, ts) {
            return false;
        }
        self.tombstones.clear(key);
        let p = self.interner.intern(path);
        if self.keys.get(key).is_none() {
            self.added += 1;
        }
        self.keys.insert(key, p);
        self.peak = self.peak.max(self.keys.len());
        true
    }

    pub fn lookup(&self, key: u64) -> Option<Arc<str>> {
        self.keys.get(key).cloned()
    }

    /// CloseKey: forget the object, or remember the close for a few seconds if it was unknown.
    pub fn on_close(&mut self, key: u64, ts: i64, now: Instant) -> Option<Arc<str>> {
        let closed = self.keys.remove(key);
        match closed {
            Some(_) => self.closed += 1,
            None => self.tombstones.insert(key, ts, now),
        }
        closed
    }

    /// CloseKey logged under a process we are not following: evict if held, no tombstone.
    pub fn on_close_quiet(&mut self, key: u64) -> Option<Arc<str>> {
        let closed = self.keys.remove(key);
        if closed.is_some() {
            self.closed += 1;
        }
        closed
    }

    pub fn expire_tombstones(&mut self, now: Instant) {
        self.tombstones.expire(now);
    }

    /// Returns capacity that a burst grew and that is no longer needed (once a second).
    pub fn shrink_if_sparse(&mut self) {
        self.keys.shrink_if_sparse();
        self.tombstones.shrink_if_sparse();
    }

    pub fn evictions(&self) -> u64 {
        self.keys.evictions
    }

    pub fn sizes(&self) -> KeySizes {
        KeySizes {
            keys: self.keys.len(),
            peak_keys: self.peak,
            tombstones: self.tombstones.len(),
            interned: self.interner.len(),
            evictions: self.keys.evictions,
            added: self.added,
            closed: self.closed,
        }
    }

    /// Length, capacity and estimated bytes of every container of the table.
    pub fn containers(&self, out: &mut Vec<ContainerStat>) {
        self.keys.stats("reg.keys", "reg.keys.order", out);
        self.tombstones
            .stats("reg.tombstones", "reg.tombstones.order", out);
        self.interner.stats("reg.interner", out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn open_lookup_close() {
        let mut t = KeyTable::new(10);
        assert!(t.on_open(1, r"HKCU\Software\X", 10));
        assert_eq!(t.lookup(1).as_deref(), Some(r"HKCU\Software\X"));
        assert_eq!(
            t.on_close(1, 20, Instant::now()).as_deref(),
            Some(r"HKCU\Software\X")
        );
        assert!(t.lookup(1).is_none());
    }

    #[test]
    fn capped_oldest_first_and_bookkeeping_invariant() {
        let mut t = KeyTable::new(3);
        let now = Instant::now();
        for i in 1..=10u64 {
            t.on_open(i, &format!("HKLM\\K{i}"), i as i64);
            if i % 3 == 0 {
                t.on_close(i, 100, now);
            }
        }
        let s = t.sizes();
        assert!(s.keys <= 3);
        assert_eq!(s.added, 10);
        assert_eq!(s.added, s.closed + s.evictions + s.keys as u64, "{s:?}");
    }

    #[test]
    fn late_older_open_does_not_resurrect_a_closed_key() {
        let mut t = KeyTable::new(10);
        t.on_close(7, 100, Instant::now()); // Close first (unknown object): tombstone
        assert_eq!(t.sizes().tombstones, 1);
        assert!(
            !t.on_open(7, r"HKLM\Late", 50),
            "older Open must be rejected"
        );
        assert!(t.lookup(7).is_none());
        assert!(
            t.on_open(7, r"HKLM\Reused", 200),
            "a newer Open reuses the address legitimately"
        );
        assert_eq!(t.lookup(7).as_deref(), Some(r"HKLM\Reused"));
    }

    #[test]
    fn tombstones_expire() {
        let mut t = KeyTable::new(10);
        let now = Instant::now();
        t.on_close(7, 100, now);
        t.expire_tombstones(now + Duration::from_secs(11));
        assert_eq!(t.sizes().tombstones, 0);
        assert!(t.on_open(7, "x", 50));
    }

    #[test]
    fn equal_paths_are_interned_once() {
        let mut t = KeyTable::new(10);
        t.on_open(1, r"HKLM\Same", 1);
        t.on_open(2, r"HKLM\Same", 2);
        assert!(Arc::ptr_eq(&t.lookup(1).unwrap(), &t.lookup(2).unwrap()));
        assert_eq!(t.sizes().interned, 1);
    }
}
