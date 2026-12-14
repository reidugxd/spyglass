//! Orientation bench for the view layer (not a test). Replays a captured `--json` trace until N
//! events are stored, then reports bytes per event (from a counting allocator), push throughput
//! and filter-change latency.
//!
//! ```text
//! cargo run --release -p tracer-view --example store_bench -- <trace.jsonl> [events=1000000] [unique]
//! ```
//!
//! `unique` makes every path distinct (the worst case for string sharing); without it the trace is
//! replayed as captured, so path reuse is that of the real trace (and higher once replayed).

use serde_json::{Map, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use tracer_engine::model::{Event, Kind, Op};
use tracer_view::{ViewConfig, ViewState};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to the system allocator unchanged, only counting sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        CALLS.fetch_add(1, Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n, Relaxed);
        LIVE.fetch_sub(l.size(), Relaxed);
        CALLS.fetch_add(1, Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

fn kind(s: &str) -> Kind {
    match s {
        "process" => Kind::Process,
        "image" => Kind::Image,
        "file" => Kind::File,
        "registry" => Kind::Registry,
        _ => Kind::Network,
    }
}

fn op(s: &str) -> Op {
    [
        Op::Start,
        Op::Stop,
        Op::Load,
        Op::Unload,
        Op::Create,
        Op::Open,
        Op::Read,
        Op::Write,
        Op::Delete,
        Op::Rename,
        Op::Link,
        Op::CreateKey,
        Op::OpenKey,
        Op::DeleteKey,
        Op::SetValue,
        Op::DeleteValue,
    ]
    .into_iter()
    .find(|o| o.as_str() == s)
    .unwrap_or(Op::Read)
}

fn load(path: &str) -> Vec<Event> {
    let text = std::fs::read_to_string(path).expect("trace file");
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if o.get("kind").is_none() {
            continue; // the schema header line
        }
        let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
        out.push(Event {
            ts: 116_444_736_000_000_000 + i as i64 * 10,
            pid: o["pid"].as_u64().unwrap_or(0) as u32,
            tid: o["tid"].as_u64().unwrap_or(0) as u32,
            process: s("proc"),
            kind: kind(o["kind"].as_str().unwrap_or("")),
            op: op(o["op"].as_str().unwrap_or("")),
            path: s("path"),
            detail: o
                .get("detail")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_else(Map::new),
            unresolved: o["unresolved"].as_bool().unwrap_or(false),
        });
    }
    out
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let trace = a
        .get(1)
        .expect("usage: store_bench <trace.jsonl> [events] [unique]");
    let n: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(1_000_000);
    let unique = a.get(3).is_some_and(|s| s == "unique");
    let src = load(trace);
    println!(
        "trace: {} events, {} distinct paths, mode: {}",
        src.len(),
        src.iter()
            .filter_map(|e| e.path.as_deref())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        if unique { "unique paths" } else { "replay" }
    );

    let mut st = ViewState::new(ViewConfig {
        store_bytes: 4 << 30,
        ..ViewConfig::default()
    });
    let base = LIVE.load(Relaxed);
    let mut push_ns = 0u128;
    let mut i = 0usize;
    while i < n {
        // Build a batch outside the timed region: the clones stand in for what the decoder makes.
        let end = (i + 4096).min(n);
        let batch: Vec<Event> = (i..end)
            .map(|k| {
                let mut e = src[k % src.len()].clone();
                if unique && let Some(p) = e.path.as_mut() {
                    p.push_str(&format!("#{k}"));
                }
                e
            })
            .collect();
        let t = Instant::now();
        st.push_batch(batch);
        push_ns += t.elapsed().as_nanos();
        i = end;
    }
    let used = LIVE.load(Relaxed) - base;
    println!(
        "stored {} events: {:.1} MB live heap = {:.0} bytes/event; push {:.2} us/event ({:.1}M events/s)",
        n,
        used as f64 / 1e6,
        used as f64 / n as f64,
        push_ns as f64 / n as f64 / 1e3,
        n as f64 / push_ns as f64 * 1e3
    );

    // Filter changes, in the order an interactive front end runs them: `index` is what the UI
    // waits for (begin, the lock-free rebuild, the catch-up swap), `agg` is the side panel's counts
    // finishing afterwards. Each edit is applied then reverted.
    // BENCH_THREADS=1 measures the rebuild on one thread (default: the library's limit).
    let threads: usize = std::env::var("BENCH_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    println!("filter rebuild threads: {threads}");
    let queries = [
        ("k:reg", "kind only"),
        ("chrome", "path substring"),
        ("p:svchost", "process substring"),
        ("!fail", "failures only"),
        ("windows path:system32", "two path terms"),
        ("zzzz-no-match", "matches nothing"),
    ];
    for (q, what) in queries {
        let (mut idx_ms, mut agg_ms, mut lock_ms) = (Vec::new(), Vec::new(), Vec::new());
        for round in 0..8 {
            let text = if round % 2 == 0 { q } else { "" };
            // 8 rounds: apply, revert, ...; only the "apply" rounds are timed; ends reverted.
            let t = Instant::now();
            let Some(job) = st.begin_filter_edit(|f| f.set_query(text)) else {
                continue;
            };
            let begin = t.elapsed();
            let built = job.run_with(threads).expect("not cancelled");
            let t2 = Instant::now();
            let agg_job = st.finish_filter_edit(&job, built).expect("current");
            let finish = t2.elapsed();
            let total_idx = t.elapsed();
            let t3 = Instant::now();
            let agg = agg_job.run().expect("not cancelled");
            st.finish_agg(&agg_job, agg);
            if !text.is_empty() {
                idx_ms.push(total_idx.as_secs_f64() * 1e3);
                lock_ms.push((begin + finish).as_secs_f64() * 1e3);
                agg_ms.push(t3.elapsed().as_secs_f64() * 1e3);
            }
        }
        let med = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        println!(
            "filter {q:<22} ({what}): index ready {:.1} ms (of which under the lock {:.2} ms), side-panel counts +{:.1} ms",
            med(&mut idx_ms),
            med(&mut lock_ms),
            med(&mut agg_ms)
        );
    }
    // The table's accessor: rows for a window, with the allocator calls it costs.
    let mut buf = Vec::new();
    st.fill_rows(0, 50, &mut buf);
    let c0 = CALLS.load(Relaxed);
    let t = Instant::now();
    for k in 0..1000 {
        st.fill_rows(k * 900, 50, &mut buf);
    }
    println!(
        "fill_rows(50) at a random position: {:?} each, {} allocator calls each",
        t.elapsed() / 1000,
        (CALLS.load(Relaxed) - c0) / 1000
    );
    // Snapshot (what the TUI does) and the allocator calls it costs.
    let c0 = CALLS.load(Relaxed);
    let t = Instant::now();
    for _ in 0..1000 {
        st.snapshot(50);
    }
    println!(
        "snapshot(50): {:?} each, {} allocator calls each",
        t.elapsed() / 1000,
        (CALLS.load(Relaxed) - c0) / 1000
    );
}
