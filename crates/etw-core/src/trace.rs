//! `LiveTrace`: a session plus its consumer thread, with an explicit, ordered shutdown.

use crate::consumer::{Consumer, CounterSnapshot, Counters, EventStream, Shared, Sink};
use crate::error::Result;
use crate::provider::Provider;
use crate::queue::{EventReceiver, event_queue};
use crate::session::{EtwStats, Session, SessionConfig};
use std::sync::Arc;
use std::time::Duration;

/// How long to wait for `ProcessTrace` to return after the session is stopped.
const CONSUMER_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
pub struct ShutdownReport {
    /// ETW-side counters from the final stop call; `None` if the session was already
    /// stopped elsewhere (e.g. by the panic hook).
    pub etw: Option<EtwStats>,
    pub counts: CounterSnapshot,
}

pub struct LiveTrace {
    session: Session,
    consumer: Option<Consumer>,
    counters: Arc<Counters>,
    shut_down: bool,
}

impl LiveTrace {
    /// Counting only: events are tallied per provider but not forwarded.
    pub fn start(cfg: &SessionConfig, providers: &[Provider]) -> Result<Self> {
        Self::start_inner(cfg, providers, None)
    }

    /// Counting plus a byte-budgeted queue of owned events for the decode side. The channel
    /// disconnects once `shutdown` has completed, which is the receiver's signal to finish.
    pub fn start_streaming(
        cfg: &SessionConfig,
        providers: &[Provider],
        stream: &EventStream,
    ) -> Result<(Self, EventReceiver)> {
        let (tx, rx) = event_queue(stream.budget_bytes);
        let trace = Self::start_inner(cfg, providers, Some(Sink::new(tx, stream)))?;
        Ok((trace, rx))
    }

    fn start_inner(
        cfg: &SessionConfig,
        providers: &[Provider],
        sink: Option<Sink>,
    ) -> Result<Self> {
        let session = Session::start(cfg, providers)?;
        let counters = Arc::new(Counters::default());
        let shared = Arc::new(Shared {
            counters: Arc::clone(&counters),
            sink,
        });
        // If this fails, `session` is dropped and therefore stopped.
        let consumer = Consumer::open(session.name(), &shared)?;
        // From here on only the consumer's context pointer keeps `Shared` (and so the channel
        // `Sender`) alive: it is freed in `Consumer::shutdown`, which disconnects the channel.
        drop(shared);
        Ok(Self {
            session,
            consumer: Some(consumer),
            counters,
            shut_down: false,
        })
    }

    /// `true` if the consumer stopped receiving events on its own, e.g. because another
    /// process stopped our session.
    pub fn is_finished(&self) -> bool {
        self.consumer.as_ref().is_some_and(Consumer::is_finished)
    }

    pub fn counts(&self) -> CounterSnapshot {
        self.counters.snapshot()
    }

    /// A shared handle to the live counters, for a thread that samples them (e.g. `--mem-log`).
    pub fn counters(&self) -> Arc<Counters> {
        Arc::clone(&self.counters)
    }

    /// Ordered shutdown, independent of field/drop order: stop the session, let
    /// `ProcessTrace` return, `CloseTrace`, join the thread, then free the callback context.
    /// Every step runs even if an earlier one fails; the first error is returned at the
    /// end. Idempotent.
    pub fn shutdown(&mut self) -> Result<ShutdownReport> {
        if self.shut_down {
            return Ok(ShutdownReport {
                etw: None,
                counts: self.counts(),
            });
        }
        self.shut_down = true;
        let stopped = self.session.stop();
        if let Some(mut c) = self.consumer.take() {
            c.shutdown(CONSUMER_GRACE);
        }
        Ok(ShutdownReport {
            etw: stopped?,
            counts: self.counts(),
        })
    }
}

impl Drop for LiveTrace {
    fn drop(&mut self) {
        // Only does work if `shutdown` was not called explicitly.
        if let Err(e) = self.shutdown() {
            tracing::error!(error = %e, "shutdown during drop failed");
        }
    }
}
