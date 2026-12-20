//! First-run guide, Help menu, empty states and "Pick a window" (M7.1 step 5).

use super::keys::SHORTCUTS;
use super::{App, Phase, floating, number};
use crate::crosshair::{self, Picked};
use crate::theme;
use eframe::egui::{self, Align2, RichText};
use std::sync::{Arc, Mutex};
use tracer_view::lock;

/// (title, text) of the four tour steps.
pub const TOUR: [(&str, &str); 4] = [
    (
        "Choose a program to watch",
        "Click ⌖ and then click any window on your screen, pick a program from the list, or type a program name such as notepad.exe. Spyglass shows what that program does to your files and settings.",
    ),
    (
        "Start capture",
        "Press Start capture (Ctrl+E). Windows asks once for administrator permission, because watching other programs needs it. Spyglass only observes: it never changes or blocks anything.",
    ),
    (
        "Read the activity strip",
        "The strip shows the last minute, one line per program. Hot colors mean busy, dark means quiet. Click a moment to jump the table to it.",
    ),
    (
        "Right-click any row",
        "Filter what you see, find the file in Explorer, copy it, or check the program online. Every filter you add shows up as a chip you can remove, and Ctrl+Z undoes the last change.",
    ),
];

/// Picking a window runs on a worker; its answer lands here.
pub type PickBox = Arc<Mutex<Option<Picked>>>;

/// Plain words for the errors people can actually fix.
pub fn plain_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("already_exists") || lower.contains("already exists") {
        "Another capture is already running. Close the other Spyglass window, or run spyglass --cleanup, then try again.".to_owned()
    } else if lower.contains("no_system_resources") || lower.contains("too many") {
        "Windows has no room for another tracing session. Stop other tracing tools (or run spyglass --cleanup) and try again.".to_owned()
    } else if lower.contains("access") && lower.contains("denied") {
        "Windows refused permission. Start the capture again and approve the administrator prompt."
            .to_owned()
    } else {
        format!(
            "{raw} Try Start capture again; if it keeps happening, run spyglass --cleanup in an administrator terminal."
        )
    }
}

impl App {
    pub(super) fn help_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Help", |ui| {
            if ui.button("Show the tour again").clicked() {
                self.tour = Some(0);
                ui.close();
            }
            if ui.button("Camera and microphone history").clicked() {
                self.privacy_open = true;
                ui.close();
            }
            if ui.button("What the icons mean").clicked() {
                self.legend_open = true;
                ui.close();
            }
            ui.menu_button("Keyboard shortcuts", |ui| {
                egui::Grid::new("shortcuts").num_columns(2).show(ui, |ui| {
                    for (keys, what) in SHORTCUTS {
                        ui.label(RichText::new(keys).font(theme::mono_font()));
                        ui.label(what);
                        ui.end_row();
                    }
                });
            });
        });
    }

    /// The four-step guide: a card in the middle of the window, skippable at every step.
    pub(super) fn tour_window(&mut self, ctx: &egui::Context) {
        let Some(step) = self.tour else { return };
        let (title, text) = TOUR[step.min(TOUR.len() - 1)];
        let last = step + 1 >= TOUR.len();
        let mut next: Option<Option<usize>> = None;
        egui::Window::new("Welcome to Spyglass")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(floating(22, 18))
            .show(ctx, |ui| {
                ui.set_width(430.0);
                ui.label(
                    RichText::new(format!("Step {} of {}", step + 1, TOUR.len()))
                        .color(theme::dim()),
                );
                ui.add_space(4.0);
                ui.label(RichText::new(title).font(theme::bold_font(18.0)));
                ui.add_space(6.0);
                ui.label(text);
                if last {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Frosted glass").font(theme::bold_font(14.0)));
                    self.frost_choices(ui);
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.button("Skip tour").clicked() {
                        next = Some(None);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(if last { "Done" } else { "Next" }).clicked() {
                            next = Some(if last { None } else { Some(step + 1) });
                        }
                        if step > 0 && ui.button("Back").clicked() {
                            next = Some(Some(step - 1));
                        }
                    });
                });
            });
        if let Some(n) = next {
            self.tour = n;
            if n.is_none() {
                self.tour_done = true;
            }
        }
    }

    /// Starts "Pick a window": the next click on any other window chooses its program.
    pub(super) fn start_pick(&mut self) {
        if self.picking {
            return;
        }
        self.picking = true;
        let outbox = Arc::clone(&self.pick_box);
        let repaint = Arc::clone(&self.engine.repaint);
        let _ = std::thread::Builder::new()
            .name("pick-window".into())
            .spawn(move || {
                let r = crosshair::pick(std::process::id());
                if let Ok(mut o) = outbox.lock() {
                    *o = Some(r);
                }
                repaint.request();
            });
    }

    /// Applies the answer of a finished pick and draws the hint while one is running.
    pub(super) fn pick_ui(&mut self, ctx: &egui::Context) {
        let done = self.pick_box.lock().ok().and_then(|mut o| o.take());
        if let Some(r) = done {
            self.picking = false;
            match r {
                Picked::Program { name } => {
                    let mut t = self.snap.targets.clone();
                    if !t.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                        t.push(name);
                    }
                    self.engine.set_targets(t);
                }
                Picked::Cancelled => {}
                Picked::TimedOut => {
                    if let Ok(mut n) = self.engine.notice.lock() {
                        *n = "No window was clicked, so no program was chosen.".to_owned();
                    }
                }
            }
        }
        if self.picking {
            egui::Window::new("Pick a window")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_TOP, [0.0, 70.0])
                .frame(floating(18, 12))
                .show(ctx, |ui| {
                    ui.label("Click any window on your screen to watch its program. Esc cancels.");
                });
        }
    }

    /// What the table area shows instead of an empty table. Returns true when it drew something.
    pub(super) fn empty_state(&mut self, ui: &mut egui::Ui) -> bool {
        let stored = self.stats_snap.0.stored;
        let visible = lock(&self.engine.shared).visible_len();
        let phase = self.engine.phase();
        let recording = matches!(phase, Phase::Running);
        let idle = matches!(
            phase,
            Phase::Idle | Phase::Stopped | Phase::DeclinedUac | Phase::Failed(_)
        );
        if stored > 0 && visible > 0 {
            return false;
        }
        let targets = self.snap.targets.clone();
        let mut drew = true;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.28).max(20.0));
            if stored > 0 {
                ui.label(
                    RichText::new("Nothing to show with these settings")
                        .font(theme::bold_font(18.0)),
                );
                ui.add_space(6.0);
                let why = if self.simple {
                    "Simple mode hides routine activity (paging I/O, unresolved events, successful key opens), and any filters you set apply too."
                } else {
                    "Your filters, the kind buttons or the search text hide everything recorded so far."
                };
                ui.label(
                    RichText::new(format!("{} events are recorded. {why}", number(stored as u64)))
                        .color(theme::dim()),
                );
                ui.add_space(10.0);
                if ui.button("Show everything").clicked() {
                    // Every filter, flag and kind back to "all", in Advanced so nothing stays hidden.
                    self.query_text.clear();
                    self.engine.set_query("");
                    self.set_simple(false);
                    self.rules_undo.clear();
                    self.engine.edit_filter(|f| {
                        f.rules = Default::default();
                        f.kinds = tracer_view::KindSet::ALL;
                        f.failures_only = false;
                        f.show_ok_open_key = true;
                        f.show_paging = true;
                        f.hide_unresolved = false;
                    });
                }
            } else if recording {
                let who = if targets.is_empty() {
                    "any program".to_owned()
                } else {
                    targets.join(", ")
                };
                ui.label(
                    RichText::new(format!("Waiting for {who} to do something…"))
                        .font(theme::bold_font(18.0)),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("New activity appears here as it happens.").color(theme::dim()),
                );
            } else if idle && targets.is_empty() {
                ui.label(RichText::new("Choose a program to watch").font(theme::bold_font(20.0)));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("See which files and settings a program touches.")
                        .color(theme::dim()),
                );
                ui.add_space(14.0);
                crate::responsive::centered_row(ui, |ui| {
                    if ui.button("Pick a window").clicked() {
                        self.start_pick();
                    }
                    if ui.button("Choose from list").clicked() {
                        self.picker_open = true;
                        self.engine.load_processes();
                    }
                    if ui.button("Type a name").clicked() {
                        self.adding_target = true;
                    }
                });
                ui.add_space(10.0);
                if ui.link("or watch all programs").clicked() {
                    self.toggle_capture();
                }
            } else if idle {
                ui.label(
                    RichText::new(format!("Ready to watch {}", targets.join(", ")))
                        .font(theme::bold_font(18.0)),
                );
                ui.add_space(10.0);
                if ui.button("Start capture").clicked() {
                    self.toggle_capture();
                }
            } else {
                drew = false;
            }
        });
        drew
    }
}
