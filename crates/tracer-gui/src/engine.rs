//! Everything that is not drawing: the shared view state, the capture (real or synthetic) running on
//! background threads, and the repaint policy. The UI thread only reads.
//!
//! Repaint policy: nothing repaints continuously. A frame is requested (1) by input, which egui
//! handles itself, (2) when events reached the view state, at most once per 16.7 ms (60 fps cap, spaced
//! from the START of the previous frame, whatever caused it), once per second while paused, and (3)
//! when a background step finishes. No new events and no input means no frames at all.

use crate::bench::Bench;
use crate::synth::Gen;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tracer_capture::{Capture, CaptureConfig, Hooks};
use tracer_view::{Shared, ViewConfig, ViewSink, ViewState, lock, shared};

/// Smallest gap between the starts of two data-driven frames (60 fps).
const FRAME_GAP: Duration = Duration::from_micros(16_667);
/// While paused the view is frozen: only the status bar's counters move.
const PAUSED_GAP: Duration = Duration::from_secs(1);

pub struct Repainter {
    ctx: OnceLock<eframe::egui::Context>,
    base: Instant,
    /// Start of the latest frame, in microseconds since `base`.
    last_frame_us: AtomicU64,
    paused: AtomicBool,
}

impl Repainter {
    fn new() -> Self {
        Repainter {
            ctx: OnceLock::new(),
            base: Instant::now(),
            last_frame_us: AtomicU64::new(0),
            paused: AtomicBool::new(false),
        }
    }

    pub fn set_ctx(&self, ctx: eframe::egui::Context) {
        let _ = self.ctx.set(ctx);
    }

    pub fn ctx(&self) -> Option<&eframe::egui::Context> {
        self.ctx.get()
    }

    pub fn set_paused(&self, p: bool) {
        self.paused.store(p, Relaxed);
    }

    /// The UI calls this at the start of every frame.
    pub fn frame_started(&self) {
        self.last_frame_us
            .store(self.base.elapsed().as_micros() as u64, Relaxed);
    }

    /// New data is available (callable from any thread). Asks for one frame, no sooner than the
    /// gap after the previous frame started; egui keeps the earliest request.
    pub fn request(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        let gap = if self.paused.load(Relaxed) {
            PAUSED_GAP
        } else {
            FRAME_GAP
        };
        let since = Duration::from_micros(
            (self.base.elapsed().as_micros() as u64)
                .saturating_sub(self.last_frame_us.load(Relaxed)),
        );
        if since >= gap {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(gap - since);
        }
    }
}

/// What the capture side tells the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    /// Session and process snapshot are being set up in the background.
    Starting,
    /// Waiting for the UAC prompt of the elevated relaunch.
    WaitingForUac,
    Running,
    Failed(String),
    DeclinedUac,
    Stopped,
    Synthetic(u64),
    Preloading {
        done: usize,
        total: usize,
    },
}

/// Counters refreshed once a second.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveStats {
    pub drops: u64,
    pub etw_lost: u64,
}

/// Called by whoever pushes events (the decode thread, the synthetic feed).
pub struct Notifier {
    repaint: Arc<Repainter>,
    bench: Option<Arc<Bench>>,
    first: AtomicBool,
}

impl Notifier {
    pub fn call(&self) {
        if !self.first.swap(true, Relaxed)
            && let Some(b) = &self.bench
        {
            b.milestone("first_event", "");
        }
        self.repaint.request();
    }
}

pub struct Settings {
    pub store_bytes: usize,
    pub capture: CaptureConfig,
}

pub struct Engine {
    pub shared: Shared,
    pub repaint: Arc<Repainter>,
    pub bench: Option<Arc<Bench>>,
    pub elevated: bool,
    pub phase: Mutex<Phase>,
    pub stats: Mutex<LiveStats>,
    notifier: Arc<Notifier>,
    capture: Mutex<Option<Capture<()>>>,
    capture_cfg: CaptureConfig,
    stop_feed: Arc<AtomicBool>,
}

impl Engine {
    pub fn new(settings: Settings, bench: Option<Arc<Bench>>) -> Arc<Self> {
        let shared = shared(ViewState::new(ViewConfig {
            store_bytes: settings.store_bytes,
            ..ViewConfig::default()
        }));
        let repaint = Arc::new(Repainter::new());
        Arc::new(Engine {
            shared,
            notifier: Arc::new(Notifier {
                repaint: Arc::clone(&repaint),
                bench: bench.clone(),
                first: AtomicBool::new(false),
            }),
            repaint,
            bench,
            elevated: etw_core::elevation::is_elevated().unwrap_or(false),
            phase: Mutex::new(Phase::Idle),
            stats: Mutex::new(LiveStats::default()),
            capture: Mutex::new(None),
            capture_cfg: settings.capture,
            stop_feed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().map(|p| p.clone()).unwrap_or(Phase::Idle)
    }

    fn set_phase(&self, p: Phase) {
        if let Ok(mut g) = self.phase.lock() {
            *g = p;
        }
        self.repaint.request();
    }

    /// Starts the real capture on a background thread (the window never waits for it).
    pub fn start_capture(self: &Arc<Self>) {
        if matches!(self.phase(), Phase::Starting | Phase::Running) {
            return;
        }
        self.set_phase(Phase::Starting);
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("capture-start".into())
            .spawn(move || {
                let (shared, notifier) = (Arc::clone(&me.shared), Arc::clone(&me.notifier));
                let result = Capture::start(me.capture_cfg.clone(), Hooks::default(), move || {
                    let n = Arc::clone(&notifier);
                    let sink = ViewSink::with_notify(shared, Arc::new(move || n.call()));
                    (Box::new(sink), ())
                });
                match result {
                    Ok(c) => {
                        if let Some(b) = &me.bench {
                            b.milestone(
                                "capture_ready",
                                &format!(
                                    "\"session_ms\":{:.1},\"snapshot_ms\":{:.1}",
                                    c.timings.session_ready.as_secs_f64() * 1000.0,
                                    c.timings.snapshot_done.as_secs_f64() * 1000.0
                                ),
                            );
                        }
                        if let Ok(mut g) = me.capture.lock() {
                            *g = Some(c);
                        }
                        me.set_phase(Phase::Running);
                    }
                    Err(tracer_capture::CaptureError::Etw(etw_core::Error::AccessDenied {
                        ..
                    })) => me.set_phase(Phase::Failed(
                        "Capturing needs administrator rights.".to_owned(),
                    )),
                    Err(e) => me.set_phase(Phase::Failed(e.to_string())),
                }
            });
    }

    /// Stops the real capture. `wait` blocks until the session is stopped (used on exit).
    pub fn stop_capture(self: &Arc<Self>, wait: bool) {
        let taken = self.capture.lock().ok().and_then(|mut g| g.take());
        let Some(mut c) = taken else { return };
        let me = Arc::clone(self);
        let mut job = move || {
            let _ = c.stop();
            if me.phase() == Phase::Running {
                me.set_phase(Phase::Stopped);
            }
        };
        if wait {
            job();
        } else {
            let _ = std::thread::Builder::new()
                .name("capture-stop".into())
                .spawn(job);
        }
    }

    /// Relaunches this program elevated (the shell shows the UAC prompt) with `--autostart`;
    /// closes this window once the elevated one is on its way.
    pub fn relaunch_elevated(self: &Arc<Self>) {
        self.set_phase(Phase::WaitingForUac);
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("uac".into())
            .spawn(move || {
                let exe = std::env::current_exe().unwrap_or_default();
                let mut args: Vec<String> = std::env::args().skip(1).collect();
                if !args.iter().any(|a| a == "--autostart") {
                    args.push("--autostart".to_owned());
                }
                match etw_core::elevation::relaunch_elevated(&exe, &args) {
                    Ok(etw_core::elevation::Relaunch::Started) => {
                        if let Some(ctx) = me.repaint.ctx() {
                            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
                        }
                    }
                    Ok(etw_core::elevation::Relaunch::Declined) => me.set_phase(Phase::DeclinedUac),
                    Err(e) => {
                        me.set_phase(Phase::Failed(format!("Could not restart elevated: {e}")))
                    }
                }
            });
    }

    /// Fills the store with `n` synthetic events in the background, then (if `eps > 0`) keeps
    /// feeding `eps` events per second.
    pub fn start_synthetic(self: &Arc<Self>, preload: usize, eps: u64) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("synthetic".into())
            .spawn(move || {
                let mut g = Gen::new(0x5EED);
                let mut done = 0;
                let mut last_note = Instant::now();
                while done < preload && !me.stop_feed.load(Relaxed) {
                    let n = (preload - done).min(4096);
                    let batch: Vec<_> = (0..n).map(|_| g.event()).collect();
                    lock(&me.shared).push_batch(batch);
                    done += n;
                    if last_note.elapsed() > Duration::from_millis(100) || done == preload {
                        last_note = Instant::now();
                        if done < preload {
                            me.set_phase(Phase::Preloading {
                                done,
                                total: preload,
                            });
                        }
                        me.notifier.call();
                    }
                }
                if preload > 0
                    && let Some(b) = &me.bench
                {
                    b.milestone("preload_done", &format!("\"events\":{preload}"));
                }
                if eps == 0 {
                    me.set_phase(Phase::Idle);
                    return;
                }
                me.set_phase(Phase::Synthetic(eps));
                let start = Instant::now();
                let mut produced = 0u64;
                while !me.stop_feed.load(Relaxed) {
                    let due = (start.elapsed().as_secs_f64() * eps as f64) as u64;
                    let n = due.saturating_sub(produced).min(eps);
                    if n > 0 {
                        let batch: Vec<_> = (0..n).map(|_| g.event()).collect();
                        lock(&me.shared).push_batch(batch);
                        produced += n;
                        if let Some(b) = &me.bench {
                            b.events(n);
                        }
                        me.notifier.call();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
    }

    /// The once-a-second work: closes the events/s sample and refreshes the counters. Asks for a
    /// frame only when something visible changed.
    pub fn spawn_ticker(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("ticker".into())
            .spawn(move || {
                let mut last_gen = 0;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let generation = {
                        let mut g = lock(&me.shared);
                        g.tick();
                        g.generation()
                    };
                    let running = me.capture.lock().is_ok_and(|g| g.is_some());
                    let mut changed = generation != last_gen;
                    last_gen = generation;
                    if running
                        && let Ok(g) = me.capture.lock()
                        && let Some(c) = g.as_ref()
                    {
                        let new = LiveStats {
                            drops: c.counters().snapshot().channel_drops,
                            etw_lost: etw_core::session::query_session_by_name(
                                tracer_capture::SESSION_NAME,
                            )
                            .ok()
                            .flatten()
                            .map_or(0, |e| u64::from(e.events_lost)),
                        };
                        if let Ok(mut s) = me.stats.lock() {
                            changed |= (s.drops, s.etw_lost) != (new.drops, new.etw_lost);
                            s.drops = new.drops;
                            s.etw_lost = new.etw_lost;
                        }
                    }
                    if changed {
                        me.repaint.request();
                    }
                }
            });
    }

    /// Stops everything (window closed). Blocks until the ETW session is stopped.
    pub fn shutdown(self: &Arc<Self>) {
        let first = !self.stop_feed.swap(true, Relaxed);
        self.stop_capture(true);
        if first && let Some(b) = &self.bench {
            b.milestone("exit", "");
        }
    }
}
