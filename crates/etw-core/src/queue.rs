//! The queue between the ETW callback thread and the decode thread.
//!
//! ETW delivers events in bursts (per-CPU buffers are merged in timestamp order), so the queue
//! must absorb a burst far larger than the steady rate, while memory stays small when there is no
//! burst. A bounded crossbeam channel allocates every slot up front (a 1 M-slot one cost ~100 MB
//! of RAM in the M3 measurement); this queue is an UNBOUNDED channel plus a BYTE budget: the
//! callback adds the size of each copied event to an atomic counter before sending, the receiver
//! subtracts it, and an event that would push the in-flight bytes over the budget is dropped and
//! counted by the caller. Nothing is allocated for the queue itself except what is in flight.

use crate::record::OwnedEvent;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub use crossbeam_channel::RecvTimeoutError;

/// Default budget: 32 MB of copied events in flight (about 100k typical events; `--channel-capacity <MB>` raises it).
pub const DEFAULT_BUDGET_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug)]
struct Budget {
    limit: usize,
    inflight: AtomicUsize,
    peak: AtomicUsize,
}

/// Why an event was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendFailure {
    /// The byte budget is exhausted: the event is dropped (never blocks).
    OverBudget,
    /// The receiver is gone.
    Disconnected,
}

pub struct EventSender {
    tx: Sender<OwnedEvent>,
    budget: Arc<Budget>,
}

pub struct EventReceiver {
    rx: Receiver<OwnedEvent>,
    budget: Arc<Budget>,
}

/// Creates a queue with a budget of `limit_bytes` of in-flight events.
pub fn event_queue(limit_bytes: usize) -> (EventSender, EventReceiver) {
    let (tx, rx) = unbounded();
    let budget = Arc::new(Budget {
        limit: limit_bytes,
        inflight: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
    });
    (
        EventSender {
            tx,
            budget: Arc::clone(&budget),
        },
        EventReceiver { rx, budget },
    )
}

impl EventSender {
    /// Never blocks: queues the event or reports why it was not.
    #[inline]
    pub fn try_send(&self, ev: OwnedEvent) -> Result<(), SendFailure> {
        self.try_send_with(ev.user_data.len(), || ev)
    }

    /// Reserves the budget for an event of `payload_len` bytes BEFORE building it, so an event that
    /// does not fit costs no allocation (`make` is not called): under overload the callback would
    /// otherwise malloc and free every dropped event. `make` must produce the event whose payload is
    /// `payload_len` bytes; if it produces another size the reservation is corrected to the real one.
    #[inline]
    pub fn try_send_with(
        &self,
        payload_len: usize,
        make: impl FnOnce() -> OwnedEvent,
    ) -> Result<(), SendFailure> {
        let reserved = OwnedEvent::footprint_for(payload_len);
        let total = self.budget.inflight.fetch_add(reserved, Ordering::Relaxed) + reserved;
        if total > self.budget.limit {
            self.budget.inflight.fetch_sub(reserved, Ordering::Relaxed);
            return Err(SendFailure::OverBudget);
        }
        self.budget.peak.fetch_max(total, Ordering::Relaxed);
        let ev = make();
        let cost = ev.footprint();
        if cost > reserved {
            self.budget
                .inflight
                .fetch_add(cost - reserved, Ordering::Relaxed);
        } else if cost < reserved {
            self.budget
                .inflight
                .fetch_sub(reserved - cost, Ordering::Relaxed);
        }
        if self.tx.send(ev).is_err() {
            self.budget.inflight.fetch_sub(cost, Ordering::Relaxed);
            return Err(SendFailure::Disconnected);
        }
        Ok(())
    }
}

impl EventReceiver {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<OwnedEvent, RecvTimeoutError> {
        let ev = self.rx.recv_timeout(timeout)?;
        self.budget
            .inflight
            .fetch_sub(ev.footprint(), Ordering::Relaxed);
        Ok(ev)
    }

    /// Events waiting right now.
    pub fn len(&self) -> usize {
        self.rx.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rx.is_empty()
    }

    /// Bytes of copied events waiting right now.
    pub fn queued_bytes(&self) -> usize {
        self.budget.inflight.load(Ordering::Relaxed)
    }

    /// Highest number of in-flight bytes seen so far.
    pub fn peak_bytes(&self) -> usize {
        self.budget.peak.load(Ordering::Relaxed)
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::GUID;

    fn ev(payload: usize) -> OwnedEvent {
        let mut e = OwnedEvent::synthetic(GUID::from_u128(1), 1, 0, 1, 1, 1);
        e.user_data = vec![0u8; payload];
        e
    }

    #[test]
    fn footprint_counts_the_payload_and_its_block_overhead() {
        assert!(ev(0).footprint() >= size_of::<OwnedEvent>());
        // No payload, no block: only the struct and the slot state.
        assert_eq!(ev(0).footprint(), size_of::<OwnedEvent>() + 8);
        // With a payload: the bytes plus a fixed per-block overhead, growing one byte per byte.
        assert!(ev(100).footprint() > ev(0).footprint() + 100);
        assert_eq!(ev(101).footprint(), ev(100).footprint() + 1);
        assert_eq!(ev(100).footprint(), OwnedEvent::footprint_for(100));
    }

    #[test]
    fn an_event_that_does_not_fit_is_never_built() {
        use std::cell::Cell;
        let cost = ev(10).footprint();
        let (tx, rx) = event_queue(cost);
        let built = Cell::new(0u32);
        let make = |n| {
            built.set(built.get() + 1);
            ev(n)
        };
        assert!(tx.try_send_with(10, || make(10)).is_ok());
        assert_eq!(built.get(), 1);
        for _ in 0..5 {
            assert_eq!(
                tx.try_send_with(10, || make(10)),
                Err(SendFailure::OverBudget)
            );
        }
        assert_eq!(built.get(), 1, "dropped events must cost no allocation");
        assert_eq!((rx.len(), rx.queued_bytes()), (1, cost));
    }

    #[test]
    fn a_wrong_size_hint_is_corrected_to_the_real_cost() {
        let (tx, rx) = event_queue(1 << 20);
        // The hint says 0 bytes but the event carries 50 (e.g. the payload pointer was null at
        // the hint, set at the copy): the accounting must follow the event, not the hint.
        tx.try_send_with(0, || ev(50)).unwrap();
        assert_eq!(rx.queued_bytes(), ev(50).footprint());
        rx.recv_timeout(Duration::from_millis(10)).unwrap();
        assert_eq!(
            rx.queued_bytes(),
            0,
            "no bytes leak when the hint was wrong"
        );
        tx.try_send_with(80, || ev(5)).unwrap();
        assert_eq!(rx.queued_bytes(), ev(5).footprint());
        rx.recv_timeout(Duration::from_millis(10)).unwrap();
        assert_eq!(rx.queued_bytes(), 0);
    }

    #[test]
    fn accounting_goes_up_on_send_and_down_on_recv() {
        let (tx, rx) = event_queue(1 << 20);
        let cost = ev(50).footprint();
        tx.try_send(ev(50)).unwrap();
        tx.try_send(ev(50)).unwrap();
        assert_eq!((rx.len(), rx.queued_bytes()), (2, 2 * cost));
        rx.recv_timeout(Duration::from_millis(10)).unwrap();
        assert_eq!(rx.queued_bytes(), cost);
        rx.recv_timeout(Duration::from_millis(10)).unwrap();
        assert_eq!((rx.queued_bytes(), rx.peak_bytes()), (0, 2 * cost));
    }

    #[test]
    fn over_budget_drops_without_blocking_and_without_leaking_bytes() {
        let cost = ev(0).footprint();
        let (tx, rx) = event_queue(cost * 3);
        for _ in 0..3 {
            tx.try_send(ev(0)).unwrap();
        }
        for _ in 0..10 {
            assert_eq!(tx.try_send(ev(0)), Err(SendFailure::OverBudget));
        }
        assert_eq!(
            (rx.len(), rx.queued_bytes()),
            (3, cost * 3),
            "rejected events must not count"
        );
        // Draining frees the budget again.
        rx.recv_timeout(Duration::from_millis(10)).unwrap();
        tx.try_send(ev(0)).unwrap();
    }

    #[test]
    fn one_large_event_does_not_starve_small_ones_forever() {
        let (tx, rx) = event_queue(10_000);
        assert_eq!(tx.try_send(ev(100_000)), Err(SendFailure::OverBudget));
        assert_eq!(rx.queued_bytes(), 0);
        tx.try_send(ev(100)).unwrap();
    }

    #[test]
    fn disconnect_is_reported_and_does_not_leak() {
        let (tx, rx) = event_queue(1 << 20);
        drop(rx);
        assert_eq!(tx.try_send(ev(10)), Err(SendFailure::Disconnected));
        // The sender side keeps no bytes for an event that could not be queued.
        assert_eq!(tx.budget.inflight.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn receiver_drains_queued_events_after_the_sender_is_dropped() {
        let (tx, rx) = event_queue(1 << 20);
        tx.try_send(ev(1)).unwrap();
        tx.try_send(ev(2)).unwrap();
        drop(tx);
        assert!(rx.recv_timeout(Duration::from_millis(10)).is_ok());
        assert!(rx.recv_timeout(Duration::from_millis(10)).is_ok());
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(10)).err(),
            Some(RecvTimeoutError::Disconnected)
        );
        assert_eq!(rx.queued_bytes(), 0);
    }

    #[test]
    fn concurrent_producers_and_a_consumer_keep_the_accounting_exact() {
        let (tx, rx) = event_queue(256 * 1024);
        let tx = Arc::new(tx);
        let producers: Vec<_> = (0..4)
            .map(|_| {
                let tx = Arc::clone(&tx);
                std::thread::spawn(move || {
                    let mut sent = 0u64;
                    for i in 0..5000 {
                        if tx.try_send(ev(i % 64)).is_ok() {
                            sent += 1;
                        }
                    }
                    sent
                })
            })
            .collect();
        let consumer = std::thread::spawn(move || {
            let mut got = 0u64;
            while rx.recv_timeout(Duration::from_millis(200)).is_ok() {
                got += 1;
            }
            (got, rx.queued_bytes())
        });
        let sent: u64 = producers.into_iter().map(|p| p.join().unwrap()).sum();
        drop(tx);
        let (got, left) = consumer.join().unwrap();
        assert_eq!(sent, got, "every accepted event is delivered exactly once");
        assert_eq!(left, 0, "in-flight bytes return to zero");
    }
}

#[cfg(all(test, windows))]
mod memory_accounting {
    use super::*;
    use crate::winutil::working_set_bytes;
    use windows::core::GUID;

    /// How much real memory a queue filled to its budget takes compared with the budget. The
    /// footprint was fitted to this measurement (M5.1: x1.07-1.18 before, about x1.0 after);
    /// the bounds below fail if the fit drifts (working-set growth is page-granular and noisy).
    #[test]
    #[ignore = "measurement: run with --release --ignored --nocapture"]
    fn real_memory_versus_budget() {
        for payload in [24usize, 64, 128, 256] {
            let budget = 64 * 1024 * 1024;
            let (tx, rx) = event_queue(budget);
            let before = working_set_bytes().unwrap().0;
            let mut n = 0u64;
            loop {
                let mut e = OwnedEvent::synthetic(GUID::from_u128(1), 1, 0, 1, 1, 1);
                e.user_data = vec![7u8; payload];
                if tx.try_send(e).is_err() {
                    break;
                }
                n += 1;
            }
            let after = working_set_bytes().unwrap().0;
            let real = after.saturating_sub(before);
            println!(
                "payload {payload:>4} B: {n:>8} events queued, accounted {:.1} MB, real growth {:.1} MB (x{:.2}), {:.0} B/event real vs {:.0} accounted",
                rx.queued_bytes() as f64 / 1048576.0,
                real as f64 / 1048576.0,
                real as f64 / rx.queued_bytes() as f64,
                real as f64 / n as f64,
                rx.queued_bytes() as f64 / n as f64
            );
            let ratio = real as f64 / rx.queued_bytes() as f64;
            assert!(
                (0.92..=1.08).contains(&ratio),
                "payload {payload}: real/accounted = {ratio:.2}"
            );
            drop(rx);
            drop(tx);
        }
    }
}
