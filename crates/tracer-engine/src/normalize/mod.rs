//! One module per provider: raw decoded properties -> `model::Event`.

pub mod file;
pub mod process;

use crate::model::Event;
use crate::state::State;
use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS};
use etw_core::record::OwnedEvent;
use etw_core::tdh::Decoded;
use std::time::Instant;

/// Dispatches by provider. Returns `None` for events that only update state (e.g. rundown) or
/// that no normalizer handles yet.
pub fn normalize(ev: &OwnedEvent, d: &Decoded, st: &mut State, now: Instant) -> Option<Event> {
    if ev.provider() == KERNEL_PROCESS.guid {
        process::normalize(ev, d, st, now)
    } else if ev.provider() == KERNEL_FILE.guid {
        file::normalize(ev, d, st, now)
    } else {
        None
    }
}
