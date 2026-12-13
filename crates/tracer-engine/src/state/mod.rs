//! Correlation state: what the engine remembers between events.

pub mod process;

use etw_core::winutil::DosDevices;
use process::ProcessTable;

pub struct State {
    pub processes: ProcessTable,
    pub dos: DosDevices,
}

impl State {
    pub fn new(dos: DosDevices) -> Self {
        Self {
            processes: ProcessTable::default(),
            dos,
        }
    }
}
