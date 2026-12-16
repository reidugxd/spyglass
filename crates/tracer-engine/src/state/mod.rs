//! Correlation state: what the engine remembers between events.

pub mod capped;
pub mod file;
pub mod net;
pub mod process;
pub mod registry;

pub use capped::ContainerStat;

use crate::model::Event;
use crate::normalize::file::finish_create;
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
