//! Correlation state: what the engine remembers between events.

pub mod capped;
pub mod file;
pub mod modules;
pub mod net;
pub mod process;
pub mod registry;

pub use capped::ContainerStat;

use crate::model::Event;
use crate::normalize::file::finish_create;
use crate::normalize::registry::map_path;
use etw_core::handles::{ObjectKind, OpenObject};
use etw_core::winutil::DosDevices;
use file::{DEFAULT_CAP, FileTable, PENDING_TIMEOUT, PendingCreates, TableSizes};
use process::ProcessTable;
use registry::{KeySizes, KeyTable};
use std::time::Instant;

pub struct FileState {
    pub table: FileTable,
    pub pending: PendingCreates,
}

pub struct State {
    pub processes: ProcessTable,
    pub dos: DosDevices,
    pub files: FileState,
    pub registry: KeyTable,
    pub net: net::NetState,
    /// Loaded modules per process, to name stack frames (only fed when stacks are on).
    pub modules: modules::Modules,
    /// The handle snapshot, waiting for the first event at least as new as it.
    seed: Option<(i64, Vec<OpenObject>)>,
    /// SID of the user running spyglass: its hive is shown as `HKCU`.
    pub user_sid: Option<String>,
    /// Decode registry value data (`--reg-data`); off by default because traces can leak secrets.
    pub reg_data: bool,
    /// Events produced as a side effect of handling another event (a replaced or timed-out
    /// pending create). The worker drains it after every event.
    pub queue: Vec<Event>,
}

impl State {
    pub fn new(dos: DosDevices) -> Self {
        Self::with_file_cap(dos, DEFAULT_CAP)
    }

    pub fn with_file_cap(dos: DosDevices, cap: usize) -> Self {
        Self {
            processes: ProcessTable::default(),
            dos,
            files: FileState {
                table: FileTable::new(cap),
                pending: PendingCreates::default(),
            },
            registry: KeyTable::new(cap),
            net: net::NetState::default(),
            modules: modules::Modules::default(),
            seed: None,
            user_sid: None,
            reg_data: false,
            queue: Vec::new(),
        }
    }

    /// Periodic housekeeping: expire tombstones and flush creates that never got their
    /// OperationEnd (emitted with `status: null`).
    pub fn maintain(&mut self, now: Instant) {
        self.files.table.expire_tombstones(now);
        self.registry.expire_tombstones(now);
        self.files.table.shrink_if_sparse();
        self.files.pending.shrink_if_sparse();
        self.registry.shrink_if_sparse();
        for pc in self.files.pending.drain_expired(now, PENDING_TIMEOUT) {
            let e = finish_create(self, pc, None, None, None);
            self.queue.push(e);
        }
    }

    /// End of input: every still-pending create is emitted with `status: null`.
    pub fn flush_pending(&mut self, now: Instant) {
        for pc in self
            .files
            .pending
            .drain_expired(now + PENDING_TIMEOUT, PENDING_TIMEOUT)
        {
            let e = finish_create(self, pc, None, None, None);
            self.queue.push(e);
        }
    }

    /// Names for keys and files that were already open (NT names, from the handle snapshot taken at
    /// `taken` (FILETIME)). They take effect at the first event stamped `taken` or later: an older
    /// one, still queued, may be about an object that has since closed and left its address to
    /// another, so it stays unresolved.
    pub fn seed_open_objects(&mut self, objects: Vec<OpenObject>, taken: i64) {
        self.seed = Some((taken, objects));
    }

    /// Called with each event's time before it is normalized. What live events already named wins.
    pub fn apply_seed(&mut self, ts: i64) {
        if self.seed.as_ref().is_none_or(|(taken, _)| ts < *taken) {
            return;
        }
        let Some((taken, objects)) = self.seed.take() else {
            return;
        };
        for o in objects {
            match o.kind {
                ObjectKind::Key if self.registry.lookup(o.object).is_none() => {
                    let path = map_path(&o.name, self.user_sid.as_deref());
                    self.registry.on_open(o.object, &path, taken);
                }
                ObjectKind::File if self.files.table.lookup(o.object, None).is_none() => {
                    let path = self.dos.to_dos_path(&o.name);
                    self.files.table.on_create(o.object, &path, taken);
                }
                _ => {}
            }
        }
    }

    pub fn with_user_sid(mut self, sid: impl Into<String>) -> Self {
        self.user_sid = Some(sid.into());
        self
    }

    pub fn with_reg_data(mut self, on: bool) -> Self {
        self.reg_data = on;
        self
    }

    pub fn key_sizes(&self) -> KeySizes {
        self.registry.sizes()
    }

    pub fn sizes(&self) -> TableSizes {
        TableSizes {
            pending: self.files.pending.len(),
            ..self.files.table.sizes()
        }
    }

    /// Length, capacity and estimated heap bytes of every container the engine keeps between
    /// events (for `--stats` and `--mem-log`). Not free (it walks the interners): once a second.
    pub fn containers(&self) -> Vec<ContainerStat> {
        let mut v = Vec::with_capacity(20);
        self.processes.stats(&mut v);
        self.files.table.containers(&mut v);
        self.files.pending.stats(&mut v);
        self.registry.containers(&mut v);
        v.push(ContainerStat {
            name: "state.queue",
            len: self.queue.len(),
            cap: self.queue.capacity(),
            est_bytes: capped::deque_bytes::<Event>(self.queue.capacity()),
        });
        v
    }
}

#[cfg(test)]
mod seed_tests {
    use super::*;

    #[test]
    fn handles_open_before_the_trace_are_named_like_live_ones() {
        let dos =
            DosDevices::from_pairs(vec![(r"\Device\HarddiskVolume3".into(), "C:".into())], None);
        let mut s = State::new(dos).with_user_sid("S-1-5-21-1");
        let object = |object, kind, name: &str| OpenObject {
            pid: 7,
            object,
            kind,
            name: name.into(),
        };
        s.seed_open_objects(
            vec![
                object(1, ObjectKind::Key, r"\REGISTRY\USER\S-1-5-21-1\Software\X"),
                object(2, ObjectKind::File, r"\Device\HarddiskVolume3\t\a.log"),
            ],
            100,
        );
        // Older than the snapshot: the address may have belonged to something else then.
        s.apply_seed(50);
        assert_eq!(s.files.table.lookup(2, None), None);
        // A name from a live event is not overwritten.
        s.registry.on_open(1, r"HKCU\Live", 60);
        s.apply_seed(150);
        assert_eq!(s.registry.lookup(1).as_deref(), Some(r"HKCU\Live"));
        assert_eq!(
            s.files.table.lookup(2, None).as_deref(),
            Some(r"C:\t\a.log")
        );
        // Kinds do not leak into each other's table.
        assert_eq!(s.registry.lookup(2), None);
    }
}
