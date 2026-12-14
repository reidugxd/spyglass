//! A bounded event store made of chunks (M7 S1): oldest chunks are dropped, whole, once the
//! memory they and the interned strings use exceeds the budget.
//!
//! Events are appended to the *tail* chunk; when it is full it is *sealed* (never modified again)
//! and wrapped in an `Arc`, so a reader (a filter rebuild running off the UI thread) can hold the
//! sealed chunks without holding any lock. Eviction is per chunk, so the store can briefly use up to
//! one chunk more than its budget; interned strings of evicted events are freed by a sweep that
//! runs when the string table has grown by a quarter (until then they count against the budget).

use crate::packed::{Chunk, Interner, PackedRef};
use std::collections::VecDeque;
use std::sync::Arc;
use tracer_engine::model::Event;

/// Events per chunk unless configured otherwise.
pub const DEFAULT_CHUNK_EVENTS: usize = 2048;

/// What happened to the chunk list after an append (the filter index must follow).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rolled {
    /// The tail was sealed (a new empty tail started): its `(first_seq, end_seq)`. The chunk may
    /// already be gone again if it alone exceeded the budget.
    pub sealed: Option<(u64, u64)>,
    /// Sealed chunks dropped from the front.
    pub evicted_chunks: usize,
}

pub struct EventStore {
    sealed: VecDeque<Arc<Chunk>>,
    tail: Chunk,
    interner: Interner,
    chunk_events: usize,
    sealed_bytes: usize,
    sealed_events: usize,
    budget: usize,
    next_seq: u64,
    evicted: u64,
}

impl EventStore {
    pub fn new(budget: usize) -> Self {
        Self::with_chunk_events(budget, DEFAULT_CHUNK_EVENTS)
    }

    pub fn with_chunk_events(budget: usize, chunk_events: usize) -> Self {
        let chunk_events = chunk_events.max(1);
        EventStore {
            sealed: VecDeque::new(),
            tail: Chunk::with_capacity(0, chunk_events),
            interner: Interner::default(),
            chunk_events,
            sealed_bytes: 0,
            sealed_events: 0,
            budget: budget.max(64 * 1024),
            next_seq: 0,
            evicted: 0,
        }
    }

    /// Appends the event to the tail and returns a view of it. Call [`EventStore::roll`] afterwards.
    pub fn append(&mut self, ev: Event) -> PackedRef<'_> {
        self.tail.push(&ev, &mut self.interner);
        self.next_seq += 1;
        self.tail.get(self.tail.len() - 1)
    }

    /// Seals the tail if it is full and evicts the oldest chunks while over budget.
    pub fn roll(&mut self) -> Rolled {
        if self.tail.len() < self.chunk_events {
            return Rolled::default();
        }
        let range = self.seal_tail();
        Rolled {
            sealed: Some(range),
            evicted_chunks: self.evict(),
        }
    }

    /// Seals the tail now, even if it is not full (so a reader can see every event so far in
    /// immutable chunks). Returns the sealed range, if anything was sealed.
    pub fn seal_now(&mut self) -> Option<(u64, u64)> {
        (!self.tail.is_empty()).then(|| self.seal_tail())
    }

    fn seal_tail(&mut self) -> (u64, u64) {
        let next = Chunk::with_capacity(self.next_seq, self.chunk_events);
        let mut old = std::mem::replace(&mut self.tail, next);
        old.seal();
        let range = (old.first_seq(), old.end_seq());
        self.sealed_bytes += old.heap_bytes();
        self.sealed_events += old.len();
        self.sealed.push_back(Arc::new(old));
        range
    }

    fn evict(&mut self) -> usize {
        let mut n = 0;
        while self.bytes() > self.budget
            && let Some(old) = self.sealed.pop_front()
        {
            self.sealed_bytes -= old.heap_bytes();
            self.sealed_events -= old.len();
            self.evicted += old.len() as u64;
            n += 1;
        }
        if n > 0 {
            self.interner.maybe_sweep();
        }
        n
    }

    /// Changes the budget (a user setting) and evicts at once what no longer fits; returns how many
    /// chunks were dropped (the caller's index must follow).
    pub fn set_budget(&mut self, bytes: usize) -> usize {
        self.budget = bytes.max(64 * 1024);
        self.evict()
    }

    pub fn get(&self, seq: u64) -> Option<PackedRef<'_>> {
        if seq >= self.next_seq {
            return None;
        }
        if seq >= self.tail.first_seq() {
            return Some(self.tail.get((seq - self.tail.first_seq()) as usize));
        }
        let at = self.sealed.partition_point(|c| c.first_seq() <= seq);
        let chunk = self.sealed.get(at.checked_sub(1)?)?;
        (seq < chunk.end_seq()).then(|| chunk.get((seq - chunk.first_seq()) as usize))
    }

    /// The sealed chunks, oldest first (cheap `Arc` clones).
    pub fn sealed(&self) -> &VecDeque<Arc<Chunk>> {
        &self.sealed
    }

    pub fn tail(&self) -> &Chunk {
        &self.tail
    }

    /// Sequence number of the oldest stored event (`next_seq` when empty).
    pub fn first_seq(&self) -> u64 {
        self.sealed
            .front()
            .map_or(self.tail.first_seq(), |c| c.first_seq())
    }
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }
    pub fn len(&self) -> usize {
        self.sealed_events + self.tail.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Memory in use: chunks (events and detail bytes) plus the interned strings.
    pub fn bytes(&self) -> usize {
        self.sealed_bytes + self.tail.heap_bytes() + self.interner.bytes()
    }
    pub fn budget(&self) -> usize {
        self.budget
    }
    pub fn evicted(&self) -> u64 {
        self.evicted
    }
    pub fn interned_strings(&self) -> usize {
        self.interner.len()
    }

    /// Drops every event (sequence numbers keep counting).
    pub fn clear(&mut self) {
        self.sealed.clear();
        self.tail = Chunk::with_capacity(self.next_seq, self.chunk_events);
        self.sealed_bytes = 0;
        self.sealed_events = 0;
        self.interner.sweep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tests::ev;
    use tracer_engine::model::{Kind, Op};

    fn push(s: &mut EventStore, path: &str) -> u64 {
        let seq = s.append(ev(Kind::File, Op::Read, path, None)).seq();
        s.roll();
        seq
    }

    #[test]
    fn the_oldest_chunks_go_first_when_over_budget() {
        let mut s = EventStore::with_chunk_events(64 * 1024, 64);
        let n = 4_000u64;
        for i in 0..n {
            push(&mut s, &format!("C:\\dir\\file{i}"));
        }
        assert!(
            s.bytes() <= s.budget() + 64 * 1024,
            "within one chunk of the budget"
        );
        assert!(s.evicted() > 0);
        assert_eq!(s.len() as u64 + s.evicted(), n);
        assert!(s.get(0).is_none(), "the oldest is gone");
        assert!(s.get(n - 1).is_some(), "the newest is kept");
        assert_eq!(s.first_seq(), s.evicted());
    }

    #[test]
    fn get_resolves_by_sequence_number_across_chunks_and_the_tail() {
        let mut s = EventStore::with_chunk_events(1 << 20, 4);
        let seqs: Vec<u64> = (0..10)
            .map(|i| push(&mut s, &format!("C:\\p{i}")))
            .collect();
        for (i, q) in seqs.iter().enumerate() {
            let r = s.get(*q).unwrap();
            assert_eq!(r.seq(), *q);
            assert_eq!(
                r.to_event().path.as_deref(),
                Some(format!("C:\\p{i}").as_str())
            );
        }
        assert!(s.get(10).is_none());
    }

    #[test]
    fn seal_now_makes_a_short_chunk_and_sequences_stay_contiguous() {
        let mut s = EventStore::with_chunk_events(1 << 20, 100);
        for i in 0..5 {
            push(&mut s, &format!("C:\\{i}"));
        }
        assert_eq!(s.seal_now(), Some((0, 5)));
        assert_eq!(s.seal_now(), None, "an empty tail seals nothing");
        for i in 5..8 {
            push(&mut s, &format!("C:\\{i}"));
        }
        assert_eq!(s.sealed().len(), 1);
        assert_eq!(s.sealed()[0].len(), 5);
        assert_eq!(s.get(6).unwrap().to_event().path.as_deref(), Some("C:\\6"));
    }

    #[test]
    fn strings_of_evicted_events_are_freed() {
        let mut s = EventStore::with_chunk_events(64 * 1024, 64);
        for i in 0..20_000 {
            push(&mut s, &format!("C:\\unique\\path\\number\\{i}"));
        }
        // Without the sweep every one of the 20k paths would still be interned.
        assert!(s.interned_strings() < 5_000, "{}", s.interned_strings());
    }
}
