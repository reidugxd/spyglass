//! The window. S3 skeleton: top bar (start/stop/pause/clear + state), a plain scrolling list of the
//! newest events (S4 replaces it with the cached, allocation-free table), status bar.

use crate::engine::{Engine, Phase};
use crate::table::Table;
use crate::theme;
use eframe::egui::{self, RichText};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracer_view::lock;

pub struct App {
    engine: Arc<Engine>,
    started: Instant,
    quit_after: Option<Duration>,
    frames: u64,
    minimize_first: bool,
    table: Table,
}

impl App {
    pub fn new(
        engine: Arc<Engine>,
        started: Instant,
        quit_after: Option<Duration>,
        minimize_first: bool,
    ) -> Self {
        App {
            engine,
            started,
            quit_after,
            frames: 0,
            minimize_first,
            table: Table::new(),
        }
    }

    fn phase_badge(&self, ui: &mut egui::Ui) {
        let (text, color) = match self.engine.phase() {
            Phase::Idle => ("not capturing".to_owned(), theme::DIM),
            Phase::Starting => ("starting…".to_owned(), theme::WARN),
            Phase::WaitingForUac => ("waiting for the administrator prompt…".to_owned(), theme::WARN),
            Phase::Running => ("● capturing".to_owned(), theme::OK),
            Phase::Failed(e) => (e, theme::FAIL),
            Phase::DeclinedUac => (
                "Administrator rights were declined; capture needs them. Everything else still works.".to_owned(),
                theme::FAIL,
            ),
            Phase::Stopped => ("stopped".to_owned(), theme::DIM),
            Phase::Synthetic(eps) => (format!("● synthetic feed, {eps} events/s"), theme::ACCENT),
            Phase::Preloading { done, total } => {
                (format!("loading synthetic events {done}/{total}…"), theme::WARN)
            }
        };
        ui.label(RichText::new(text).color(color));
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let phase = self.engine.phase();
        let capturing = matches!(
            phase,
            Phase::Starting | Phase::Running | Phase::WaitingForUac
        );
        let synthetic = matches!(phase, Phase::Synthetic(_) | Phase::Preloading { .. });
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            if !synthetic {
                if capturing {
                    if ui.button("Stop").clicked() {
                        self.engine.stop_capture(false);
                    }
                } else if ui.button("Start capture").clicked() {
                    if self.engine.elevated {
                        self.engine.start_capture();
                    } else {
                        self.engine.relaunch_elevated();
                    }
                }
            }
            let paused = lock(&self.engine.shared).is_paused();
            if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
                let mut g = lock(&self.engine.shared);
                g.toggle_pause();
                self.engine.repaint.set_paused(g.is_paused());
            }
            if ui.button("Clear").clicked() {
                lock(&self.engine.shared).clear();
            }
            ui.separator();
            self.phase_badge(ui);
            if !self.engine.elevated && !synthetic {
                ui.separator();
                ui.label(RichText::new("not elevated").color(theme::DIM));
            }
        });
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        let (stored, evicted, bytes, budget, seen, eps, paused, arrived) = {
            let mut g = lock(&self.engine.shared);
            let s = g.snapshot(0);
            (
                s.stored,
                s.evicted,
                s.store_bytes,
                s.store_budget,
                s.total_seen,
                s.eps_now,
                s.paused,
                s.arrived_while_paused,
            )
        };
        let stats = self.engine.stats.lock().map(|s| *s).unwrap_or_default();
        let ram =
            etw_core::winutil::memory_info().map_or(0.0, |m| m.working_set as f64 / 1048576.0);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(format!("{stored} events stored"));
            if evicted > 0 {
                ui.label(RichText::new(format!("{evicted} oldest evicted")).color(theme::WARN));
            }
            ui.label(format!(
                "store {:.0}/{:.0} MB",
                bytes as f64 / 1048576.0,
                budget as f64 / 1048576.0
            ));
            ui.label(format!("{seen} seen"));
            ui.label(format!("{eps} events/s"));
            if paused {
                ui.label(RichText::new(format!("paused (+{arrived} arrived)")).color(theme::WARN));
            }
            let lost = stats.drops + stats.etw_lost;
            let color = if lost > 0 { theme::FAIL } else { theme::DIM };
            ui.label(
                RichText::new(format!(
                    "drops {} / ETW lost {}",
                    stats.drops, stats.etw_lost
                ))
                .color(color),
            );
            ui.label(RichText::new(format!("RAM {ram:.0} MB")).color(theme::DIM));
        });
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // egui may run several passes per frame (a layout that changed asks for another one): the
        // frame is counted, timed and spaced on its first pass only.
        let first_pass = ui.ctx().current_pass_index() == 0;
        if first_pass {
            self.engine.repaint.frame_started();
        }
        self.frames += 1;
        if let Some(b) = &self.engine.bench {
            if self.frames == 1 {
                b.milestone("first_frame", "");
            } else if self.frames == 2 {
                // The first frame has been presented by the time the second one begins.
                b.milestone("second_frame_start", "");
            }
            b.ui_call();
            if first_pass {
                b.frame(frame.info().cpu_usage);
            }
        }
        if std::mem::take(&mut self.minimize_first) {
            ui.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if let Some(q) = self.quit_after {
            let elapsed = self.started.elapsed();
            if elapsed >= q {
                ui.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                // Measurement aid only: lets an otherwise idle window close itself on time.
                ui.request_repaint_after(q - elapsed);
            }
        }
        egui::Panel::top("bar").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        let shared = Arc::clone(&self.engine.shared);
        egui::CentralPanel::default().show(ui, |ui| self.table.show(ui, &shared));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.shutdown();
    }
}
