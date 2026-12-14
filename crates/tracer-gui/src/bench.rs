//! Measurement aid (`--bench-log FILE`): one JSON line per milestone and per second, so the numbers
//! in docs/BENCHMARKS.md come from retained logs. Costs nothing when the flag is absent.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Bench {
    file: Mutex<BufWriter<File>>,
    /// `main` started here.
    pub t0: Instant,
    frames: AtomicU64,
    ui_calls: AtomicU64,
    frame_cpu_ms: Mutex<Vec<f32>>,
    /// Every frame time after the 5 s warm-up, for whole-run percentiles.
    all_frame_cpu_ms: Mutex<Vec<f32>>,
    events_seen: AtomicU64,
    /// Bytes held by the event store, refreshed once a second by the engine (memory breakdown).
    store_bytes: AtomicU64,
    /// Channel drops and ETW lost events, refreshed once a second by the engine.
    drops: AtomicU64,
    etw_lost: AtomicU64,
    /// Start times (ms since main) of the first 80 frames after second 8, to see the cadence.
    frame_times: Mutex<Vec<f64>>,
    /// Why frames were requested (egui's repaint causes), counted per second.
    causes: Mutex<std::collections::HashMap<String, u64>>,
}

fn since_process_ms() -> f64 {
    etw_core::winutil::process_times().map_or(-1.0, |t| t.age().as_secs_f64() * 1000.0)
}

impl Bench {
    pub fn create(path: &Path, t0: Instant) -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Bench {
            file: Mutex::new(BufWriter::new(File::create(path)?)),
            t0,
            frames: AtomicU64::new(0),
            ui_calls: AtomicU64::new(0),
            frame_cpu_ms: Mutex::new(Vec::with_capacity(1 << 16)),
            all_frame_cpu_ms: Mutex::new(Vec::with_capacity(1 << 20)),
            events_seen: AtomicU64::new(0),
            store_bytes: AtomicU64::new(0),
            drops: AtomicU64::new(0),
            etw_lost: AtomicU64::new(0),
            frame_times: Mutex::new(Vec::new()),
            causes: Mutex::new(std::collections::HashMap::new()),
        }))
    }

    pub fn set_losses(&self, drops: u64, etw_lost: u64) {
        self.drops.store(drops, Relaxed);
        self.etw_lost.store(etw_lost, Relaxed);
    }

    pub fn set_store_bytes(&self, n: usize) {
        self.store_bytes.store(n as u64, Relaxed);
    }

    /// One line: `{"t":<name>, "since_main_ms":.., "since_process_ms":.., <extra>}`.
    pub fn milestone(&self, name: &str, extra: &str) {
        let line = format!(
            "{{\"t\":\"{name}\",\"since_main_ms\":{:.1},\"since_process_ms\":{:.1}{}{extra}}}\n",
            self.t0.elapsed().as_secs_f64() * 1000.0,
            since_process_ms(),
            if extra.is_empty() { "" } else { "," }
        );
        if let Ok(mut f) = self.file.lock() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }

    /// Every `App::ui` call (a frame can take several passes).
    pub fn ui_call(&self) {
        self.ui_calls.fetch_add(1, Relaxed);
    }

    /// Called once per frame (first pass) with eframe's measure of the previous frame (App::ui + rendering,
    /// not counting the wait for vsync).
    pub fn frame(&self, prev_cpu_seconds: Option<f32>) {
        self.frames.fetch_add(1, Relaxed);
        let t = self.t0.elapsed().as_secs_f64();
        if t > 8.0
            && let Ok(mut v) = self.frame_times.lock()
            && v.len() < 80
        {
            v.push(t * 1000.0);
        }
        if let Some(s) = prev_cpu_seconds
            && let Ok(mut v) = self.frame_cpu_ms.lock()
            && v.len() < v.capacity()
        {
            v.push(s * 1000.0);
        }
        if let Some(s) = prev_cpu_seconds
            && self.t0.elapsed() > Duration::from_secs(5)
            && let Ok(mut v) = self.all_frame_cpu_ms.lock()
            && v.len() < v.capacity()
        {
            v.push(s * 1000.0);
        }
    }

    /// The last lines of a run: percentiles of every frame after the first 5 seconds, then `exit`.
    pub fn finish(&self) {
        let mut v = self
            .all_frame_cpu_ms
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        v.sort_by(f32::total_cmp);
        let q = |p: f64| {
            v.get(((v.len() as f64 * p) as usize).min(v.len().saturating_sub(1)))
                .copied()
                .unwrap_or(0.0)
        };
        self.milestone(
            "frames_summary",
            &format!(
                "\"frames\":{},\"frame_cpu_ms_p50\":{:.2},\"frame_cpu_ms_p99\":{:.2},\"frame_cpu_ms_p999\":{:.2},\"frame_cpu_ms_max\":{:.2}",
                v.len(),
                q(0.50),
                q(0.99),
                q(0.999),
                q(1.0)
            ),
        );
        if let Ok(v) = self.frame_times.lock() {
            let gaps: Vec<String> = v
                .windows(2)
                .map(|w| format!("{:.1}", w[1] - w[0]))
                .collect();
            self.milestone("frame_gaps_ms", &format!("\"gaps\":[{}]", gaps.join(",")));
        }
        self.milestone("exit", "");
    }

    /// One frame was requested by `key` (a source location).
    pub fn cause(&self, key: String) {
        if let Ok(mut m) = self.causes.lock() {
            *m.entry(key).or_insert(0) += 1;
        }
    }

    pub fn events(&self, n: u64) {
        self.events_seen.fetch_add(n, Relaxed);
    }

    /// Writes one `sec` line per second: process CPU, working set, frames and the frame-time
    /// percentiles of that second. Runs on its own thread; exits with the process.
    pub fn spawn_sampler(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("bench-sampler".into())
            .spawn(move || {
                let mut last = etw_core::winutil::process_times();
                let mut last_t = Instant::now();
                let (mut last_frames, mut last_calls) = (0, 0);
                let mut buf = Vec::new();
                let mut n = 0u64;
                loop {
                    n += 1;
                    std::thread::sleep(Duration::from_secs(1));
                    let (now, now_t) = (etw_core::winutil::process_times(), Instant::now());
                    let cpu_pct = match (last, now) {
                        (Some(a), Some(b)) => {
                            (b.cpu_seconds() - a.cpu_seconds()) / (now_t - last_t).as_secs_f64()
                                * 100.0
                        }
                        _ => -1.0,
                    };
                    (last, last_t) = (now, now_t);
                    buf.clear();
                    if let Ok(mut v) = me.frame_cpu_ms.lock() {
                        buf.extend(v.drain(..));
                    }
                    buf.sort_by(f32::total_cmp);
                    let q = |p: f64| {
                        buf.get(((buf.len() as f64 * p) as usize).min(buf.len().saturating_sub(1)))
                            .copied()
                            .unwrap_or(0.0)
                    };
                    let (frames, calls) = (me.frames.load(Relaxed), me.ui_calls.load(Relaxed));
                    let ws = etw_core::winutil::memory_info()
                        .map_or(0.0, |m| m.working_set as f64 / 1048576.0);
                    // Memory breakdown: where the committed bytes sit (VirtualQuery) and how much of
                    // the heap is live data, next to the store's own accounting.
                    let vm = etw_core::winutil::vm_summary().unwrap_or_default();
                    let mb = |b: u64| b as f64 / 1048576.0;
                    let mem = format!(
                        "\"drops\":{},\"etw_lost\":{},\"store_mb\":{:.1},\"private_mb\":{:.1},\"heaps_alloc_mb\":{:.1},\"heaps_commit_mb\":{:.1},\"mapped_mb\":{:.1},\"image_mb\":{:.1}",
                        me.drops.load(Relaxed),
                        me.etw_lost.load(Relaxed),
                        mb(me.store_bytes.load(Relaxed)),
                        mb(vm.private),
                        mb(vm.heaps_allocated),
                        mb(vm.heaps_committed),
                        mb(vm.mapped),
                        mb(vm.image)
                    );
                    let causes = me.causes.lock().map_or_else(
                        |_| String::new(),
                        |mut m| {
                            let mut v: Vec<_> = m.drain().collect();
                            v.sort_by_key(|a| std::cmp::Reverse(a.1));
                            v.iter()
                                .take(10)
                                .map(|(k, c)| format!("{k} x{c}"))
                                .collect::<Vec<_>>()
                                .join("; ")
                        },
                    );
                    me.milestone(
                        "sec",
                        &format!(
                            "\"causes\":\"{causes}\",{mem},\"n\":{n},\"cpu_pct\":{cpu_pct:.2},\"ws_mb\":{ws:.1},\"frames\":{},\"ui_calls\":{},\"frame_cpu_ms_p50\":{:.2},\"frame_cpu_ms_p99\":{:.2},\"frame_cpu_ms_max\":{:.2},\"events_seen\":{}",
                            frames - last_frames,
                            calls - last_calls,
                            q(0.50),
                            q(0.99),
                            q(1.0),
                            me.events_seen.load(Relaxed)
                        ),
                    );
                    (last_frames, last_calls) = (frames, calls);
                }
            });
    }
}
