//! `--mem-log FILE` (hidden measurement aid): one JSON line per second with everything needed to
//! explain a memory peak afterwards, written from the decode thread's once-a-second tick.
//!
//! Line 1 is a header (`{"schema":"spyglass-memlog","version":1,...}`); every other line has:
//! `t` seconds since the worker started; `ws_mb`/`private_mb`/`heap_live_mb`/`heap_peak_mb` (heap
//! only with the `mem-profile` feature, else null); `pheap_alloc_mb`/`pheap_commit_mb` (the OS view of
//! the process heap: bytes allocated and committed; commit minus alloc is what the allocator holds
//! for reuse); `queue` (bytes, events, peak bytes); `eps`
//! and `drops_ps` per provider (events per second since the last line) and `drops` totals;
//! `received`/`decoded`; `out_bytes` (size of the `--output` file, null on stdout); `containers`
//! as `[name, len, cap, est_bytes]`; and `seconds`: seconds (by event timestamp) that finished
//! since the last line, each with the busiest processes (`top`: pid, name, per-provider counts).

use crate::heap::heap_stats;
use etw_core::consumer::{CounterSnapshot, Counters};
use etw_core::time::filetime_to_rfc3339;
use etw_core::winutil::{memory_info, process_heap_info, vm_summary};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracer_engine::pipeline::Tick;

const MB: f64 = 1024.0 * 1024.0;

pub struct MemLog {
    out: BufWriter<File>,
    counters: Arc<Counters>,
    output_path: Option<PathBuf>,
    prev: CounterSnapshot,
    prev_elapsed: Duration,
    /// A write failed: stop trying (the trace itself is not affected).
    failed: bool,
}

fn per_provider(v: [u64; 4]) -> Value {
    json!({"process": v[0], "file": v[1], "registry": v[2], "other": v[3]})
}

impl MemLog {
    /// `output_path`: the `--output` file whose size is logged as `out_bytes`.
    pub fn new(file: File, counters: Arc<Counters>, output_path: Option<PathBuf>) -> Self {
        let mut out = BufWriter::new(file);
        let header = json!({
            "schema": "spyglass-memlog",
            "version": 1,
            "tool_version": env!("CARGO_PKG_VERSION"),
            "mem_profile": heap_stats().is_some(),
        });
        let failed = writeln!(out, "{header}")
            .and_then(|()| out.flush())
            .is_err();
        Self {
            out,
            counters,
            output_path,
            prev: CounterSnapshot::default(),
            prev_elapsed: Duration::ZERO,
            failed,
        }
    }

    pub fn log(&mut self, t: &Tick<'_>) {
        if self.failed {
            return;
        }
        let now = self.counters.snapshot();
        let dt = t
            .elapsed
            .saturating_sub(self.prev_elapsed)
            .as_secs_f64()
            .max(1e-3);
        let rate = |cur: u64, prev: u64| (cur.saturating_sub(prev) as f64 / dt).round() as u64;
        let eps = [
            rate(now.process, self.prev.process),
            rate(now.file, self.prev.file),
            rate(now.registry, self.prev.registry),
            rate(now.other, self.prev.other),
        ];
        let drops_ps: [u64; 4] = std::array::from_fn(|i| rate(now.drops[i], self.prev.drops[i]));
        self.prev = now;
        self.prev_elapsed = t.elapsed;

        let mem = memory_info().unwrap_or_default();
        let heap = heap_stats();
        // The OS view of the same heap: committed minus allocated is what the allocator holds.
        let os_heap = process_heap_info();
        let vm = vm_summary().map(|v| {
            let mb = |b: u64| (b as f64 / MB * 10.0).round() / 10.0;
            json!({
                "private": mb(v.private), "mapped": mb(v.mapped), "image": mb(v.image),
                "heaps": v.heaps, "heaps_commit": mb(v.heaps_committed),
                "heaps_alloc": mb(v.heaps_allocated), "largest_private": mb(v.largest_private_region),
            })
        });
        let out_bytes = self
            .output_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len());
        let containers: Vec<Value> = t
            .containers
            .iter()
            .map(|c| json!([c.name, c.len, c.cap, c.est_bytes]))
            .collect();
        let seconds: Vec<Value> = t
            .seconds
            .iter()
            .map(|s| {
                let top: Vec<Value> = s
                    .top
                    .iter()
                    .map(|p| {
                        json!({
                            "pid": p.pid,
                            "name": p.name,
                            "process": p.by_provider[0],
                            "file": p.by_provider[1],
                            "registry": p.by_provider[2],
                            "other": p.by_provider[3],
                        })
                    })
                    .collect();
                json!({
                    "at": filetime_to_rfc3339(s.start_ticks()),
                    "total": s.total,
                    "by_provider": per_provider(s.by_provider),
                    "distinct_pids": s.distinct_pids,
                    "top": top,
                })
            })
            .collect();
        // ETW's own buffer pool (the consumer-side copies live outside our heap): allocated buffers,
        // free ones and the size of one, from a by-name QUERY.
        let etw = etw_core::session::query_session_by_name(&tracer_capture::session_name())
            .ok()
            .flatten()
            .map(|e| json!({"buffers": e.number_of_buffers, "free": e.free_buffers, "kb": e.buffer_size_kb}));
        let line = json!({
            "t": (t.elapsed.as_secs_f64() * 10.0).round() / 10.0,
            "ws_mb": (mem.working_set as f64 / MB * 10.0).round() / 10.0,
            "private_mb": (mem.private_bytes as f64 / MB * 10.0).round() / 10.0,
            "heap_live_mb": heap.map(|h| (h.live as f64 / MB * 10.0).round() / 10.0),
            "heap_peak_mb": heap.map(|h| (h.peak as f64 / MB * 10.0).round() / 10.0),
            "pheap_alloc_mb": os_heap.map(|h| (h.allocated as f64 / MB * 10.0).round() / 10.0),
            "pheap_commit_mb": os_heap.map(|h| (h.committed as f64 / MB * 10.0).round() / 10.0),
            "queue": {"bytes": t.queue_bytes, "events": t.queue_len, "peak_bytes": t.queue_peak_bytes},
            "eps": per_provider(eps),
            "drops_ps": per_provider(drops_ps),
            "drops": per_provider(now.drops),
            "received": t.received,
            "decoded": t.decoded,
            "etw_buffers": etw,
            "vm": vm,
            "out_bytes": out_bytes,
            "containers": containers,
            "seconds": seconds,
        });
        if writeln!(self.out, "{line}")
            .and_then(|()| self.out.flush())
            .is_err()
        {
            eprintln!("spyglass: warning: cannot write the --mem-log file; logging stops");
            self.failed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracer_engine::attribution::{PidCount, SecondSummary};
    use tracer_engine::state::ContainerStat;

    #[test]
    fn a_line_has_the_documented_fields() {
        let dir = std::env::temp_dir().join(format!("sg-memlog-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.jsonl");
        let mut log = MemLog::new(
            File::create(&path).unwrap(),
            Arc::new(Counters::default()),
            None,
        );
        let containers = [ContainerStat {
            name: "file.keys",
            len: 3,
            cap: 4,
            est_bytes: 99,
        }];
        let seconds = [SecondSummary {
            second: 13_000_000_000,
            total: 7,
            by_provider: [0, 7, 0, 0],
            distinct_pids: 1,
            top: vec![PidCount {
                pid: 42,
                name: Some("a.exe".into()),
                by_provider: [0, 7, 0, 0],
            }],
        }];
        log.log(&Tick {
            elapsed: Duration::from_secs(1),
            queue_bytes: 10,
            queue_len: 1,
            queue_peak_bytes: 20,
            received: 5,
            decoded: 4,
            containers: &containers,
            seconds: &seconds,
        });
        drop(log);
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines = text.lines();
        let header: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(header["schema"], "spyglass-memlog");
        let v: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        for k in [
            "t",
            "ws_mb",
            "private_mb",
            "queue",
            "eps",
            "drops",
            "received",
            "containers",
            "seconds",
        ] {
            assert!(v.get(k).is_some(), "missing {k}");
        }
        assert_eq!(v["containers"][0], json!(["file.keys", 3, 4, 99]));
        assert_eq!(v["seconds"][0]["top"][0]["name"], "a.exe");
        assert_eq!(v["seconds"][0]["top"][0]["file"], 7);
        std::fs::remove_dir_all(&dir).ok();
    }
}
