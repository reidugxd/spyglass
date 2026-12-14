//! A bounded event store: oldest events are dropped once the estimated memory exceeds the budget.

use std::collections::VecDeque;
use tracer_engine::model::Event;

pub struct StoredEvent {
    pub seq: u64,
    pub ev: Event,
    bytes: usize,
}

/// Rough heap cost of one event (struct, strings, detail map). Deliberately a little pessimistic.
pub fn estimate_bytes(e: &Event) -> usize {
    let detail: usize = e
        .detail
        .iter()
        .map(|(k, v)| 96 + k.len() + v.as_str().map_or(16, str::len))
        .sum();
    192 + e.path.as_ref().map_or(0, String::len)
        + e.process.as_ref().map_or(0, String::len)
        + detail
}

pub struct EventStore {
    events: VecDeque<StoredEvent>,
    bytes: usize,
    budget: usize,
    next_seq: u64,
    evicted: u64,
}

impl EventStore {
    pub fn new(budget: usize) -> Self {
        EventStore {
            events: VecDeque::new(),
            bytes: 0,
            budget: budget.max(64 * 1024),
            next_seq: 0,
            evicted: 0,
        }
    }

    /// Stores the event and returns its sequence number.
    pub fn push(&mut self, ev: Event) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        let bytes = estimate_bytes(&ev);
        self.bytes += bytes;
        self.events.push_back(StoredEvent { seq, ev, bytes });
        while self.bytes > self.budget && self.events.len() > 1 {
            if let Some(old) = self.events.pop_front() {
                self.bytes -= old.bytes;
                self.evicted += 1;
            }
        }
        seq
    }

    pub fn get(&self, seq: u64) -> Option<&StoredEvent> {
        let first = self.events.front()?.seq;
        let idx = usize::try_from(seq.checked_sub(first)?).ok()?;
        self.events.get(idx)
    }

    pub fn iter(&self) -> impl Iterator<Item = &StoredEvent> {
        self.events.iter()
    }

    /// Sequence number of the oldest stored event (`next_seq` when empty).
    pub fn first_seq(&self) -> u64 {
        self.events.front().map_or(self.next_seq, |e| e.seq)
    }
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }
    pub fn len(&self) -> usize {
        self.events.len()
    }
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn budget(&self) -> usize {
        self.budget
    }
    pub fn evicted(&self) -> u64 {
        self.evicted
    }

    /// Drops every event (sequence numbers keep counting).
    pub fn clear(&mut self) {
        self.events.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tests::ev;
    use tracer_engine::model::{Kind, Op};

    #[test]
    fn the_oldest_events_go_first_when_over_budget() {
        let mut s = EventStore::new(64 * 1024);
        let one = estimate_bytes(&ev(Kind::File, Op::Read, "C:\\a", None));
        let n = 64 * 1024 / one + 50;
        for _ in 0..n {
            s.push(ev(Kind::File, Op::Read, "C:\\a", None));
        }
        assert!(s.bytes() <= s.budget());
        assert!(s.evicted() > 0);
        assert_eq!(s.len() as u64 + s.evicted(), n as u64);
        assert!(s.get(0).is_none(), "the oldest is gone");
        assert!(s.get(n as u64 - 1).is_some(), "the newest is kept");
    }

    #[test]
    fn get_resolves_by_sequence_number() {
        let mut s = EventStore::new(1 << 20);
        let a = s.push(ev(Kind::File, Op::Read, "C:\\a", None));
        let b = s.push(ev(Kind::File, Op::Read, "C:\\b", None));
        assert_eq!(s.get(a).unwrap().ev.path.as_deref(), Some("C:\\a"));
        assert_eq!(s.get(b).unwrap().ev.path.as_deref(), Some("C:\\b"));
        assert!(s.get(b + 1).is_none());
    }
}
