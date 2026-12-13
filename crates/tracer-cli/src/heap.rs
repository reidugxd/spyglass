//! Optional counting allocator (cargo feature `mem-profile`, OFF by default).
//!
//! It wraps the system allocator and keeps three relaxed atomics: heap bytes currently live
//! (requested sizes, so allocator rounding and headers are NOT included), the peak of that, and
//! the number of allocations. Next to the working set and the private bytes from the OS it tells
//! apart "memory our data structures hold" (heap live) from "memory the allocator keeps after a
//! burst" (private minus heap live) from "memory that is not the heap" (ETW buffers, DLLs, stacks:
//! working set minus private, and private minus heap). The default build does not install it, so
//! the numbers in docs/BENCHMARKS.md are unaffected.

/// Heap bytes seen by the counting allocator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapStats {
    pub live: usize,
    pub peak: usize,
    pub allocs: u64,
}

#[cfg(feature = "mem-profile")]
mod counting {
    use super::HeapStats;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    static ALLOCS: AtomicU64 = AtomicU64::new(0);

    pub struct Counting;

    #[inline]
    fn add(n: usize) {
        let live = LIVE.fetch_add(n, Relaxed) + n;
        PEAK.fetch_max(live, Relaxed);
        ALLOCS.fetch_add(1, Relaxed);
    }

    #[inline]
    fn sub(n: usize) {
        LIVE.fetch_sub(n, Relaxed);
    }

    // SAFETY: every method forwards to `System` with the exact arguments it received, so
    // `System`'s guarantees (layout, alignment, pointer validity) carry over unchanged; the
    // counters only observe sizes and never touch the memory. They use relaxed atomics, so
    // they cannot allocate, block or panic.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: same contract as the caller's.
            let p = unsafe { System.alloc(layout) };
            if !p.is_null() {
                add(layout.size());
            }
            p
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            // SAFETY: same contract as the caller's.
            let p = unsafe { System.alloc_zeroed(layout) };
            if !p.is_null() {
                add(layout.size());
            }
            p
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: `ptr` and `layout` are the ones of the matching allocation (caller's contract).
            unsafe { System.dealloc(ptr, layout) };
            sub(layout.size());
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            // SAFETY: same contract as the caller's; on failure `System` leaves the block as it was.
            let p = unsafe { System.realloc(ptr, layout, new_size) };
            if !p.is_null() {
                sub(layout.size());
                add(new_size);
            }
            p
        }
    }

    pub fn stats() -> HeapStats {
        HeapStats {
            live: LIVE.load(Relaxed),
            peak: PEAK.load(Relaxed),
            allocs: ALLOCS.load(Relaxed),
        }
    }
}

#[cfg(feature = "mem-profile")]
#[global_allocator]
static ALLOCATOR: counting::Counting = counting::Counting;

/// Live and peak heap bytes, or `None` when the `mem-profile` feature is off.
#[cfg(feature = "mem-profile")]
pub fn heap_stats() -> Option<HeapStats> {
    Some(counting::stats())
}

/// Live and peak heap bytes, or `None` when the `mem-profile` feature is off.
#[cfg(not(feature = "mem-profile"))]
pub fn heap_stats() -> Option<HeapStats> {
    None
}
