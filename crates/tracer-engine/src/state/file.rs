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

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default entry cap of each of the two maps.
pub const DEFAULT_CAP: usize = 50_000;
const TOMBSTONE_TTL: Duration = Duration::from_secs(10);
const TOMBSTONE_CAP: usize = 10_000;
/// A pending create without its OperationEnd is emitted with `status: null` after this long.
pub const PENDING_TIMEOUT: Duration = Duration::from_secs(5);
const PENDING_CAP: usize = 10_000;

// ---------------------------------------------------------------- interner

/// Shares one allocation between equal paths. Strings nobody else references are swept.
#[derive(Debug, Default)]
struct Interner {
    set: HashSet<Arc<str>>,
    since_sweep: usize,
    sweep_every: usize,
}

impl Interner {
    fn new(sweep_every: usize) -> Self {
        Self {
            sweep_every: sweep_every.max(64),
            ..Self::default()
        }
    }

    fn intern(&mut self, s: &str) -> Arc<str> {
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

    fn len(&self) -> usize {
        self.set.len()
    }
}

// ---------------------------------------------------------------- capped map

/// Map that evicts its oldest-inserted entry once `cap` is exceeded.
#[derive(Debug)]
struct Capped<V> {
    map: HashMap<u64, (V, u64)>,
    order: VecDeque<(u64, u64)>,
    seq: u64,
    cap: usize,
    evictions: u64,
}

impl<V> Capped<V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            seq: 0,
            cap: cap.max(1),
            evictions: 0,
        }
    }

    fn insert(&mut self, key: u64, v: V) {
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

    fn evict_one(&mut self) {
        while let Some((k, s)) = self.order.pop_front() {
            if self.map.get(&k).is_some_and(|(_, cur)| *cur == s) {
                self.map.remove(&k);
                self.evictions += 1;
                return;
            }
        }
    }

    fn get(&self, key: u64) -> Option<&V> {
        self.map.get(&key).map(|(v, _)| v)
    }

    fn remove(&mut self, key: u64) -> Option<V> {
        self.map.remove(&key).map(|(v, _)| v)
    }

    fn len(&self) -> usize {
        self.map.len()
    }
}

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
    /// `FileObject -> (close timestamp, when it was recorded)`.
    tombstones: HashMap<u64, (i64, Instant)>,
    tomb_order: VecDeque<(u64, Instant)>,
    interner: Interner,
    peak_objects: usize,
    added: u64,
    closed: u64,
    forgotten: u64,
}

impl FileTable {
    pub fn new(cap: usize) -> Self {
        Self {
            objects: Capped::new(cap),
            keys: Capped::new(cap),
            tombstones: HashMap::new(),
            tomb_order: VecDeque::new(),
            interner: Interner::new(cap),
            peak_objects: 0,
            added: 0,
            closed: 0,
            forgotten: 0,
        }
    }

    /// Records `object -> path`. Returns `false` (and records nothing) if a `Close` with a
    /// newer timestamp for this object was already seen: the Create arrived out of order.
    pub fn on_create(&mut self, object: u64, path: &str, ts: i64) -> bool {
        if self
            .tombstones
            .get(&object)
            .is_some_and(|&(close_ts, _)| ts < close_ts)
        {
            return false;
        }
        self.tombstones.remove(&object);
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

    /// `FileObject` first, then `FileKey` (a file opened before tracing started may still be
    /// known by key through NameCreate or an earlier resolved operation).
    pub fn lookup(&self, object: u64, key: Option<u64>) -> Option<Arc<str>> {
        self.objects
            .get(object)
            .map(|o| &o.path)
            .or_else(|| key.and_then(|k| self.keys.get(k)))
            .cloned()
    }

    /// Remembers that `key` names `path`.
    pub fn learn_key(&mut self, key: u64, path: &Arc<str>) {
        if self.keys.get(key).is_none_or(|p| !Arc::ptr_eq(p, path)) {
            self.keys.insert(key, Arc::clone(path));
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
    }

    pub fn name_deleted(&mut self, key: u64) {
        self.keys.remove(key);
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
            self.tombstones.insert(object, (ts, now));
            self.tomb_order.push_back((object, now));
            while self.tombstones.len() > TOMBSTONE_CAP {
                if let Some((k, _)) = self.tomb_order.pop_front() {
                    self.tombstones.remove(&k);
                } else {
                    break;
                }
            }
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
        while let Some(&(k, at)) = self.tomb_order.front() {
            if now.saturating_duration_since(at) <= TOMBSTONE_TTL {
                break;
            }
            self.tomb_order.pop_front();
            // Remove only if the map still holds THIS tombstone (a newer Close replaced it otherwise).
            if self.tombstones.get(&k).is_some_and(|&(_, rec)| rec == at) {
                self.tombstones.remove(&k);
            }
        }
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
        }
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
}

#[derive(Debug, Default)]
pub struct PendingCreates {
    map: HashMap<u64, (PendingCreate, Instant)>,
    order: VecDeque<(u64, Instant)>,
}

impl PendingCreates {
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
        old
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
