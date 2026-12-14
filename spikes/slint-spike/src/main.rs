//! slint spike: 1M-row virtualized ListView + 10k events/s live feed, self-measuring.
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

slint::slint! {
    import { ListView } from "std-widgets.slint";
    export struct RowData { time: string, proc: string, kind: string, op: string, path: string, fail: bool }
    export component Main inherits Window {
        title: "slint spike";
        preferred-width: 1200px;
        preferred-height: 700px;
        in property <[RowData]> rows;
        in-out property <length> vy <=> lv.viewport-y;
        out property <length> view-height <=> lv.height;
        VerticalLayout {
            Text { text: rows.length + " rows   (spike)"; height: 20px; }
            lv := ListView {
                for r in rows : Rectangle {
                    height: 18px;
                    HorizontalLayout {
                        spacing: 8px;
                        Text { text: r.time; width: 100px; }
                        Text { text: r.proc; width: 130px; }
                        Text { text: r.kind; width: 50px; }
                        Text { text: r.op; width: 80px; }
                        Text { text: r.path; color: r.fail ? #ff4040 : #dddddd; overflow: elide; }
                    }
                }
            }
        }
    }
}

const PROCS: [&str; 6] = ["Discord.exe", "chrome.exe", "explorer.exe", "MsMpEng.exe", "svchost.exe", "code.exe"];
const KINDS: [&str; 4] = ["file", "reg", "image", "proc"];
const OPS: [&str; 8] = ["Open", "Read", "Write", "Create", "SetValue", "OpenKey", "Load", "Delete"];
const PRELOAD: usize = 1_000_000;
const FEED_PER_SEC: usize = 10_000;
const ROW_H: f32 = 18.0;

#[derive(Clone, Copy)]
struct Row {
    t: u32,
    proc_: u8,
    kind: u8,
    op: u8,
    fail: bool,
    path: u32,
}

fn row(i: usize) -> Row {
    let h = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    Row { t: i as u32, proc_: (h >> 8) as u8 % 6, kind: (h >> 16) as u8 % 4, op: (h >> 24) as u8 % 8, fail: (h >> 32) % 11 == 0, path: ((h >> 40) % 20_000) as u32 }
}

struct Big {
    rows: Arc<Mutex<Vec<Row>>>,
    shown: std::cell::Cell<usize>,
    notify: ModelNotify,
}

impl Model for Big {
    type Data = RowData;
    fn row_count(&self) -> usize {
        self.shown.get()
    }
    fn row_data(&self, i: usize) -> Option<RowData> {
        let x = *self.rows.lock().unwrap().get(i)?;
        Some(RowData {
            time: SharedString::from(format!("{:02}:{:02}:{:02}.{:03}", x.t / 3_600_000 % 24, x.t / 60_000 % 60, x.t / 1000 % 60, x.t % 1000)),
            proc: SharedString::from(format!("{}:{}", PROCS[x.proc_ as usize], 1000 + x.proc_ as u32 * 111)),
            kind: KINDS[x.kind as usize].into(),
            op: OPS[x.op as usize].into(),
            path: SharedString::from(format!(
                "C:\\Users\\someone\\AppData\\Roaming\\discord\\Cache\\f_{:06x}{}",
                x.path,
                if x.fail { "  OBJECT_NAME_NOT_FOUND" } else { "" }
            )),
            fail: x.fail,
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn main() {
    let start = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let scroll_mode = args.iter().any(|a| a == "scroll");
    let secs = args.iter().filter_map(|a| a.parse::<u64>().ok()).next().unwrap_or(30);

    let rows = Arc::new(Mutex::new(Vec::<Row>::new()));
    {
        let rows = rows.clone();
        std::thread::spawn(move || {
            {
                let mut g = rows.lock().unwrap();
                g.reserve(PRELOAD + 1_000_000);
                g.extend((0..PRELOAD).map(row));
            }
            let mut i = PRELOAD;
            loop {
                std::thread::sleep(Duration::from_millis(16));
                let n = FEED_PER_SEC * 16 / 1000;
                let mut g = rows.lock().unwrap();
                g.extend((i..i + n).map(row));
                i += n;
            }
        });
    }

    let ui = Main::new().unwrap();
    let model = Rc::new(Big { rows: rows.clone(), shown: std::cell::Cell::new(0), notify: ModelNotify::default() });
    ui.set_rows(ModelRc::from(model.clone()));

    // Frame times from the renderer (BeforeRendering ticks).
    let frames: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let first_frame: Arc<Mutex<Option<f64>>> = Arc::new(Mutex::new(None));
    {
        let (frames, first_frame) = (frames.clone(), first_frame.clone());
        let r = ui.window().set_rendering_notifier(move |state, _| {
            if let slint::RenderingState::BeforeRendering = state {
                let mut f = first_frame.lock().unwrap();
                if f.is_none() {
                    *f = Some(start.elapsed().as_secs_f64() * 1000.0);
                }
                frames.lock().unwrap().push(Instant::now());
            }
        });
        if let Err(e) = r {
            eprintln!("no rendering notifier: {e:?}");
        }
    }

    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    let model2 = model.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(if scroll_mode { 8 } else { 33 }), move || {
        let Some(ui) = weak.upgrade() else { return };
        let elapsed = start.elapsed().as_secs_f64();
        let total = model2.rows.lock().unwrap().len();
        let old = model2.shown.get();
        if total > old {
            model2.shown.set(total);
            model2.notify.row_added(old, total - old);
        }
        let sweeping = scroll_mode && elapsed > 6.0;
        let pos = if sweeping { ((elapsed - 6.0) * 25_000.0) as usize % total.max(1) } else { total.saturating_sub(1) };
        let vh = ui.get_view_height();
        let y = if sweeping { -(pos as f32 * ROW_H) } else { -((total as f32 * ROW_H) - vh).max(0.0) };
        ui.set_vy(y);
        if elapsed >= secs as f64 {
            let fr = frames.lock().unwrap();
            let mut v: Vec<f32> = fr.windows(2).filter(|w| (w[0] - start).as_secs_f64() > 8.0).map(|w| (w[1] - w[0]).as_secs_f32() * 1000.0).collect();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let q = |p: f64| v.get(((v.len() as f64 * p) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0);
            println!(
                "RESULT toolkit=slint mode={} first_frame_ms={:.0} rows={} frames={} p50_ms={:.1} p95_ms={:.1} max_ms={:.1}",
                if scroll_mode { "scroll" } else { "live" },
                first_frame.lock().unwrap().unwrap_or(0.0),
                total,
                v.len(),
                q(0.5),
                q(0.95),
                v.last().copied().unwrap_or(0.0)
            );
            let _ = slint::quit_event_loop();
        }
    });
    ui.run().unwrap();
}
