//! Bridge from the decode thread to a renderer: events are batched locally and moved into the
//! shared [`ViewState`] under one short lock, so the decode thread takes the lock a few dozen times
//! a second, not once per event.

use crate::state::ViewState;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tracer_engine::model::Event;
use tracer_engine::pipeline::{Output, Sink};

pub type Shared = Arc<Mutex<ViewState>>;

pub fn shared(state: ViewState) -> Shared {
    Arc::new(Mutex::new(state))
}

/// Locks the state; a poisoned lock (a panic elsewhere) still yields the data.
pub fn lock(s: &Shared) -> MutexGuard<'_, ViewState> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Applies a filter edit without blocking the caller or the decode thread: the lock is held only
/// to start the edit, for the short catch-up that swaps the new index in, and to merge the side
/// panel counts. `on_ready` runs (on the worker thread) after each of the two visible changes, so a
/// renderer can ask for a repaint. Edits made while one is running supersede it.
pub fn edit_filter_async(
    shared: &Shared,
    f: impl FnOnce(&mut crate::ViewFilter),
    on_ready: impl Fn() + Send + 'static,
) {
    let Some(job) = lock(shared).begin_filter_edit(f) else {
        return;
    };
    let shared = shared.clone();
    std::thread::spawn(move || {
        let Some(built) = job.run() else { return };
        let agg_job = lock(&shared).finish_filter_edit(&job, built);
        on_ready();
        if let Some(a) = agg_job
            && let Some(agg) = a.run()
        {
            lock(&shared).finish_agg(&a, agg);
            on_ready();
        }
    });
}

const BATCH_EVENTS: usize = 512;
const BATCH_AGE: Duration = Duration::from_millis(25);

/// Called after a batch of events was pushed (on the decode thread; keep it cheap).
pub type Notify = Arc<dyn Fn() + Send + Sync>;

pub struct ViewSink {
    shared: Shared,
    batch: Vec<Event>,
    since: Instant,
    notify: Option<Notify>,
}

impl ViewSink {
    pub fn new(shared: Shared) -> Self {
        ViewSink {
            shared,
            batch: Vec::with_capacity(BATCH_EVENTS),
            since: Instant::now(),
            notify: None,
        }
    }

    /// Like [`ViewSink::new`], and `notify` runs after every batch that reached the state, so a
    /// renderer can repaint on new data instead of polling.
    pub fn with_notify(shared: Shared, notify: Notify) -> Self {
        ViewSink {
            notify: Some(notify),
            ..Self::new(shared)
        }
    }

    fn flush(&mut self) {
        if !self.batch.is_empty() {
            lock(&self.shared).push_batch(self.batch.drain(..));
            if let Some(n) = &self.notify {
                n();
            }
        }
        self.since = Instant::now();
    }
}

impl Sink for ViewSink {
    fn emit(&mut self, out: Output) {
        if let Output::Event(e) = out {
            self.batch.push(e);
            if self.batch.len() >= BATCH_EVENTS || self.since.elapsed() >= BATCH_AGE {
                self.flush();
            }
        }
    }

    fn idle(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ViewConfig;
    use crate::style::tests::ev;
    use tracer_engine::model::{Kind, Op};

    #[test]
    fn idle_flushes_the_batch_into_the_shared_state() {
        let s = shared(ViewState::new(ViewConfig::default()));
        let mut sink = ViewSink::new(s.clone());
        sink.emit(Output::Event(ev(Kind::File, Op::Read, "C:\\a", None)));
        sink.idle();
        assert_eq!(lock(&s).snapshot(5).rows.len(), 1);
    }
}
