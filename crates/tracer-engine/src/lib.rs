//! Normalization, correlation and filtering on top of `etw-core`.
//!
//! Flow: `OwnedEvent` -> TDH decode -> `normalize` (+ `state`) -> `filter` -> sink.

pub mod alerts;
pub mod attribution;
pub mod consent;
pub mod filter;
pub mod model;
pub mod normalize;
pub mod pipeline;
pub mod rules;
pub mod state;
