//! The view layer shared by the terminal UI (M6) and the desktop GUI (M7). It owns everything that
//! is not drawing: a byte-budgeted event store, live filters, aggregates, pause/scroll state and the
//! styling decisions as data. Renderers read [`Snapshot`]s at a fixed rate and never touch ETW.
#![forbid(unsafe_code)]

pub mod aggregate;
pub mod digest;
pub mod filter;
pub mod heat;
pub mod insights;
pub mod packed;
pub mod privacy;
pub mod rules;
pub mod sink;
pub mod state;
pub mod status;
pub mod store;
pub mod style;

pub use filter::{KindSet, ViewFilter};
pub use sink::{Notify, Shared, ViewSink, edit_filter_async, lock, shared};
pub use state::{
    AggJob, ExportJob, FilterJob, Label, Row, RowData, Snapshot, ViewConfig, ViewState, ViewStats,
};
pub use status::Status;
