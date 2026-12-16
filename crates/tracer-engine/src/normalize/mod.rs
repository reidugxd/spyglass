//! One module per provider: raw decoded properties -> `model::Event`.

pub mod file;
pub mod network;
pub mod process;
pub mod registry;
pub mod status;

use crate::model::Event;
use crate::state::State;
use etw_core::provider::{
    DNS_CLIENT, KERNEL_FILE, KERNEL_NETWORK, KERNEL_PROCESS, KERNEL_REGISTRY,
};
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
    } else if ev.provider() == KERNEL_REGISTRY.guid {
        registry::normalize(ev, d, st, now)
    } else if ev.provider() == KERNEL_NETWORK.guid || ev.provider() == DNS_CLIENT.guid {
        network::normalize(ev, d, st, now)
    } else {
        None
    }
}
