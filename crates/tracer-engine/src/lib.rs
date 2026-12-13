//! Normalization, correlation and filtering on top of `etw-core`.
//!
//! Flow: `OwnedEvent` -> TDH decode -> `normalize` (+ `state`) -> `filter` -> sink.

pub mod attribution;
pub mod filter;
pub mod model;
pub mod normalize;
pub mod pipeline;
pub mod state;
