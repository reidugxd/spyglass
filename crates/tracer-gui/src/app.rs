//! The window: target bar, thermal strip, filter row, event table with an optional details drawer,
//! and a status bar of separate segments. Layout only: every colour, size and glyph comes from
//! `theme`, every action goes through `engine`.

use crate::engine::{Engine, Phase, now_filetime};
use crate::strip::Strip;
use crate::table::Table;
use crate::{savedialog, theme};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Sense, TextEdit, vec2};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use theme::P;
use tracer_engine::model::Kind;
use tracer_view::lock;

const KINDS: [(Kind, &str); 4] = [
    (Kind::Process, "processes"),
    (Kind::Image, "images (DLLs)"),
    (Kind::File, "files"),
    (Kind::Registry, "registry"),
];
const STORE_PRESETS_MB: [usize; 3] = [64, 150, 512];

pub struct App {
    engine: Arc<Engine>,
    frames: u64,
    minimize_first: bool,
    table: Table,
    strip: Strip,
    frozen_now: Option<i64>,
    details_open: bool,
    details_seq: Option<u64>,
    details_text: String,
    adding_target: bool,
    target_text: String,
    picker_open: bool,
    legend_open: bool,
    picker_filter: String,
    query_text: String,
    at_bottom: bool,
}

fn bar(fill: Color32, x: i8, y: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(x, y))
}

/// A toggle that reads as one: raised when off, a control tone when on.
fn toggle(ui: &mut egui::Ui, on: bool, text: impl Into<egui::WidgetText>) -> bool {
    let fill = if on { P.control_hover } else { P.raised };
    ui.add(egui::Button::new(text).fill(fill)).clicked()
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl App {
    pub fn new(
        engine: Arc<Engine>,
        minimize_first: bool,
        legend_open: bool,
        strip_detail: bool,
    ) -> Self {
        App {
            engine,
            frames: 0,
            minimize_first,
            table: Table::new(),
            strip: {
                let mut s = Strip::new();
                s.detail = strip_detail;
                s
            },
            frozen_now: None,
            details_open: false,
            details_seq: None,
            details_text: String::new(),
            adding_target: false,
            target_text: String::new(),
            picker_open: false,
            legend_open,
            picker_filter: String::new(),
            query_text: String::new(),
            at_bottom: true,
        }
    }

    // ---- target bar ------------------------------------------------------------------------

    fn state_text(&self, ui: &mut egui::Ui) {
        let phase = self.engine.phase();
        let timer = self.engine.recording_for().map(clock).unwrap_or_default();
        let (text, color) = match &phase {
            Phase::Idle => ("Not capturing".to_owned(), P.secondary),
            Phase::Starting => ("Starting…".to_owned(), P.secondary),
            Phase::WaitingForUac => (
                "Waiting for administrator approval…".to_owned(),
                P.secondary,
            ),
            Phase::Running => (format!("Recording {timer}"), P.text),
            Phase::Failed(e) => (e.clone(), P.text),
            Phase::DeclinedUac => (
                "Administrator approval was declined. Capture needs it; the rest still works."
                    .to_owned(),
                P.secondary,
            ),
            Phase::Stopped => ("Stopped".to_owned(), P.secondary),
            Phase::Synthetic(_) if self.engine.demo => (format!("Recording {timer}"), P.text),
            Phase::Synthetic(_) => (format!("Synthetic feed {timer}"), P.text),
            Phase::Preloading { done, total } => (
                format!(
                    "Loading {} of {} events…",
                    number(*done as u64),
                    number(*total as u64)
                ),
                P.secondary,
            ),
        };
        // Added from the right: the text first, so the dot ends up to its left.
        ui.label(RichText::new(text).color(color).font(theme::mono_font()));
        if matches!(phase, Phase::Running | Phase::Synthetic(_)) {
            ui.label(RichText::new("●").color(P.accent));
        }
    }

    fn target_bar(&mut self, ui: &mut egui::Ui) {
        let phase = self.engine.phase();
        let capturing = matches!(
            phase,
            Phase::Starting | Phase::Running | Phase::WaitingForUac
        );
        let synthetic = matches!(phase, Phase::Synthetic(_) | Phase::Preloading { .. });
        ui.horizontal(|ui| {
            if ui
                .button(RichText::new("⌖").font(theme::mono_font()))
                .on_hover_text("Pick a running process")
                .clicked()
            {
                self.picker_open = true;
                self.engine.load_processes();
            }
            let targets = self
                .engine
                .targets
                .lock()
                .map(|t| t.clone())
                .unwrap_or_default();
            let mut remove = None;
            for (i, t) in targets.iter().enumerate() {
                ui.label(RichText::new(t).font(theme::bold_font(14.0)));
                if ui
                    .add(egui::Button::new(RichText::new("✕").color(P.secondary)).frame(false))
                    .on_hover_text("Remove this target")
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.add_space(6.0);
            }
            if let Some(i) = remove {
                let mut t = targets.clone();
                t.remove(i);
                self.engine.set_targets(t);
            }
            if self.adding_target {
                let edit = ui.add(
                    TextEdit::singleline(&mut self.target_text)
                        .hint_text("Process name or PID")
                        .desired_width(190.0)
                        .font(theme::mono_font()),
                );
                if !edit.has_focus() && !edit.lost_focus() {
                    edit.request_focus();
                }
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if enter {
                    let name = self.target_text.trim().to_owned();
                    if !name.is_empty() && !targets.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                        let mut t = targets.clone();
                        t.push(name);
                        self.engine.set_targets(t);
                    }
                }
                if enter || escape || edit.lost_focus() {
                    self.adding_target = false;
                    self.target_text.clear();
                }
            } else if ui.button("Add target").clicked() {
                self.adding_target = true;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if capturing {
                    if ui.button("Stop").clicked() {
                        self.engine.stop_capture(false);
                    }
                } else if !synthetic && ui.button("Start capture").clicked() {
                    if self.engine.elevated {
                        self.engine.start_capture();
                    } else {
                        self.engine.relaunch_elevated();
                    }
                }
                let paused = lock(&self.engine.shared).is_paused();
                if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
                    let mut g = lock(&self.engine.shared);
                    g.toggle_pause();
                    self.engine.repaint.set_paused(g.is_paused());
                }
                ui.add_space(8.0);
                self.state_text(ui);
            });
        });
    }

    // ---- filter row ------------------------------------------------------------------------

    fn filter_row(&mut self, ui: &mut egui::Ui) {
        let (kinds, failures_only, show_ok, show_paging, hide_unresolved) = {
            let g = lock(&self.engine.shared);
            let f = g.filter();
            (
                f.kinds,
                f.failures_only,
                f.show_ok_open_key,
                f.show_paging,
                f.hide_unresolved,
            )
        };
        ui.horizontal(|ui| {
            for (kind, name) in KINDS {
                let on = kinds.contains(kind);
                let glyph = RichText::new(theme::kind_icon(kind).glyph())
                    .font(theme::icon_font(17.0))
                    .color(if on {
                        theme::kind_color(kind)
                    } else {
                        P.secondary
                    });
                let button = egui::Button::new(glyph)
                    .min_size(vec2(30.0, 24.0))
                    .fill(if on { P.control } else { P.raised });
                let tip = if on {
                    format!("Hide {name}")
                } else {
                    format!("Show {name}")
                };
                if ui.add(button).on_hover_text(tip).clicked() {
                    self.engine.toggle_kind(kind);
                }
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(theme::Icon::Question.glyph())
                            .font(theme::icon_font(15.0))
                            .color(P.secondary),
                    )
                    .min_size(vec2(26.0, 24.0))
                    .fill(if self.legend_open {
                        P.control_hover
                    } else {
                        P.raised
                    }),
                )
                .on_hover_text("What the icons mean")
                .clicked()
            {
                self.legend_open = !self.legend_open;
            }
            ui.add_space(8.0);
            let edit = ui.add(
                TextEdit::singleline(&mut self.query_text)
                    .hint_text("Path contains")
                    .desired_width(240.0)
                    .font(theme::mono_font()),
            );
            if edit.changed() {
                self.engine.set_query(&self.query_text);
            }
            ui.add_space(8.0);
            let label = if failures_only {
                RichText::new(format!("{} Failures only", theme::FAIL_MARK)).color(P.fail)
            } else {
                RichText::new("Failures only")
            };
            if toggle(ui, failures_only, label) {
                self.engine.set_failures_only(!failures_only);
            }
            // The secondary switches sit in the row when it is wide enough; otherwise they move
            // into one menu so nothing collides with the buttons on the right.
            let switches = [
                ("Successful key opens", show_ok),
                ("Show paging I/O", show_paging),
                ("Hide unresolved", hide_unresolved),
            ];
            let mut flipped = None;
            if ui.available_width() >= 625.0 {
                for (i, (name, on)) in switches.iter().enumerate() {
                    if toggle(ui, *on, *name) {
                        flipped = Some(i);
                    }
                }
            } else {
                ui.menu_button("More filters", |ui| {
                    for (i, (name, on)) in switches.iter().enumerate() {
                        let mut v = *on;
                        if ui.checkbox(&mut v, *name).changed() {
                            flipped = Some(i);
                        }
                    }
                });
            }
            match flipped {
                Some(0) => self.engine.set_show_ok_open_key(!show_ok),
                Some(1) => self.engine.set_show_paging(!show_paging),
                Some(2) => self.engine.set_hide_unresolved(!hide_unresolved),
                _ => {}
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toggle(ui, self.details_open, "Details") {
                    self.details_open = !self.details_open;
                }
                ui.menu_button("Export…", |ui| {
                    for (filtered, text) in
                        [(true, "The filtered view"), (false, "Everything stored")]
                    {
                        if ui.button(text).clicked() {
                            let engine = Arc::clone(&self.engine);
                            std::thread::spawn(move || {
                                if let Some(path) = savedialog::save_jsonl("spyglass-trace.jsonl") {
                                    engine.export(filtered, path);
                                }
                            });
                            ui.close();
                        }
                    }
                });
                if ui.button("Clear").clicked() {
                    lock(&self.engine.shared).clear();
                    self.table.selected = None;
                    self.strip.marker = None;
                }
                if !self.at_bottom && ui.button("Jump to latest").clicked() {
                    self.table.scroll_to_end();
                    self.strip.marker = None;
                }
            });
        });
    }

    // ---- details drawer --------------------------------------------------------------------

    fn details(&mut self, ui: &mut egui::Ui) {
        if self.table.selected != self.details_seq {
            self.details_seq = self.table.selected;
            self.details_text = match self.details_seq {
                None => String::new(),
                Some(seq) => lock(&self.engine.shared)
                    .event(seq)
                    .and_then(|e| serde_json::to_string_pretty(&e).ok())
                    .unwrap_or_else(|| "This event is no longer stored.".to_owned()),
            };
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Event").font(theme::bold_font(14.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.details_text.is_empty(), egui::Button::new("Copy"))
                    .clicked()
                {
                    ui.ctx().copy_text(self.details_text.clone());
                }
            });
        });
        ui.add_space(6.0);
        if self.details_text.is_empty() {
            ui.label(RichText::new("Select an event to see its details.").color(P.secondary));
        } else {
            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&self.details_text).font(theme::mono_font()),
                        )
                        .selectable(true),
                    );
                });
        }
    }

    // ---- status bar ------------------------------------------------------------------------

    fn status_bar(&self, ui: &mut egui::Ui) {
        let stats = lock(&self.engine.shared).stats();
        let live = self.engine.stats.lock().map(|s| *s).unwrap_or_default();
        let num = |s: String| RichText::new(s).font(theme::mono_font());
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            // Each segment is its own raised block; the base shows through between them.
            let seg = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
                bar(P.raised, 10, 4).show(ui, |ui| add(ui));
            };
            seg(ui, &mut |ui| {
                ui.label(num(format!("{} events/s", number(stats.eps_now))));
            });
            seg(ui, &mut |ui| {
                ui.label(num(format!("dropped {}", number(live.drops))));
            });
            seg(ui, &mut |ui| {
                ui.label(num(format!("ETW lost {}", number(live.etw_lost))));
            });
            seg(ui, &mut |ui| {
                let mb = self.engine.store_mb.load(Relaxed);
                let text = format!(
                    "store {} / {} MB",
                    // One decimal below 10 MB, so a small store does not read as empty.
                    {
                        let m = stats.store_bytes as f64 / 1_048_576.0;
                        if m < 10.0 {
                            format!("{m:.1}")
                        } else {
                            format!("{}", m.round())
                        }
                    },
                    (stats.store_budget as f64 / 1_048_576.0).round()
                );
                ui.menu_button(num(text), |ui| {
                    ui.label(RichText::new("Event store size").color(P.secondary));
                    for preset in STORE_PRESETS_MB {
                        if ui
                            .selectable_label(mb == preset, format!("{preset} MB"))
                            .clicked()
                        {
                            self.engine.set_store_mb(preset);
                            ui.close();
                        }
                    }
                });
            });
            if stats.evicted > 0 {
                seg(ui, &mut |ui| {
                    ui.label(num(format!("{} oldest events evicted", number(stats.evicted))))
                        .on_hover_text("The store is full: the oldest events make room for new ones. A larger store keeps more.");
                });
            }
            if stats.paused {
                seg(ui, &mut |ui| {
                    ui.label(num(format!(
                        "paused, {} arrived since",
                        number(stats.arrived_while_paused)
                    )));
                });
            }
            seg(ui, &mut |ui| {
                ui.label(if self.engine.elevated {
                    "elevated"
                } else {
                    "not elevated"
                });
            });
            if self.engine.demo {
                seg(ui, &mut |ui| {
                    ui.label(RichText::new("demo data").color(P.secondary));
                });
            }
            let notice = self
                .engine
                .notice
                .lock()
                .map(|n| n.clone())
                .unwrap_or_default();
            if !notice.is_empty() {
                seg(ui, &mut |ui| {
                    ui.label(RichText::new(notice.clone()).color(P.secondary));
                });
            }
        });
    }

    // ---- legend ----------------------------------------------------------------------------

    /// Every icon with what it means, grouped by kind: the one legend the table needs.
    fn legend(&mut self, ctx: &egui::Context) {
        let mut open = self.legend_open;
        let row_icon = |ui: &mut egui::Ui, glyph: char, color: Color32| {
            ui.add_sized(
                [22.0, 18.0],
                egui::Label::new(
                    RichText::new(glyph)
                        .font(theme::icon_font(15.0))
                        .color(color),
                ),
            );
        };
        egui::Window::new("What the icons mean")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos([24.0, 150.0])
            .frame(bar(P.raised, 16, 12))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "The shape says what happened; the colour says which kind of event it is.",
                    )
                    .color(P.secondary),
                );
                ui.add_space(8.0);
                for (kind, _) in KINDS {
                    ui.horizontal(|ui| {
                        row_icon(ui, theme::kind_icon(kind).glyph(), theme::kind_color(kind));
                        ui.label(
                            RichText::new(theme::kind_words(kind)).font(theme::bold_font(14.0)),
                        );
                    });
                    for (_, op, icon, words) in theme::EVENTS.iter().filter(|e| e.0 == kind) {
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            row_icon(ui, icon.icon.glyph(), theme::icon_color(kind, icon.dim));
                            ui.allocate_ui_with_layout(
                                vec2(100.0, 18.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(theme::op_words(*op))
                                            .font(theme::mono_font()),
                                    );
                                },
                            );
                            ui.label(RichText::new(*words).color(P.secondary));
                        });
                    }
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    row_icon(ui, theme::Icon::Dot.glyph(), P.secondary);
                    ui.label(RichText::new("Any other operation").font(theme::mono_font()));
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized(
                        [22.0, 18.0],
                        egui::Label::new(RichText::new(theme::FAIL_MARK).color(P.fail)),
                    );
                    ui.label("A failed operation: its status is in the Result column, in red.");
                });
            });
        self.legend_open = open;
    }

    // ---- process picker --------------------------------------------------------------------

    fn picker(&mut self, ctx: &egui::Context) {
        let mut open = self.picker_open;
        let mut chosen: Option<String> = None;
        egui::Window::new("Pick a running process")
            .open(&mut open)
            .collapsible(false)
            .default_size([620.0, 460.0])
            .frame(bar(P.raised, 12, 10))
            .show(ctx, |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.picker_filter)
                        .hint_text("Filter by name, PID or path")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                let needle = self.picker_filter.to_ascii_lowercase();
                let Ok(guard) = self.engine.processes.lock() else {
                    return;
                };
                let Some(list) = guard.as_ref() else {
                    ui.label(RichText::new("Loading…").color(P.secondary));
                    return;
                };
                let rows: Vec<_> = list
                    .iter()
                    .filter(|p| {
                        needle.is_empty()
                            || p.name.to_ascii_lowercase().contains(&needle)
                            || p.pid.to_string().contains(&needle)
                            || p.path
                                .as_deref()
                                .is_some_and(|x| x.to_ascii_lowercase().contains(&needle))
                    })
                    .collect();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, theme::ROW_HEIGHT, rows.len(), |ui, range| {
                        for p in &rows[range] {
                            let r = ui.horizontal(|ui| {
                                ui.add_sized(
                                    [190.0, theme::ROW_HEIGHT],
                                    egui::Label::new(
                                        RichText::new(&p.name).font(theme::mono_font()),
                                    )
                                    .truncate(),
                                );
                                ui.add_sized(
                                    [60.0, theme::ROW_HEIGHT],
                                    egui::Label::new(
                                        RichText::new(p.pid.to_string())
                                            .font(theme::mono_font())
                                            .color(P.secondary),
                                    ),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(p.path.as_deref().unwrap_or(""))
                                            .font(theme::mono_font())
                                            .color(P.secondary),
                                    )
                                    .truncate(),
                                );
                            });
                            if r.response.interact(Sense::click()).clicked() {
                                chosen = Some(p.name.clone());
                            }
                        }
                    });
            });
        self.picker_open = open;
        if let Some(name) = chosen {
            let mut t = self
                .engine
                .targets
                .lock()
                .map(|t| t.clone())
                .unwrap_or_default();
            if !t.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                t.push(name);
                self.engine.set_targets(t);
            }
            self.picker_open = false;
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        P.base.to_normalized_gamma_f32()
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
                for c in ui.ctx().repaint_causes() {
                    b.cause(format!(
                        "{}:{}",
                        c.file.rsplit(['/', '\\']).next().unwrap_or(""),
                        c.line
                    ));
                }
                b.frame(frame.info().cpu_usage);
            }
        }
        if std::mem::take(&mut self.minimize_first) {
            ui.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        let shared = Arc::clone(&self.engine.shared);
        let paused = lock(&shared).is_paused();
        // A paused view is frozen, the strip included.
        let now = if paused {
            *self.frozen_now.get_or_insert_with(now_filetime)
        } else {
            self.frozen_now = None;
            now_filetime()
        };

        egui::Panel::top("targets")
            .frame(bar(P.raised, theme::BAR_PAD_X, theme::BAR_PAD_Y))
            .show_separator_line(false)
            .show(ui, |ui| self.target_bar(ui));
        let mut strip_out = Default::default();
        egui::Panel::top("strip")
            .frame(egui::Frame::new().fill(P.raised))
            .show_separator_line(false)
            .show(ui, |ui| {
                strip_out = self
                    .strip
                    .show(ui, &shared, now, self.engine.strip_pending_secs())
            });
        egui::Panel::top("filters")
            .frame(bar(P.base, theme::BAR_PAD_X, theme::BAR_PAD_Y))
            .show_separator_line(false)
            .show(ui, |ui| self.filter_row(ui));
        egui::Panel::bottom("status")
            .frame(bar(P.base, 0, 2))
            .show_separator_line(false)
            .show(ui, |ui| self.status_bar(ui));
        if self.details_open {
            egui::Panel::right("details")
                .frame(bar(P.raised, 14, 12))
                .show_separator_line(false)
                .default_size(400.0)
                .size_range(260.0..=900.0)
                .show(ui, |ui| self.details(ui));
        }
        let mut table_out = Default::default();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(P.base))
            .show(ui, |ui| table_out = self.table.show(ui, &shared));
        self.at_bottom = table_out.at_bottom;
        if let Some(ts) = strip_out.clicked {
            let row = lock(&shared).rank_for_ts(ts);
            self.table.scroll_to_row(row);
        }
        if self.picker_open {
            self.picker(ui.ctx());
        }
        if self.legend_open {
            self.legend(ui.ctx());
        }

        // Motion: only the strip. The window never asks for frames from here: a clock thread steps
        // the strip while it has heat in view, the ticker advances the recording timer.
        self.engine.strip_active.store(strip_out.active, Relaxed);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_have_thousands_separators() {
        assert_eq!(number(0), "0");
        assert_eq!(number(999), "999");
        assert_eq!(number(1_000), "1,000");
        assert_eq!(number(1_234_567), "1,234,567");
    }

    #[test]
    fn the_recording_clock_reads_mm_ss_then_h_mm_ss() {
        assert_eq!(clock(Duration::from_secs(42)), "00:42");
        assert_eq!(clock(Duration::from_secs(61)), "01:01");
        assert_eq!(clock(Duration::from_secs(3_725)), "1:02:05");
    }
}
