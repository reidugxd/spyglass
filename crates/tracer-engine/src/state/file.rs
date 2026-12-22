//! File correlation state.
//!
//! Kernel-File events refer to files by `FileObject` (a kernel pointer) and `FileKey`; only
//! `Create` and `NameCreate` carry a name. This module keeps:
//!
//! * `FileTable`: `FileObject -> path` and `FileKey -> path`, both capped, with interned paths
//!   (one `Arc<str>` shared by every FileObject that points at the same file);
//! * tombstones: a `Close` for an object we never saw created is remembered for a few seconds,
//!   so a *older* `Create` that real-time ETW delivers late (different per-CPU buffers) cannot
//!   resurrect an entry that was already closed;
//! * `PendingCreates`: `Create` events held by `Irp` until their `OperationEnd` brings the
//!   NTSTATUS.

use super::capped::{
    Capped, ContainerStat, Interner, Tombstones, deque_bytes, hash_bytes, shrink_deque, shrink_map,
};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default entry cap of the `FileObject` map (and of the registry key map).
pub const DEFAULT_CAP: usize = 50_000;
/// Entry cap of the `FileKey -> path` map. The map is only a fallback for objects we never saw opened:
/// in the M5.1 measurements (soak, builds, bursts) it resolved 0.02-1.6 % of the lookups and none of
/// the 3,207 hits was 16k inserts old or older, while a 50k cap held up to about 8 MB.
pub const KEY_CAP: usize = 16_384;
/// A pending create without its OperationEnd is emitted with `status: null` after this long.
pub const PENDING_TIMEOUT: Duration = Duration::from_secs(5);
const PENDING_CAP: usize = 10_000;

// ---------------------------------------------------------------- file table

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableSizes {
    pub objects: usize,
    pub peak_objects: usize,
    pub keys: usize,
    pub tombstones: usize,
    pub pending: usize,
    pub interned: usize,
    pub evictions: u64,
    /// FileObjects added / closed (known at Close) / dropped after a failed create.
    /// Invariant: `added == closed + forgotten + evictions_of_objects + objects`.
    pub added: u64,
    pub closed: u64,
    pub forgotten: u64,
    pub key_stats: KeyStats,
}

/// How the `FileKey -> path` fallback behaves (M5.1 measurement; printed by `--stats`).
///
/// `Create` (12) carries no `FileKey`, so a key can only be learned from a later event that has both
/// a resolvable `FileObject` and a `FileKey` (Read/Write/path operations) or from `NameCreate` (10).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyStats {
    /// Path lookups (Read, Write, DeletePath, RenamePath, SetLinkPath).
    pub lookups: u64,
    /// Resolved through the `FileObject` map.
    pub by_object: u64,
    /// Resolved only through the `FileKey` map (the object was unknown): the fallback.
    pub by_key: u64,
    /// Neither map knew the file, although the event carried a `FileKey`.
    pub unresolved_with_key: u64,
    /// The event carried no `FileKey` and the object was unknown.
    pub unresolved_no_key: u64,
    /// `by_key` split by how old the key was, in inserts into the key map since it was inserted:
    /// under 1k, under 4k, under 16k, 16k or more. A cap of N keys serves exactly the hits younger than N.
    pub fallback_age: [u64; 4],
    pub inserts_name_create: u64,
    pub inserts_learn: u64,
    pub inserts_rename: u64,
    /// `NameDelete` events that removed a key / that found none.
    pub name_delete_hit: u64,
    pub name_delete_miss: u64,
}

fn age_bucket(age: u64) -> usize {
    match age {
        0..1_000 => 0,
        1_000..4_000 => 1,
        4_000..16_000 => 2,
        _ => 3,
    }
}

/// What is known about an open FileObject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFile {
    pub path: Arc<str>,
    /// Opened with FILE_DELETE_ON_CLOSE: the file is deleted when this object is closed.
    pub delete_on_close: bool,
}

#[derive(Debug)]
pub struct FileTable {
    objects: Capped<OpenFile>,
    keys: Capped<Arc<str>>,
    tombstones: Tombstones,
    interner: Interner,
    peak_objects: usize,
    added: u64,
    closed: u64,
    forgotten: u64,
    /// Counted inside `lookup(&self)`, hence the `Cell` (the table lives on the decode thread only).
    key_stats: Cell<KeyStats>,
}

impl FileTable {
    pub fn new(cap: usize) -> Self {
        Self {
            objects: Capped::new(cap),
            keys: Capped::new(cap.min(KEY_CAP)),
            tombstones: Tombstones::default(),
            interner: Interner::new(cap),
            peak_objects: 0,
            added: 0,
            closed: 0,
            forgotten: 0,
            key_stats: Cell::new(KeyStats::default()),
        }
    }

    fn count_key(&self, f: impl FnOnce(&mut KeyStats)) {
        let mut s = self.key_stats.get();
        f(&mut s);
        self.key_stats.set(s);
    }

    /// Records `object -> path`. Returns `false` (and records nothing) if a `Close` with a
    /// newer timestamp for this object was already seen: the Create arrived out of order.
    pub fn on_create(&mut self, object: u64, path: &str, ts: i64) -> bool {
        if self.tombstones.is_stale(object, ts) {
            return false;
        }
        self.tombstones.clear(object);
        let path = self.interner.intern(path);
        if self.objects.get(object).is_none() {
            self.added += 1;
        }
        self.objects.insert(
            object,
            OpenFile {
                path,
                delete_on_close: false,
            },
        );
        self.peak_objects = self.peak_objects.max(self.objects.len());
        true
    }

    /// Whether the object is known, without counting it as a lookup.
    pub fn knows(&self, object: u64) -> bool {
        self.objects.get(object).is_some()
    }

    /// `FileObject` first, then `FileKey` (a file opened before tracing started may still be
    /// known by key through NameCreate or an earlier resolved operation).
    pub fn lookup(&self, object: u64, key: Option<u64>) -> Option<Arc<str>> {
        if let Some(o) = self.objects.get(object) {
            self.count_key(|s| {
                s.lookups += 1;
                s.by_object += 1;
            });
            return Some(Arc::clone(&o.path));
        }
        let Some(k) = key else {
            self.count_key(|s| {
                s.lookups += 1;
                s.unresolved_no_key += 1;
            });
            return None;
        };
        match self.keys.get(k) {
            Some(p) => {
                let bucket = age_bucket(self.keys.age(k).unwrap_or(0));
                self.count_key(|s| {
                    s.lookups += 1;
                    s.by_key += 1;
                    s.fallback_age[bucket] += 1;
                });
                Some(Arc::clone(p))
            }
            None => {
                self.count_key(|s| {
                    s.lookups += 1;
                    s.unresolved_with_key += 1;
                });
                None
            }
        }
    }

    /// Remembers that `key` names `path`.
    pub fn learn_key(&mut self, key: u64, path: &Arc<str>) {
        if self.keys.get(key).is_none_or(|p| !Arc::ptr_eq(p, path)) {
            self.keys.insert(key, Arc::clone(path));
            self.count_key(|s| s.inserts_learn += 1);
        }
    }

    /// The object was opened with FILE_DELETE_ON_CLOSE.
    pub fn mark_delete_on_close(&mut self, object: u64) {
        if let Some((o, _)) = self.objects.map.get_mut(&object) {
            o.delete_on_close = true;
        }
    }

    pub fn name_created(&mut self, key: u64, path: &str) {
        let p = self.interner.intern(path);
        self.keys.insert(key, p);
        self.count_key(|s| s.inserts_name_create += 1);
    }

    pub fn name_deleted(&mut self, key: u64) {
        let hit = self.keys.remove(key).is_some();
        self.count_key(|s| {
            if hit {
                s.name_delete_hit += 1;
            } else {
                s.name_delete_miss += 1;
            }
        });
    }

    /// A rename keeps the FileObject; only the path changes.
    pub fn set_object_path(&mut self, object: u64, key: Option<u64>, path: &str) {
        let p = self.interner.intern(path);
        if let Some(open) = self.objects.get(object).cloned() {
            self.objects.insert(
                object,
                OpenFile {
                    path: Arc::clone(&p),
                    ..open
                },
            );
        }
        if let Some(k) = key {
            self.keys.insert(k, p);
            self.count_key(|s| s.inserts_rename += 1);
        }
    }

    /// `Close`: forget the object. If it was unknown, remember the close for a while so that a
    /// late-arriving older `Create` cannot add it back.
    /// Returns what was known about the closed object, if anything.
    pub fn on_close(&mut self, object: u64, ts: i64, now: Instant) -> Option<OpenFile> {
        let closed = self.objects.remove(object);
        if closed.is_some() {
            self.closed += 1;
        }
        if closed.is_none() {
            self.tombstones.insert(object, ts, now);
        }
        closed
    }

    /// A Close logged under a process we are not following (System, the cache manager): evict the
    /// entry if we hold it, but leave no tombstone (it would only churn the bounded tombstone set
    /// with objects of processes we ignore).
    pub fn on_close_quiet(&mut self, object: u64) -> Option<OpenFile> {
        let closed = self.objects.remove(object);
        if closed.is_some() {
            self.closed += 1;
        }
        closed
    }

    /// A failed create has no matching Close; drop its entry right away.
    pub fn forget_object(&mut self, object: u64) {
        if self.objects.remove(object).is_some() {
            self.forgotten += 1;
        }
    }

    pub fn expire_tombstones(&mut self, now: Instant) {
        self.tombstones.expire(now);
    }

    /// Returns capacity that a burst grew and that is no longer needed (once a second).
    pub fn shrink_if_sparse(&mut self) {
        self.objects.shrink_if_sparse();
        self.keys.shrink_if_sparse();
        self.tombstones.shrink_if_sparse();
    }

    /// Evictions of the object map alone (for the bookkeeping invariant).
    pub fn object_evictions(&self) -> u64 {
        self.objects.evictions
    }

    pub fn sizes(&self) -> TableSizes {
        TableSizes {
            objects: self.objects.len(),
            peak_objects: self.peak_objects,
            keys: self.keys.len(),
            tombstones: self.tombstones.len(),
            pending: 0,
            interned: self.interner.len(),
            evictions: self.objects.evictions + self.keys.evictions,
            added: self.added,
            closed: self.closed,
            forgotten: self.forgotten,
            key_stats: self.key_stats.get(),
        }
    }

    /// Length, capacity and estimated bytes of every container of the table.
    pub fn containers(&self, out: &mut Vec<ContainerStat>) {
        self.objects
            .stats("file.objects", "file.objects.order", out);
        self.keys.stats("file.keys", "file.keys.order", out);
        self.tombstones
            .stats("file.tombstones", "file.tombstones.order", out);
        self.interner.stats("file.interner", out);
    }
}

// ---------------------------------------------------------------- pending creates

/// A `Create` waiting for its `OperationEnd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCreate {
    pub ts: i64,
    pub pid: u32,
    pub tid: u32,
    pub object: u64,
    /// DOS path of the file name carried by the Create event.
    pub path: Option<String>,
    pub options: u64,
    pub attributes: u64,
    pub share_access: u64,
    /// A `CreateNewFile` event was seen for the same Irp.
    pub new_file: bool,
    pub delete_on_close: bool,
    /// The opener's call stack; the create is reported later, on another event.
    pub stack: Option<Box<[u64]>>,
}

#[derive(Debug, Default)]
pub struct PendingCreates {
    map: HashMap<u64, (PendingCreate, Instant)>,
    order: VecDeque<(u64, Instant)>,
}

impl PendingCreates {
    /// The map and its time-ordered queue (stale entries stay in the queue until popped).
    pub fn stats(&self, out: &mut Vec<ContainerStat>) {
        // The path of each pending create is a `String` of its own.
        let strings: usize = self
            .map
            .values()
            .map(|(p, _)| p.path.as_ref().map_or(0, String::capacity))
            .sum();
        out.push(ContainerStat {
            name: "file.pending",
            len: self.map.len(),
            cap: self.map.capacity(),
            est_bytes: hash_bytes(
                self.map.capacity(),
                size_of::<(u64, (PendingCreate, Instant))>(),
            ) + strings,
        });
        out.push(ContainerStat {
            name: "file.pending.order",
            len: self.order.len(),
            cap: self.order.capacity(),
            est_bytes: deque_bytes::<(u64, Instant)>(self.order.capacity()),
        });
    }

    pub fn contains(&self, irp: u64) -> bool {
        self.map.contains_key(&irp)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn get(&self, irp: u64) -> Option<&PendingCreate> {
        self.map.get(&irp).map(|(p, _)| p)
    }

    pub fn get_mut(&mut self, irp: u64) -> Option<&mut PendingCreate> {
        self.map.get_mut(&irp).map(|(p, _)| p)
    }

    /// Inserts; returns whatever pending create this Irp replaced (its End never came).
    pub fn insert(&mut self, irp: u64, pc: PendingCreate, now: Instant) -> Option<PendingCreate> {
        let old = self.map.insert(irp, (pc, now)).map(|(p, _)| p);
        self.order.push_back((irp, now));
        // Creates that were completed (`take`) leave their queue entry behind, and a live entry at
        // the front keeps the stale ones behind it from being popped until it expires: bound the
        // queue by the live creates, not by the create rate over the timeout.
        if self.order.len() > 2 * self.map.len() + 1024 {
            let map = &self.map;
            self.order
                .retain(|(i, at)| map.get(i).is_some_and(|(_, t)| t == at));
        }
        old
    }

    /// Returns capacity that a burst grew and that is no longer needed.
    pub fn shrink_if_sparse(&mut self) {
        shrink_map(&mut self.map);
        shrink_deque(&mut self.order);
    }

    pub fn take(&mut self, irp: u64) -> Option<PendingCreate> {
        self.map.remove(&irp).map(|(p, _)| p)
    }

    /// Removes and returns creates older than `timeout`, plus the oldest ones beyond the cap.
    pub fn drain_expired(&mut self, now: Instant, timeout: Duration) -> Vec<PendingCreate> {
        let mut out = Vec::new();
        while let Some(&(irp, at)) = self.order.front() {
            let live = self.map.get(&irp).is_some_and(|(_, t)| *t == at);
            let expired = now.saturating_duration_since(at) >= timeout;
            let over_cap = self.map.len() > PENDING_CAP;
            if live && !expired && !over_cap {
                break;
            }
            self.order.pop_front();
            if live && let Some((p, _)) = self.map.remove(&irp) {
                out.push(p);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
