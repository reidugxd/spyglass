//! M8 step 4: features for everyday users. The activity feed (plain sentences, repeats collapsed),
//! "Who is writing to my disk", the "Check an app" wizard with its report card (PNG and JSONL
//! export), the Tools menu, presentation zoom and privacy mode.

use super::{App, floating, number};
use crate::theme::{self, P};
use eframe::egui::{self, Align, Layout, RichText};
use std::time::{Duration, Instant};
use tracer_engine::model::{Kind, Op};
use tracer_view::digest::{FeedItem, Report, Worth};
use tracer_view::{lock, privacy};

/// The state of the "Check an app" wizard.
pub struct Check {
    pub secs: u32,
    pub started: Option<Instant>,
    /// Start was pressed; the timer begins only when the capture really runs.
    pub waiting: bool,
    pub error: Option<String>,
    pub done: bool,
    /// We started the capture for this check, so we stop it again when the time is up.
    pub started_capture: bool,
    /// Hide the user and computer name in the exported report (on by default).
    pub hide_names: bool,
}

impl Default for Check {
    fn default() -> Self {
        Check {
            secs: 60,
            started: None,
            waiting: false,
            error: None,
            done: false,
            started_capture: false,
            hide_names: true,
        }
    }
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", number(n), if n == 1 { one } else { many })
}

/// One feed line in plain words.
pub fn feed_sentence(i: &FeedItem) -> String {
    let n = u64::from(i.count);
    let who = &i.process;
    let t = &i.target;
    match (i.kind, i.op) {
        (Kind::File, Op::Create) => format!("{who} created {} in {t}", plural(n, "file", "files")),
        (Kind::File, Op::Write) => format!("{who} wrote to {} in {t}", plural(n, "file", "files")),
        (Kind::File, Op::Delete) => format!("{who} deleted {} in {t}", plural(n, "file", "files")),
        (Kind::File, Op::Rename) => format!("{who} renamed {} in {t}", plural(n, "file", "files")),
        (Kind::Registry, Op::SetValue) => {
            format!("{who} changed {} in {t}", plural(n, "setting", "settings"))
        }
        (Kind::Registry, Op::CreateKey) => format!("{who} created a settings key {t}"),
        (Kind::Registry, _) => format!("{who} removed settings from {t}"),
        (Kind::Process, _) => format!("{who} started {t}"),
        (Kind::Network, _) => format!("{who} connected to {t}"),
        _ => format!("{who} did something with {t}"),
    }
}

fn mb(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

impl App {
    /// `--open feed|disk|check|report` (screenshots).
    pub fn open_everyday(&mut self, which: Option<&str>) {
        match which {
            Some("feed") => self.feed_open = true,
            Some("disk") => self.disk_open = true,
            Some("check") | Some("report") => {
                self.check_open = true;
                self.check.done = which == Some("report");
            }
            _ => {}
        }
    }

    /// The elevated window taking over a check the user started: `--autostart` starts the capture,
    /// the timer begins when it runs and the capture stops when the time is up.
    pub fn resume_check(&mut self, secs: u32) {
        self.check_open = true;
        self.check.secs = secs;
        self.check.waiting = true;
        self.check.started_capture = true;
    }

    /// The four Frosted glass choices (menu, Settings and the tour share this).
    pub(super) fn frost_choices(&mut self, ui: &mut egui::Ui) {
        use crate::settings::Frost;
        let mut pick = None;
        ui.horizontal(|ui| {
            for f in Frost::ALL {
                if ui.selectable_label(self.frost == f, f.name()).clicked() {
                    pick = Some(f);
                }
            }
        });
        if let Some(f) = pick {
            self.set_frost(ui.ctx(), f);
        }
        let hint = if self.frost_blocked {
            "Windows has transparency effects off (or battery saver on), so the solid theme is used."
        } else {
            "Off: solid. Mica: the wallpaper, tinted. Acrylic: a real blur. Strong: Acrylic with a lighter tint."
        };
        ui.label(RichText::new(hint).color(theme::dim()));
    }

    /// Starts the thread that sends notices to Windows while the window is minimized.
    pub fn start_notifier(&self) {
        crate::notify::spawn_watcher(
            std::sync::Arc::clone(&self.engine.shared),
            std::sync::Arc::clone(&self.toasts_flag),
        );
    }

    /// Text for people: privacy mode hides identifying parts everywhere it is shown.
    fn shown<'a>(&self, s: &'a str) -> std::borrow::Cow<'a, str> {
        privacy::apply(s)
    }

    pub(super) fn tools_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Tools", |ui| {
            if ui.button("Check an app…").clicked() {
                self.check_open = true;
                ui.close();
            }
            if ui.button("Activity feed").clicked() {
                self.feed_open = true;
                ui.close();
            }
            if ui.button("Who is writing to my disk").clicked() {
                self.disk_open = true;
                ui.close();
            }
            if ui.button("Camera, microphone and location").clicked() {
                self.privacy_open = true;
                ui.close();
            }
            ui.separator();
            let mut on = privacy::enabled();
            if ui
                .checkbox(&mut on, "Privacy mode")
                .on_hover_text("Ctrl+Shift+P. Hides your user name, computer name, account IDs and local IP addresses.")
                .changed()
            {
                self.set_privacy(on);
            }
            ui.menu_button("Frosted glass", |ui| self.frost_choices(ui));
            ui.checkbox(&mut self.toasts_on, "Pop-up notices")
                .on_hover_text("Alerts, first internet use and camera or microphone use. Info-level events never pop up.");
            ui.horizontal(|ui| {
                ui.label("Zoom");
                if ui.small_button("−").on_hover_text("Ctrl+-").clicked() {
                    self.set_zoom(self.zoom - 0.1);
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
                if ui.small_button("+").on_hover_text("Ctrl+=").clicked() {
                    self.set_zoom(self.zoom + 0.1);
                }
                if ui.small_button("Reset").on_hover_text("Ctrl+0").clicked() {
                    self.set_zoom(1.0);
                }
            });
        });
    }

    pub fn set_privacy(&mut self, on: bool) {
        privacy::set_enabled(on);
        self.table.invalidate_text();
        self.details_seq = None; // rebuild the details text
    }

    pub(super) fn set_zoom(&mut self, z: f32) {
        self.zoom = ((z * 10.0).round() / 10.0).clamp(0.7, 2.0);
        self.zoom_dirty = true;
    }

    /// Ctrl+= / Ctrl+- / Ctrl+0 and Ctrl+Shift+P (these work even while typing).
    pub(super) fn everyday_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let (plus, minus, zero, p) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Equals)
                    || i.consume_key(Modifiers::COMMAND, Key::Plus)
                    || i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Equals),
                i.consume_key(Modifiers::COMMAND, Key::Minus),
                i.consume_key(Modifiers::COMMAND, Key::Num0),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::P),
            )
        });
        if plus {
            self.set_zoom(self.zoom + 0.1);
        }
        if minus {
            self.set_zoom(self.zoom - 0.1);
        }
        if zero {
            self.set_zoom(1.0);
        }
        if p {
            self.set_privacy(!privacy::enabled());
        }
        if self.zoom_dirty {
            ctx.set_zoom_factor(self.zoom);
            self.zoom_dirty = false;
        }
    }

    /// Draws the windows of this module and their badge; called every frame.
    pub(super) fn everyday(&mut self, ctx: &egui::Context) {
        self.everyday_keys(ctx);
        self.check_tick();
        if self.feed_open {
            self.feed_window(ctx);
        }
        if self.disk_open {
            self.disk_window(ctx);
        }
        if self.check_open {
            self.check_window(ctx);
        }
        if privacy::enabled() {
            egui::Area::new(#[allow(deprecated)] egui::Id::new("privacy-badge"))
                .anchor(egui::Align2::LEFT_BOTTOM, [8.0, -34.0])
                .order(egui::Order::Tooltip)
                .show(ctx, |ui| {
                    floating(8, 3).show(ui, |ui| {
                        ui.label(RichText::new("Privacy mode").color(P.accent))
                            .on_hover_text("Names, account IDs and local addresses are hidden. Ctrl+Shift+P turns it off.");
                    });
                });
        }
    }

    fn feed_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let items = lock(&self.engine.shared).insights.feed();
        egui::Window::new("Activity")
            .open(&mut open)
            .default_size([640.0, 460.0])
            .frame(floating(14, 12))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("What the watched programs did, newest first. Repeats are counted together.")
                        .color(theme::dim()),
                );
                ui.add_space(6.0);
                if items.is_empty() {
                    ui.label("Nothing yet. Start a capture, or pick a program to watch.");
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
                    ui,
                    20.0,
                    items.len(),
                    |ui, range| {
                        for it in &items[range] {
                            ui.horizontal(|ui| {
                                let icon = theme::event_icon(it.kind, it.op);
                                ui.label(
                                    RichText::new(icon.icon.glyph().to_string())
                                        .font(theme::icon_font(14.0))
                                        .color(theme::icon_color(it.kind, icon.dim)),
                                );
                                let text = feed_sentence(it);
                                ui.label(self.shown(&text).into_owned());
                            });
                        }
                    },
                );
            });
        if !open {
            self.feed_open = false;
        }
    }

    fn disk_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let rows = lock(&self.engine.shared).insights.written();
        let max = rows.first().map_or(1, |r| r.1.max(1));
        egui::Window::new("Who is writing to my disk")
            .open(&mut open)
            .default_size([560.0, 380.0])
            .frame(floating(14, 12))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Data written per program since the capture started (from the size of each write).")
                        .color(theme::dim()),
                );
                ui.add_space(6.0);
                if rows.is_empty() {
                    ui.label("Nothing written yet.");
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (name, bytes) in rows.iter().take(40) {
                        ui.horizontal(|ui| {
                            ui.add_sized([170.0, 18.0], egui::Label::new(name).truncate());
                            ui.add(
                                egui::ProgressBar::new(*bytes as f32 / max as f32)
                                    .desired_width(240.0)
                                    .fill(P.file),
                            );
                            ui.label(mb(*bytes));
                        });
                    }
                });
            });
        if !open {
            self.disk_open = false;
        }
    }

    /// Time keeping of the wizard: when the watch time is up, freeze the report.
    fn check_tick(&mut self) {
        if self.check.waiting {
            match self.engine.phase() {
                super::Phase::Running | super::Phase::Synthetic(_) => {
                    self.check.waiting = false;
                    self.check.started = Some(Instant::now());
                    let targets = self
                        .engine
                        .targets
                        .lock()
                        .map(|t| t.clone())
                        .unwrap_or_default();
                    lock(&self.engine.shared)
                        .insights
                        .digest_start(crate::engine::now_filetime(), &targets);
                }
                super::Phase::DeclinedUac => {
                    self.check.waiting = false;
                    self.check.started_capture = false;
                    self.check.error = Some("Administrator access was declined.".to_owned());
                }
                super::Phase::Failed(msg) => {
                    self.check.waiting = false;
                    self.check.started_capture = false;
                    self.check.error = Some(msg);
                }
                _ => {}
            }
        }
        let Some(t0) = self.check.started else { return };
        if t0.elapsed() >= Duration::from_secs(u64::from(self.check.secs)) {
            self.check.started = None;
            self.check.done = true;
            lock(&self.engine.shared).insights.digest_stop();
            if self.check.started_capture {
                self.check.started_capture = false;
                self.engine.stop_capture(false);
            }
        }
    }

    fn check_window(&mut self, ctx: &egui::Context) {
        if self.check.done {
            self.report_window(ctx);
            return;
        }
        let mut open = true;
        let targets = self
            .engine
            .targets
            .lock()
            .map(|t| t.clone())
            .unwrap_or_default();
        egui::Window::new("Check an app")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .frame(floating(18, 16))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label("Find out what an app does: which files it touches, what settings it changes, who it talks to. Spyglass only watches; it gives no safe or unsafe verdict, just what is worth a look.");
                ui.add_space(10.0);
                ui.label(RichText::new("1. Choose the app").font(theme::bold_font(14.0)));
                if targets.is_empty() {
                    ui.label(RichText::new("No app chosen yet.").color(theme::dim()));
                } else {
                    ui.label(format!("Watching: {}", targets.join(", ")));
                }
                ui.horizontal(|ui| {
                    if ui.button("Pick a window").clicked() {
                        self.start_pick();
                    }
                    if ui.button("Choose from list…").clicked() {
                        self.picker_open = true;
                        self.engine.load_processes();
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new("2. How long to watch").font(theme::bold_font(14.0)));
                ui.horizontal(|ui| {
                    for s in [30u32, 60, 120] {
                        ui.radio_value(&mut self.check.secs, s, format!("{s} seconds"));
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new("3. Start, then use the app").font(theme::bold_font(14.0)));
                if let Some(msg) = &self.check.error {
                    ui.label(RichText::new(format!("Could not start watching: {msg}")).color(theme::alarm()));
                }
                if self.check.waiting {
                    ui.label("Starting the capture…");
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                } else if let Some(t0) = self.check.started {
                    let left = u64::from(self.check.secs).saturating_sub(t0.elapsed().as_secs());
                    ui.add(
                        egui::ProgressBar::new(
                            t0.elapsed().as_secs_f32() / self.check.secs as f32,
                        )
                        .text(format!("Watching… {left} s left. Start the app and use it normally.")),
                    );
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                } else {
                    let can = !targets.is_empty();
                    if ui
                        .add_enabled(can, egui::Button::new("Start watching"))
                        .on_disabled_hover_text("Choose an app first")
                        .clicked()
                    {
                        self.begin_check();
                    }
                    if !self.engine.elevated {
                        ui.label(
                            RichText::new("Watching needs administrator rights: Windows will ask once, and this window reopens elevated.")
                                .color(theme::dim()),
                        );
                    }
                }
            });
        if !open {
            self.check_open = false;
        }
    }

    fn begin_check(&mut self) {
        self.check.waiting = true;
        self.check.error = None;
        let phase = self.engine.phase();
        if matches!(
            phase,
            super::Phase::Idle
                | super::Phase::Stopped
                | super::Phase::DeclinedUac
                | super::Phase::Failed(_)
        ) {
            if self.engine.elevated {
                self.check.started_capture = true;
                self.engine.start_capture();
            } else {
                self.engine.relaunch_elevated_with(vec![
                    "--resume-check".to_owned(),
                    self.check.secs.to_string(),
                ]);
            }
        }
    }

    fn report_window(&mut self, ctx: &egui::Context) {
        let report = lock(&self.engine.shared).insights.report();
        let (w, h): (f32, f32) = if self.report_landscape {
            (960.0, 540.0)
        } else {
            (540.0, 960.0)
        };
        let mut open = true;
        let mut rect = None;
        let mut action: Option<&str> = None;
        let resp = egui::Window::new("What this app did")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size([w, h.min(ctx.content_rect().height() - 40.0)])
            .frame(floating(18, 16))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Save as picture…").clicked() {
                        action = Some("png");
                    }
                    if ui.button("Save report (JSONL)…").clicked() {
                        action = Some("jsonl");
                    }
                    if ui
                        .button(if self.report_landscape {
                            "Portrait"
                        } else {
                            "Landscape"
                        })
                        .clicked()
                    {
                        action = Some("rotate");
                    }
                    ui.checkbox(&mut self.check.hide_names, "Hide my name and computer name");
                    if ui.button("Check another").clicked() {
                        action = Some("again");
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.report_card(ui, &report);
                    });
            });
        if let Some(r) = resp {
            rect = Some(r.response.rect);
        }
        match action {
            Some("rotate") => self.report_landscape = !self.report_landscape,
            Some("again") => {
                self.check.done = false;
                self.check.started = None;
            }
            Some("jsonl") => self.export_report(&report),
            Some("png") => {
                self.report_rect = rect;
                let slot = std::sync::Arc::clone(&self.png_slot);
                let _ = std::thread::Builder::new()
                    .name("report-png-dialog".into())
                    .spawn(move || {
                        if let Some(p) = crate::savedialog::save_png("what-this-app-did.png")
                            && let Ok(mut s) = slot.lock()
                        {
                            *s = Some(p);
                        }
                    });
            }
            _ => {}
        }
        self.take_png_request(ctx);
        if !open {
            self.check_open = false;
            self.check.done = false;
        }
    }

    /// After the file dialog closed: capture the window's pixels and write the report picture.
    fn take_png_request(&mut self, ctx: &egui::Context) {
        let path = self.png_slot.lock().ok().and_then(|mut s| s.take());
        let (Some(path), Some(rect)) = (path, self.report_rect) else {
            return;
        };
        let ppp = ctx.pixels_per_point();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            eframe::egui::ScreenshotCallback::new(move |img| {
                let [iw, ih] = img.resolution();
                let px = |v: f32| (v * ppp).round().max(0.0) as usize;
                let (x0, y0) = (px(rect.min.x).min(iw), px(rect.min.y).min(ih));
                let (x1, y1) = (px(rect.max.x).min(iw), px(rect.max.y).min(ih));
                let pixels = img.pixels();
                let mut rgb = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
                for y in y0..y1 {
                    for p in &pixels[y * iw + x0..y * iw + x1] {
                        rgb.extend_from_slice(&[p.r(), p.g(), p.b()]);
                    }
                }
                let _ = std::fs::write(
                    &path,
                    crate::shot::png((x1 - x0) as u32, (y1 - y0) as u32, &rgb),
                );
            }),
        ));
    }

    fn export_report(&self, report: &Report) {
        let mask = self.check.hide_names;
        let mut lines = vec![report.to_json()];
        lines.extend(report.alerts.iter().map(|a| a.to_json()));
        let text: String = lines
            .iter()
            .map(|v| {
                let mut v = v.clone();
                privacy::mask_json(&mut v, mask);
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let _ = std::thread::Builder::new()
            .name("report-jsonl".into())
            .spawn(move || {
                if let Some(p) = crate::savedialog::save_jsonl("what-this-app-did.jsonl") {
                    let _ = std::fs::write(p, text);
                }
            });
    }

    fn report_card(&self, ui: &mut egui::Ui, r: &Report) {
        let mask = self.check.hide_names;
        let show = |s: &str| -> String {
            if mask {
                privacy::mask(s).into_owned()
            } else {
                privacy::apply(s).into_owned()
            }
        };
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(8.0);
            ui.label(RichText::new(t).font(theme::bold_font(15.0)));
        };
        let targets = self
            .engine
            .targets
            .lock()
            .map(|t| t.join(", "))
            .unwrap_or_default();
        ui.label(
            RichText::new(if targets.is_empty() {
                "What this app did".to_owned()
            } else {
                format!("What {targets} did")
            })
            .font(theme::bold_font(20.0)),
        );
        ui.label(
            RichText::new("Spyglass watched and recorded. It makes no safe or unsafe judgement.")
                .color(theme::dim()),
        );

        head(ui, "Worth a look");
        if r.worth.is_empty() {
            ui.label("Nothing unusual stood out while it was watched.");
        }
        for Worth { title, why } in &r.worth {
            ui.label(RichText::new(show(title)).color(P.accent));
            ui.label(RichText::new(show(why)).color(theme::dim()));
        }

        head(ui, "Files");
        ui.label(format!(
            "Read {}, wrote or created {}, deleted {}.",
            plural(r.files_read, "file", "files"),
            plural(r.files_written, "file", "files"),
            plural(r.files_deleted, "file", "files")
        ));
        for (dir, n) in &r.top_write_folders {
            ui.label(
                RichText::new(format!("{}  ({n})", show(dir)))
                    .font(theme::mono_font())
                    .color(P.file),
            );
        }

        head(ui, "Settings it changed");
        ui.label(format!(
            "{} changed.",
            plural(r.settings_changed, "setting", "settings")
        ));
        for (key, n) in &r.top_settings {
            ui.label(
                RichText::new(format!("{}  ({n})", show(key)))
                    .font(theme::mono_font())
                    .color(P.registry),
            );
        }

        head(ui, "Programs it started");
        if r.programs_started.is_empty() {
            ui.label("None.");
        }
        for p in r.programs_started.iter().take(8) {
            ui.label(
                RichText::new(show(p))
                    .font(theme::mono_font())
                    .color(P.process),
            );
        }

        head(ui, "Libraries (DLLs)");
        ui.label(format!(
            "Loaded {}; {} from unusual places.",
            plural(r.libraries_loaded, "library", "libraries"),
            r.libraries_unusual.len()
        ));

        head(ui, "Internet");
        if r.internet.is_empty() {
            ui.label("No internet connections seen.");
        }
        for h in r.internet.iter().take(8) {
            ui.label(
                RichText::new(format!(
                    "{}  {}  ↑ {}  ↓ {}",
                    show(&h.host),
                    h.country.as_deref().unwrap_or("?"),
                    mb(h.up),
                    mb(h.down)
                ))
                .color(P.network),
            );
        }
        if !r.device_use.is_empty() {
            head(ui, "Camera, microphone, location");
            for d in &r.device_use {
                ui.label(show(d));
            }
        }
        if !r.alerts.is_empty() {
            head(ui, "Alerts");
            for a in &r.alerts {
                ui.label(format!(
                    "{}: {}",
                    a.severity.as_str().to_uppercase(),
                    show(&a.title)
                ));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: Kind, op: Op, count: u32) -> FeedItem {
        FeedItem {
            ts: 0,
            process: "Discord.exe".into(),
            kind,
            op,
            target: "C:\\Cache".into(),
            count,
            failed: false,
        }
    }

    #[test]
    fn feed_sentences_are_plain_and_count_correctly() {
        assert_eq!(
            feed_sentence(&item(Kind::File, Op::Write, 1)),
            "Discord.exe wrote to 1 file in C:\\Cache"
        );
        assert_eq!(
            feed_sentence(&item(Kind::File, Op::Delete, 40)),
            "Discord.exe deleted 40 files in C:\\Cache"
        );
        assert_eq!(
            feed_sentence(&item(Kind::Registry, Op::SetValue, 3)),
            "Discord.exe changed 3 settings in C:\\Cache"
        );
        assert!(feed_sentence(&item(Kind::Network, Op::Connect, 1)).contains("connected to"));
    }

    #[test]
    fn sizes_read_in_units() {
        assert_eq!(mb(512), "512 B");
        assert_eq!(mb(2048), "2 KB");
        assert_eq!(mb(5 * 1_048_576), "5.0 MB");
    }
}
