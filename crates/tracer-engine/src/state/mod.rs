//! Correlation state: what the engine remembers between events.

pub mod file;
pub mod process;

use crate::model::Event;
use crate::normalize::file::finish_create;
use etw_core::winutil::DosDevices;
use file::{DEFAULT_CAP, FileTable, PENDING_TIMEOUT, PendingCreates, TableSizes};
use process::ProcessTable;
use std::time::Instant;

pub struct FileState {
    pub table: FileTable,
    pub pending: PendingCreates,
}

pub struct State {
    pub processes: ProcessTable,
    pub dos: DosDevices,
    pub files: FileState,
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
            queue: Vec::new(),
        }
    }

    /// Periodic housekeeping: expire tombstones and flush creates that never got their
    /// OperationEnd (emitted with `status: null`).
    pub fn maintain(&mut self, now: Instant) {
        self.files.table.expire_tombstones(now);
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

    pub fn sizes(&self) -> TableSizes {
        TableSizes {
            pending: self.files.pending.len(),
            ..self.files.table.sizes()
        }
    }
}
