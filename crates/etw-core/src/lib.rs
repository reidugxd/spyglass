#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::undocumented_unsafe_blocks)]
//! Thin, generic ETW layer on top of `windows-rs`: controller (sessions), consumer
//! (real-time event delivery) and the RAII types that guarantee cleanup.
//!
//! This crate must not depend on anything from `tracer-*`.

pub mod console;
pub mod consumer;
pub mod elevation;
pub mod error;
pub mod handles;
pub mod provider;
pub mod queue;
pub mod record;
pub mod regread;
pub mod session;
pub mod tdh;
pub mod time;
pub mod trace;
pub mod winutil;

pub use error::{Error, Result};
pub use windows::core::GUID;
