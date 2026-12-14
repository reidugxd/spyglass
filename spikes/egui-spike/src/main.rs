//! egui/eframe spike: 1M-row virtualized table + 10k events/s live feed, self-measuring.
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

struct App {
    rows: Arc<Mutex<Vec<Row>>>,
    start: Instant,
    scroll_mode: bool,
    secs: u64,
    last_frame: Option<Instant>,
    frame_ms: Vec<f32>,
    first_frame_ms: Option<f64>,
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _f: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        let now = Instant::now();
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(self.start.elapsed().as_secs_f64() * 1000.0);
        }
        let elapsed = self.start.elapsed().as_secs_f64();
        if let Some(l) = self.last_frame
            && elapsed > 8.0
        {
            self.frame_ms.push((now - l).as_secs_f32() * 1000.0);
        }
        self.last_frame = Some(now);
        if elapsed >= self.secs as f64 {
            self.report();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let (n, snapshot_len) = {
            let g = self.rows.lock().unwrap();
            (g.len(), g.len())
        };
        let sweeping = self.scroll_mode && elapsed > 6.0;
        egui::CentralPanel::default().show_inside(root, |ui| {
            ui.label(format!("{} rows   (spike)", snapshot_len));
            let mut tb = TableBuilder::new(ui)
                .striped(true)
                .column(Column::exact(100.0))
                .column(Column::exact(130.0))
                .column(Column::exact(50.0))
                .column(Column::exact(80.0))
                .column(Column::remainder())
                .min_scrolled_height(0.0);
            if sweeping {
                let pos = ((elapsed - 6.0) * 25_000.0) as usize % n.max(1);
                tb = tb.animate_scrolling(false).scroll_to_row(pos, Some(egui::Align::TOP));
            } else {
                tb = tb.stick_to_bottom(true);
            }
            tb.header(20.0, |mut h| {
                for t in ["time", "process", "kind", "op", "path"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                let g = self.rows.lock().unwrap();
                body.rows(ROW_H, g.len(), |mut r| {
                    let x = g[r.index()];
                    r.col(|ui| {
                        ui.label(format!("{:02}:{:02}:{:02}.{:03}", x.t / 3_600_000 % 24, x.t / 60_000 % 60, x.t / 1000 % 60, x.t % 1000));
                    });
                    r.col(|ui| {
                        ui.label(format!("{}:{}", PROCS[x.proc_ as usize], 1000 + x.proc_ as u32 * 111));
                    });
                    r.col(|ui| {
                        ui.label(KINDS[x.kind as usize]);
                    });
                    r.col(|ui| {
                        ui.label(OPS[x.op as usize]);
                    });
                    r.col(|ui| {
                        let p = format!("C:\\Users\\someone\\AppData\\Roaming\\discord\\Cache\\f_{:06x}", x.path);
                        if x.fail {
                            ui.colored_label(egui::Color32::RED, format!("{p}  OBJECT_NAME_NOT_FOUND"));
                        } else {
                            ui.label(p);
                        }
                    });
                });
            });
        });
        if self.scroll_mode {
            // Capped at 60 fps so CPU is comparable with slint (which is vsync-limited).
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }
}

impl App {
    fn report(&mut self) {
        let mut v = self.frame_ms.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |p: f64| v.get(((v.len() as f64 * p) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0);
        println!(
            "RESULT toolkit=egui mode={} first_frame_ms={:.0} rows={} frames={} p50_ms={:.1} p95_ms={:.1} max_ms={:.1}",
            if self.scroll_mode { "scroll" } else { "live" },
            self.first_frame_ms.unwrap_or(0.0),
            self.rows.lock().unwrap().len(),
            v.len(),
            q(0.5),
            q(0.95),
            v.last().copied().unwrap_or(0.0)
        );
    }
}

fn main() -> eframe::Result {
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
            let tick = Duration::from_millis(16);
            loop {
                std::thread::sleep(tick);
                let n = FEED_PER_SEC * 16 / 1000;
                let mut g = rows.lock().unwrap();
                g.extend((i..i + n).map(row));
                i += n;
            }
        });
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1200.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "egui spike",
        opts,
        Box::new(move |_cc| Ok(Box::new(App { rows, start, scroll_mode, secs, last_frame: None, frame_ms: Vec::new(), first_frame_ms: None }))),
    )
}
