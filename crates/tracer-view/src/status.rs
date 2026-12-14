//! Capture health shown in a status bar. The front end fills it once a second from the ETW
//! counters; the view layer only carries it.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// Session name (`Spyglass-Trace`) or a short state word.
    pub session: String,
    /// Events dropped by our queue (byte budget exceeded).
    pub drops: u64,
    /// Events ETW itself lost (`EventsLost`).
    pub etw_lost: u64,
    pub queue_bytes: usize,
    pub queue_budget: usize,
    /// Working set of this process in MB.
    pub ram_mb: f64,
}
