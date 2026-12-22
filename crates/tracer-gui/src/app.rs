//! The window: target bar, thermal strip, filter row, event table with an optional details drawer,
//! and a status bar of separate segments. Layout only: every colour, size and glyph comes from
//! `theme`, every action goes through `engine`.

use crate::engine::{Engine, Phase, now_filetime};
use crate::responsive::{self, Item, Placed};
use crate::strip::Strip;
use crate::table::Table;
use crate::{savedialog, theme};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Sense, TextEdit, pos2, vec2};
use everyday::Check;
use glass::Wallpaper;
use rowmenu::{Act, Dialog};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
mod everyday;
mod glass;
mod keys;
mod panels;
pub(crate) use panels::severity_color;
mod rowmenu;
mod tour;
use theme::P;
use tracer_engine::model::Kind;
use tracer_view::lock;

const KINDS: [(Kind, &str); 5] = [
    (Kind::Process, "processes"),
    (Kind::Image, "images (DLLs)"),
    (Kind::File, "files"),
    (Kind::Registry, "registry"),
    (Kind::Network, "network"),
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
    pub shot: Option<crate::shot::Shot>,
    rules_undo: Vec<tracer_view::rules::RuleSet>,
    bookmarks: BTreeSet<u64>,
    dialogs: Vec<(u64, Dialog)>,
    next_dialog: u64,
    outbox: Arc<Mutex<Vec<Dialog>>>,
    vt_confirmed: bool,
    demo_menu: bool,
    focus_search: bool,
    internet_open: bool,
    alerts_open: bool,
    privacy_open: bool,
    zoom: f32,
    zoom_dirty: bool,
    last_alert_toast: u64,
    bands: Vec<Band>,
    root_rect: egui::Rect,
    toasts_flag: Arc<std::sync::atomic::AtomicBool>,
    glass_kind: crate::backdrop::Kind,
    glass_done: bool,
    glass_tries: u32,
    faux: Option<Wallpaper>,
    pub frost: crate::settings::Frost,
    pub wallpaper_only: bool,
    /// What Windows' preferences (transparency effects, battery saver) say at start-up.
    pub frost_blocked: bool,
    last_signer_refresh: std::time::Instant,
    toasts_on: bool,
    feed_open: bool,
    disk_open: bool,
    check_open: bool,
    check: Check,
    report_landscape: bool,
    report_rect: Option<egui::Rect>,
    png_slot: Arc<Mutex<Option<std::path::PathBuf>>>,
    toasts: Vec<(String, std::time::Instant)>,
    settings_open: bool,
    about_open: bool,
    internet_prog: Option<String>,
    alerts_read: usize,
    seen_alert_gen: u64,
    known_path: Option<std::path::PathBuf>,
    allow_path: Option<std::path::PathBuf>,
    tour: Option<usize>,
    settings_path: Option<std::path::PathBuf>,
    saved: crate::settings::Settings,
    tour_done: bool,
    picking: bool,
    pick_box: tour::PickBox,
    filters_open: bool,
    snap: Snap,
    pub simple: bool,
    advanced_flags: (bool, bool, bool),
    stats_snap: (tracer_view::ViewStats, crate::engine::LiveStats),
}

/// Per-frame copies the item drawers read (they cannot hold the engine locks while drawing).
struct Snap {
    capturing: bool,
    synthetic: bool,
    targets: Vec<String>,
    ids: Vec<usize>,
    rules: tracer_view::rules::RuleSet,
    kinds: tracer_view::KindSet,
    failures_only: bool,
    show_ok: bool,
    show_paging: bool,
    hide_unresolved: bool,
}

fn bar(fill: Color32, x: i8, y: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(theme::surface(fill))
        .inner_margin(Margin::symmetric(x, y))
}

/// A floating layer (window, dialog, menu, toast): L2 material, rounded, rimmed, with a soft shadow.
fn floating(x: i8, y: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(theme::l2())
        .inner_margin(Margin::symmetric(x, y))
        .corner_radius(egui::CornerRadius::same(theme::R_WINDOW))
        .stroke(egui::Stroke::new(1.0, theme::rim()))
        .shadow(theme::float_shadow())
}

/// A band of the window (toolbar, strip, filters, table, status): translucent L1 navy, flush with the
/// window's left and right edges (no side gutters, no rounding); bands are told apart by a 1 px
/// hairline ([`gloss`]), not by gaps. Rounded, inset surfaces are only the floating layers.
fn card(fill: Color32, x: i8, y: i8) -> egui::Frame {
    bar(fill, x, y)
}

/// Where a band's frame ends; recorded for the alignment test.
#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
struct Band {
    name: &'static str,
    panel: egui::Rect,
    content: egui::Rect,
}

/// The separator and the gloss of a band: a 1 px white hairline (about 8 %) along its top edge and a
/// faint sheen fading out below it. `vertical` marks a band that sits beside the table (the drawer):
/// its hairline runs down its left edge instead.
fn gloss(ui: &egui::Ui, panel: egui::Rect, vertical: bool) {
    if !theme::glass() {
        return;
    }
    let p = ui.painter();
    if vertical {
        p.vline(
            panel.left() + 0.5,
            panel.y_range(),
            egui::Stroke::new(1.0, theme::hairline()),
        );
        return;
    }
    let sheen = egui::Rect::from_min_size(
        panel.min + egui::vec2(0.0, 1.0),
        egui::vec2(panel.width(), panel.height().min(28.0)),
    );
    let mut mesh = egui::Mesh::default();
    let (hi, lo) = (
        Color32::from_white_alpha(theme::SHEEN_ALPHA),
        Color32::from_white_alpha(0),
    );
    mesh.colored_vertex(sheen.left_top(), hi);
    mesh.colored_vertex(sheen.right_top(), hi);
    mesh.colored_vertex(sheen.right_bottom(), lo);
    mesh.colored_vertex(sheen.left_bottom(), lo);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
    p.hline(
        panel.x_range(),
        panel.top() + 0.5,
        egui::Stroke::new(1.0, theme::hairline()),
    );
}

/// A toggle that reads as one: raised when off, a control tone when on.
fn toggle(ui: &mut egui::Ui, on: bool, text: impl Into<egui::WidgetText>) -> bool {
    let fill = if on { P.control_hover } else { theme::l1() };
    let r = ui.add(
        egui::Button::new(text)
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(theme::R_PILL)),
    );
    if on && theme::glass() {
        // A soft accent glow around the active toggle / segment: a wide faint ring, a tight bright one.
        let pill = egui::CornerRadius::same(theme::R_PILL);
        let p = ui.painter();
        p.rect_stroke(
            r.rect.expand(2.5),
            pill,
            egui::Stroke::new(3.0, theme::glow(40)),
            egui::StrokeKind::Outside,
        );
        p.rect_stroke(
            r.rect,
            pill,
            egui::Stroke::new(1.0, theme::glow(150)),
            egui::StrokeKind::Inside,
        );
    }
    r.clicked()
}

/// "Camera: Zoom · Microphone: Zoom, now": who uses what, live (a start seen this session with no
/// stop after it). Never red: red is for failures only.
pub(crate) fn device_use_text(active: &[tracer_engine::consent::ConsentUse]) -> String {
    use tracer_engine::consent::Device;
    let mut groups: Vec<String> = Vec::new();
    for d in Device::ALL {
        let apps: Vec<&str> = active
            .iter()
            .filter(|u| u.device == d)
            .map(|u| u.app.as_str())
            .collect();
        if apps.is_empty() {
            continue;
        }
        let shown = apps.iter().take(2).copied().collect::<Vec<_>>().join(", ");
        let more = apps.len().saturating_sub(2);
        groups.push(if more > 0 {
            format!("{}: {shown} +{more}", d.short())
        } else {
            format!("{}: {shown}", d.short())
        });
    }
    format!("{}, now", groups.join(" · "))
}

impl App {
    /// Paints a band's separator and records its geometry (for the alignment test).
    fn band(
        &mut self,
        ui: &egui::Ui,
        name: &'static str,
        panel: &egui::Rect,
        content: egui::Rect,
        vertical: bool,
    ) {
        gloss(ui, *panel, vertical);
        self.bands.push(Band {
            name,
            panel: *panel,
            content,
        });
    }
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
        let app = App {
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
            shot: None,
            rules_undo: Vec::new(),
            bookmarks: BTreeSet::new(),
            dialogs: Vec::new(),
            next_dialog: 0,
            outbox: Arc::new(Mutex::new(Vec::new())),
            vt_confirmed: false,
            demo_menu: false,
            focus_search: false,
            internet_open: false,
            privacy_open: false,
            zoom: 1.0,
            zoom_dirty: false,
            last_alert_toast: 0,
            bands: Vec::new(),
            root_rect: egui::Rect::NOTHING,
            toasts_flag: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            glass_kind: crate::backdrop::Kind::None,
            glass_done: true,
            glass_tries: 0,
            faux: None,
            frost: crate::settings::Frost::default(),
            wallpaper_only: false,
            frost_blocked: false,
            last_signer_refresh: std::time::Instant::now(),
            toasts_on: true,
            feed_open: false,
            disk_open: false,
            check_open: false,
            check: Check::default(),
            report_landscape: false,
            report_rect: None,
            png_slot: Arc::default(),
            toasts: Vec::new(),
            alerts_open: false,
            settings_open: false,
            about_open: false,
            internet_prog: None,
            alerts_read: 0,
            seen_alert_gen: 0,
            known_path: None,
            allow_path: None,
            tour: None,
            settings_path: None,
            saved: crate::settings::Settings::default(),
            tour_done: true,
            picking: false,
            pick_box: Arc::new(Mutex::new(None)),
            filters_open: false,
            advanced_flags: (false, false, false),
            simple: true,
            stats_snap: Default::default(),
            snap: Snap {
                kinds: tracer_view::KindSet::ALL,
                capturing: false,
                synthetic: false,
                targets: Vec::new(),
                ids: Vec::new(),
                rules: Default::default(),
                failures_only: false,
                show_ok: false,
                show_paging: false,
                hide_unresolved: false,
            },
        };
        app.apply_simple_flags();
        app
    }

    // ---- target bar ------------------------------------------------------------------------

    fn state_text(&self, ui: &mut egui::Ui, width: f32) {
        let phase = self.engine.phase();
        let timer = self.engine.recording_for().map(clock).unwrap_or_default();
        let (text, color) = match &phase {
            Phase::Idle => ("Not capturing".to_owned(), theme::dim()),
            Phase::Starting => ("Starting…".to_owned(), theme::dim()),
            Phase::WaitingForUac => (
                "Waiting for administrator approval…".to_owned(),
                theme::dim(),
            ),
            Phase::Running => (format!("Recording {timer}"), P.text),
            Phase::Failed(e) => (tour::plain_error(e), P.text),
            Phase::DeclinedUac => (
                "Administrator approval was declined. Capture needs it; the rest still works."
                    .to_owned(),
                theme::dim(),
            ),
            Phase::Stopped => ("Stopped".to_owned(), theme::dim()),
            Phase::Synthetic(_) if self.engine.demo => (format!("Recording {timer}"), P.text),
            Phase::Synthetic(_) => (format!("Synthetic feed {timer}"), P.text),
            Phase::Preloading { done, total } => (
                format!(
                    "Loading {} of {} events…",
                    number(*done as u64),
                    number(*total as u64)
                ),
                theme::dim(),
            ),
        };
        // Added from the right: the text first, so the dot ends up to its left. A long message is
        // cut with an ellipsis (the full text is the tooltip), never drawn over its neighbours.
        let dot = matches!(phase, Phase::Running | Phase::Synthetic(_));
        let room = (width - if dot { 18.0 } else { 0.0 }).max(40.0);
        ui.allocate_ui_with_layout(
            vec2(room, 20.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&text).color(color).font(theme::mono_font()))
                        .truncate(),
                )
                .on_hover_text(&text);
            },
        );
        if dot {
            ui.label(RichText::new("●").color(P.accent));
        }
    }

    /// State shown by the target bar, captured once per frame so the item drawers stay simple.
    fn target_bar(&mut self, ui: &mut egui::Ui) {
        let phase = self.engine.phase();
        self.snap.capturing = matches!(
            phase,
            Phase::Starting | Phase::Running | Phase::WaitingForUac
        );
        self.snap.synthetic = matches!(phase, Phase::Synthetic(_) | Phase::Preloading { .. });
        self.snap.targets = self
            .engine
            .targets
            .lock()
            .map(|t| t.clone())
            .unwrap_or_default();
        // Items, left to right; the right group is state, pause, start.
        let add = if self.adding_target {
            Item::pinned()
        } else {
            Item::fixed(5)
        };
        let items = [
            Item::pinned(),                            // 0 pick a process
            Item::fixed(9),                            // 1 target chips
            add,                                       // 2 add target
            Item::pinned().right().flex(110.0, 520.0), // 3 state text
            Item::fixed(4).right(),                    // 4 pause / resume
            Item::pinned().right(),                    // 5 start / stop
            Item::fixed(2).right(),                    // 6 help
            Item::fixed(7).right(),                    // 7 internet
            Item::fixed(1).right(),                    // 8 alerts
            Item::fixed(3).right(),                    // 9 camera / microphone / location in use
            Item::fixed(6).right(),                    // 10 tools menu
        ];
        responsive::row(self, ui, &items, Self::target_item);
    }

    fn target_item(&mut self, i: usize, ui: &mut egui::Ui, placed: Placed) {
        let in_menu = placed == Placed::Menu;
        match i {
            0 => {
                let r = ui.menu_button(RichText::new("⌖").font(theme::mono_font()), |ui| {
                    if ui.button("Pick a window").clicked() {
                        self.start_pick();
                        ui.close();
                    }
                    if ui.button("Choose from list…").clicked() {
                        self.picker_open = true;
                        self.engine.load_processes();
                        ui.close();
                    }
                });
                r.response.on_hover_text("Choose a program to watch");
            }
            1 => {
                let targets = self.snap.targets.clone();
                let mut remove = None;
                for (n, t) in targets.iter().enumerate() {
                    if in_menu {
                        if ui.button(format!("Stop watching {t}")).clicked() {
                            remove = Some(n);
                            ui.close();
                        }
                        continue;
                    }
                    let chip = ui.add(
                        egui::Label::new(RichText::new(t).font(theme::bold_font(14.0)))
                            .sense(Sense::click()),
                    );
                    let ctx = ui.ctx().clone();
                    chip.context_menu(|ui| {
                        if ui.button("Remove").clicked() {
                            remove = Some(n);
                            ui.close();
                        }
                        let mut kids = self.engine.children();
                        if ui.checkbox(&mut kids, "Include child processes").changed() {
                            self.engine.set_children(kids);
                        }
                        if ui.button("Show only this target").clicked() {
                            self.apply(
                                &ctx,
                                vec![Act::Rule(
                                    tracer_view::rules::Action::Include,
                                    tracer_view::rules::Field::Program(t.clone()),
                                )],
                            );
                            ui.close();
                        }
                        if ui.button("Program details").clicked() {
                            self.apply(
                                &ctx,
                                vec![Act::ProgramDetails {
                                    pid: 0,
                                    name: t.clone(),
                                }],
                            );
                            ui.close();
                        }
                    });
                    if ui
                        .add(egui::Button::new(RichText::new("✕").color(theme::dim())).frame(false))
                        .on_hover_text("Remove this target")
                        .clicked()
                    {
                        remove = Some(n);
                    }
                }
                if let Some(n) = remove {
                    let mut t = targets;
                    t.remove(n);
                    self.engine.set_targets(t);
                }
            }
            2 => self.add_target_item(ui, in_menu),
            3 => {
                let Placed::Inline(w) = placed else { return };
                self.state_text(ui, w);
            }
            4 => {
                let paused = lock(&self.engine.shared).is_paused();
                let can = self.pause_allowed();
                if ui
                    .add_enabled(
                        can,
                        egui::Button::new(if paused { "Resume" } else { "Pause" }),
                    )
                    .on_hover_text("Space")
                    .on_disabled_hover_text("Nothing is being recorded; start a capture first")
                    .clicked()
                {
                    let mut g = lock(&self.engine.shared);
                    g.toggle_pause();
                    self.engine.repaint.set_paused(g.is_paused());
                    ui.close();
                }
            }
            6 => self.help_menu(ui),
            7 => {
                if toggle(ui, self.internet_open, "Internet") {
                    self.internet_open = !self.internet_open;
                    ui.close();
                }
            }
            8 => {
                let total = lock(&self.engine.shared).insights.alerts().len();
                let unread = total.saturating_sub(self.alerts_read);
                let label = if unread > 0 {
                    RichText::new(format!("Alerts ({unread})")).color(P.accent)
                } else {
                    RichText::new("Alerts")
                };
                if toggle(ui, self.alerts_open, label) {
                    self.alerts_open = !self.alerts_open;
                    ui.close();
                }
            }
            10 => self.tools_menu(ui),
            9 => {
                let act = lock(&self.engine.shared).insights.consent_active();
                if !act.is_empty() {
                    let text = device_use_text(&act);
                    let icon = match act[0].device {
                        tracer_engine::consent::Device::Camera => theme::Icon::Camera,
                        tracer_engine::consent::Device::Microphone => theme::Icon::Microphone,
                        tracer_engine::consent::Device::Location => theme::Icon::MapPin,
                    };
                    let label = egui::text::LayoutJob::default();
                    let mut job = label;
                    job.append(
                        &icon.glyph().to_string(),
                        0.0,
                        egui::TextFormat::simple(theme::icon_font(14.0), P.accent),
                    );
                    job.append(
                        &format!("  {text}"),
                        0.0,
                        egui::TextFormat::simple(theme::ui_font(14.0), P.accent),
                    );
                    let r = ui.add(
                        egui::Button::new(job)
                            .fill(if self.privacy_open {
                                P.control_hover
                            } else {
                                theme::l1()
                            })
                            .corner_radius(egui::CornerRadius::same(theme::R_PILL)),
                    );
                    if r
                        .on_hover_text("Windows' own record of which app is using the camera, microphone or location right now. Click for details.")
                        .clicked()
                    {
                        self.privacy_open = !self.privacy_open;
                        ui.close();
                    }
                }
            }
            _ => {
                if self.snap.capturing {
                    if ui.button("Stop").on_hover_text("Ctrl+E").clicked() {
                        self.engine.stop_capture(false);
                    }
                } else if !self.snap.synthetic
                    && ui.button("Start capture").on_hover_text("Ctrl+E").clicked()
                {
                    if self.engine.elevated {
                        self.engine.start_capture();
                    } else {
                        self.engine.relaunch_elevated();
                    }
                }
            }
        }
    }

    fn add_target_item(&mut self, ui: &mut egui::Ui, in_menu: bool) {
        if self.adding_target && !in_menu {
            let edit = ui.add(
                TextEdit::singleline(&mut self.target_text)
                    .hint_text("Process name or PID")
                    .desired_width(190.0)
                    .font(theme::mono_font()),
            );
            // The toolbar also draws every item once invisibly to measure it; that pass can never
            // hold focus, so it must not run the focus/enter/escape logic (it cancelled the edit).
            if ui.is_sizing_pass() || !ui.is_visible() {
                return;
            }
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            if enter {
                let name = self.target_text.trim().to_owned();
                let targets = &self.snap.targets;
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
            ui.close();
        }
    }

    // ---- filter row ------------------------------------------------------------------------

    /// Applies the saved choices; with a path, later changes are written back to it.
    pub fn configure(
        &mut self,
        s: crate::settings::Settings,
        path: Option<std::path::PathBuf>,
        force_tour: bool,
    ) {
        self.set_simple(s.simple);
        self.table.hide_time = s.hide_time_column;
        self.table.hide_pid = s.hide_pid_column;
        self.table.cols = [s.columns_simple, s.columns_advanced];
        self.strip.detail |= s.strip_detail;
        self.tour_done = s.tour_done || (path.is_none() && !force_tour);
        self.vt_confirmed = s.virustotal_confirmed;
        self.frost = s.frost;
        self.frost_blocked = crate::backdrop::transparency_enabled() == Some(false)
            || crate::backdrop::battery_saver();
        self.zoom = s.zoom.clamp(0.7, 2.0);
        self.zoom_dirty = true;
        self.toasts_on = s.toasts;
        tracer_view::privacy::set_enabled(s.privacy);
        if force_tour || (path.is_some() && !s.tour_done) {
            self.tour = Some(0);
        }
        if let Some(p) = &path {
            let known = p.with_file_name("known-programs.txt");
            let names = crate::settings::load_known_programs(&known);
            let mut insights = tracer_view::insights::Insights::with_known(names);
            // User rules and the allowlist (names only), and the signer lookup (never blocks).
            let (user_rules, _broken) = crate::settings::load_rules_dir(&p.with_file_name("rules"));
            insights.add_rules(user_rules);
            let allow_path = p.with_file_name("alert-allowlist.txt");
            for (proc_name, rule) in crate::settings::load_allowlist(&allow_path) {
                insights.allow(&proc_name, &rule);
            }
            let signers = crate::signer::SignerCache::start();
            insights.set_signer(Box::new(move |path| signers.lookup(path)));
            lock(&self.engine.shared).insights = insights;
            self.allow_path = Some(allow_path);
            self.known_path = Some(known);
            // Windows' own camera/microphone/location record, read-only, off the UI thread.
            let shared = Arc::clone(&self.engine.shared);
            let _ = std::thread::Builder::new()
                .name("consent-history".into())
                .spawn(move || {
                    let h = tracer_engine::consent::read_history();
                    lock(&shared).insights.set_consent_history(h);
                });
        }
        self.saved = self.current_settings();
        self.settings_path = path;
    }

    fn current_settings(&self) -> crate::settings::Settings {
        crate::settings::Settings {
            frost: self.frost,
            simple: self.simple,
            hide_time_column: self.table.hide_time,
            hide_pid_column: self.table.hide_pid,
            columns_simple: self.table.cols[0],
            columns_advanced: self.table.cols[1],
            strip_detail: self.strip.detail,
            store_mb: self.engine.store_mb.load(Relaxed),
            tour_done: self.tour_done,
            virustotal_confirmed: self.vt_confirmed,
            zoom: self.zoom,
            privacy: tracer_view::privacy::enabled(),
            toasts: self.toasts_on,
        }
    }

    /// Writes the settings when a choice changed (rare, so no debounce is needed).
    fn save_settings(&mut self) {
        let Some(path) = &self.settings_path else {
            return;
        };
        let now = self.current_settings();
        if now != self.saved {
            let _ = now.save(path);
            self.saved = now;
        }
    }

    /// Switches between Simple and Advanced. Simple hides paging I/O, unresolved events and
    /// successful key opens; the Advanced choices are kept and come back.
    pub fn set_simple(&mut self, simple: bool) {
        if simple == self.simple {
            return;
        }
        self.simple = simple;
        self.table.simple = simple;
        if simple {
            let g = lock(&self.engine.shared);
            let f = g.filter();
            self.advanced_flags = (f.show_ok_open_key, f.show_paging, f.hide_unresolved);
            drop(g);
            self.apply_simple_flags();
        } else {
            let (ok, paging, unresolved) = self.advanced_flags;
            self.engine.set_show_ok_open_key(ok);
            self.engine.set_show_paging(paging);
            self.engine.set_hide_unresolved(unresolved);
        }
    }

    fn apply_simple_flags(&self) {
        self.engine.set_show_ok_open_key(false);
        self.engine.set_show_paging(false);
        self.engine.set_hide_unresolved(true);
    }

    fn filter_row(&mut self, ui: &mut egui::Ui) {
        {
            let g = lock(&self.engine.shared);
            let f = g.filter();
            self.snap.kinds = f.kinds;
            self.snap.failures_only = f.failures_only;
            self.snap.show_ok = f.show_ok_open_key;
            self.snap.show_paging = f.show_paging;
            self.snap.hide_unresolved = f.hide_unresolved;
            self.snap.rules = f.rules.clone();
        }
        // Priority: the higher the number, the earlier an item moves into the "More" menu.
        // Simple mode shows only the kind toggles, the search box and "Only problems".
        let simple = self.simple;
        let mut ids: Vec<usize> = Vec::with_capacity(12);
        let mut items: Vec<Item> = Vec::with_capacity(12);
        let mut add = |id: usize, item: Item| {
            ids.push(id);
            items.push(item);
        };
        add(0, Item::fixed(5));
        if !simple {
            add(1, Item::fixed(6));
        }
        add(2, Item::pinned().flex(130.0, 320.0));
        add(3, Item::fixed(4));
        if !simple {
            add(4, Item::fixed(9));
            add(5, Item::fixed(8));
            add(6, Item::fixed(7));
        }
        add(7, Item::fixed(1).right());
        add(8, Item::fixed(3).right());
        add(9, Item::fixed(2).right());
        add(11, Item::pinned().right());
        add(10, Item::pinned().right());
        self.snap.ids = ids;
        responsive::row(self, ui, &items, Self::filter_item);
    }

    fn filter_item(&mut self, slot: usize, ui: &mut egui::Ui, placed: Placed) {
        let i = self.snap.ids[slot];
        let in_menu = placed == Placed::Menu;
        match i {
            0 => {
                for (kind, name) in KINDS {
                    let on = self.snap.kinds.contains(kind);
                    if in_menu {
                        let mut v = on;
                        if ui.checkbox(&mut v, format!("Show {name}")).changed() {
                            self.engine.toggle_kind(kind);
                        }
                        continue;
                    }
                    let glyph = RichText::new(theme::kind_icon(kind).glyph())
                        .font(theme::icon_font(17.0))
                        .color(if on {
                            theme::kind_color(kind)
                        } else {
                            theme::dim()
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
            }
            1 => {
                if in_menu {
                    if ui.button("What the icons mean").clicked() {
                        self.legend_open = !self.legend_open;
                        ui.close();
                    }
                } else if ui
                    .add(
                        egui::Button::new(
                            RichText::new(theme::Icon::Question.glyph())
                                .font(theme::icon_font(15.0))
                                .color(theme::dim()),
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
            }
            2 => {
                let Placed::Inline(w) = placed else { return };
                let edit = ui.add(
                    TextEdit::singleline(&mut self.query_text)
                        .hint_text(if self.simple {
                            "Search"
                        } else {
                            "Path contains"
                        })
                        .desired_width(w)
                        .font(theme::mono_font()),
                );
                let edit = edit.on_hover_text("Search (Ctrl+F). Esc clears it.\nop:write|delete  p:chrome  k:reg  path:temp  -word excludes");
                if std::mem::take(&mut self.focus_search) {
                    edit.request_focus();
                }
                if edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.query_text.clear();
                    self.engine.set_query("");
                }
                if edit.changed() {
                    self.engine.set_query(&self.query_text);
                }
            }
            3 => {
                let on = self.snap.failures_only;
                if in_menu {
                    let mut v = on;
                    if ui
                        .checkbox(
                            &mut v,
                            if self.simple {
                                "Only problems"
                            } else {
                                "Failures only"
                            },
                        )
                        .changed()
                    {
                        self.engine.set_failures_only(v);
                    }
                    return;
                }
                let name = if self.simple {
                    "Only problems"
                } else {
                    "Failures only"
                };
                let label = if on {
                    RichText::new(format!("{} {name}", theme::FAIL_MARK)).color(theme::alarm())
                } else {
                    RichText::new(name)
                };
                if toggle(ui, on, label) {
                    self.engine.set_failures_only(!on);
                }
            }
            4..=6 => {
                let (name, on) = match i {
                    4 => ("Successful key opens", self.snap.show_ok),
                    5 => ("Show paging I/O", self.snap.show_paging),
                    _ => ("Hide unresolved", self.snap.hide_unresolved),
                };
                let flipped = if in_menu {
                    let mut v = on;
                    ui.checkbox(&mut v, name).changed()
                } else {
                    toggle(ui, on, name)
                };
                if flipped {
                    match i {
                        4 => self.engine.set_show_ok_open_key(!on),
                        5 => self.engine.set_show_paging(!on),
                        _ => self.engine.set_hide_unresolved(!on),
                    }
                }
            }
            7 => {
                if !self.at_bottom && ui.button("Jump to latest").clicked() {
                    self.table.scroll_to_end();
                    self.strip.marker = None;
                    ui.close();
                }
            }
            8 => {
                if ui
                    .add_enabled(self.stats_snap.0.stored > 0, egui::Button::new("Clear"))
                    .on_hover_text("Clear the display (Ctrl+X)")
                    .on_disabled_hover_text("Nothing to clear")
                    .clicked()
                {
                    self.clear_display();
                    ui.close();
                }
            }
            9 => {
                ui.add_enabled_ui(self.stats_snap.0.stored > 0, |ui| {
                    ui.menu_button("Export…", |ui| {
                        for (filtered, text) in
                            [(true, "The filtered view"), (false, "Everything stored")]
                        {
                            if ui.button(text).clicked() {
                                let engine = Arc::clone(&self.engine);
                                std::thread::spawn(move || {
                                    if let Some(path) =
                                        savedialog::save_jsonl("spyglass-trace.jsonl")
                                    {
                                        engine.export(filtered, path);
                                    }
                                });
                                ui.close();
                            }
                        }
                    });
                });
            }
            11 => {
                // Simple | Advanced, one segmented control.
                let mut pick = None;
                for (simple, name) in [(false, "Advanced"), (true, "Simple")] {
                    if toggle(ui, self.simple == simple, name) && self.simple != simple {
                        pick = Some(simple);
                    }
                }
                if let Some(s) = pick {
                    self.set_simple(s);
                }
            }
            _ => {
                if toggle(ui, self.details_open, "Details") {
                    self.details_open = !self.details_open;
                }
            }
        }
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
                    .map(|t| tracer_view::privacy::apply(&t).into_owned())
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
            ui.label(RichText::new("Select an event to see its details.").color(theme::dim()));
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

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        self.stats_snap = (
            lock(&self.engine.shared).stats(),
            self.engine.stats.lock().map(|s| *s).unwrap_or_default(),
        );
        ui.spacing_mut().item_spacing.x = 2.0;
        if self.simple {
            let missed = self.stats_snap.1.drops + self.stats_snap.1.etw_lost > 0;
            let items = [
                Item::pinned(),
                if missed {
                    Item::fixed(1)
                } else {
                    Item::fixed(9)
                },
                Item::pinned().flex(0.0, 700.0),
            ];
            responsive::row(self, ui, &items, Self::status_item_simple);
            return;
        }
        let paused = self.stats_snap.0.paused;
        let evicted = self.stats_snap.0.evicted > 0;
        let demo = self.engine.demo;
        // Higher priority number = moves into the menu earlier. The store size stays (its menu is
        // the budget presets); the notice takes what is left.
        let items = [
            Item::fixed(5), // 0 events/s
            Item::fixed(4), // 1 dropped
            Item::fixed(3), // 2 ETW lost
            Item::pinned(), // 3 store
            if evicted {
                Item::fixed(2)
            } else {
                Item::fixed(9)
            }, // 4 evicted (empty when none)
            if paused {
                Item::pinned()
            } else {
                Item::fixed(9)
            }, // 5 paused (empty when not)
            Item::fixed(6), // 6 elevated
            if demo { Item::fixed(7) } else { Item::fixed(9) }, // 7 demo
            Item::pinned().flex(0.0, 600.0), // 8 notice
        ];
        responsive::row(self, ui, &items, Self::status_item);
    }

    /// Simple mode: "Recording · N events", no ETW internals; a plain warning if events were missed.
    fn status_item_simple(&mut self, i: usize, ui: &mut egui::Ui, placed: Placed) {
        let (stats, live) = (self.stats_snap.0, self.stats_snap.1);
        let seg = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            bar(P.raised, 10, 4).show(ui, |ui| add(ui));
        };
        match i {
            0 => {
                let word = if stats.paused {
                    "Paused"
                } else if matches!(self.engine.phase(), Phase::Running | Phase::Synthetic(_)) {
                    "Recording"
                } else {
                    "Not recording"
                };
                seg(ui, &mut |ui| {
                    ui.label(format!("{word} · {} events", number(stats.stored as u64)));
                });
            }
            1 if live.drops + live.etw_lost > 0 => {
                if placed == Placed::Menu {
                    ui.label("Some activity was missed");
                    return;
                }
                seg(ui, &mut |ui| {
                    ui.label(RichText::new("Some activity was missed").color(theme::alarm()))
                        .on_hover_text(format!(
                            "The computer was too busy to hand over every event: {} dropped, {} lost by Windows. Switch to Advanced for details.",
                            number(live.drops),
                            number(live.etw_lost)
                        ));
                });
            }
            2 => {
                let Placed::Inline(w) = placed else { return };
                let notice = self
                    .engine
                    .notice
                    .lock()
                    .map(|n| n.clone())
                    .unwrap_or_default();
                if !notice.is_empty() {
                    seg(ui, &mut |ui| {
                        ui.add_sized(
                            [(w - 20.0).max(20.0), 18.0],
                            egui::Label::new(RichText::new(notice.clone()).color(theme::dim()))
                                .truncate(),
                        )
                        .on_hover_text(&notice);
                    });
                }
            }
            _ => {}
        }
    }

    fn status_item(&mut self, i: usize, ui: &mut egui::Ui, placed: Placed) {
        let (stats, live) = (self.stats_snap.0, self.stats_snap.1);
        let num = |s: String| RichText::new(s).font(theme::mono_font());
        let in_menu = placed == Placed::Menu;
        // Each segment is its own raised block; the base shows through between them.
        let seg = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            if in_menu {
                add(ui);
            } else {
                bar(P.raised, 10, 4).show(ui, |ui| add(ui));
            }
        };
        match i {
            0 => seg(ui, &mut |ui| {
                ui.label(num(format!("{} events/s", number(stats.eps_now))));
            }),
            1 => seg(ui, &mut |ui| {
                ui.label(num(format!("dropped {}", number(live.drops))));
            }),
            2 => seg(ui, &mut |ui| {
                ui.label(num(format!("ETW lost {}", number(live.etw_lost))));
            }),
            3 => seg(ui, &mut |ui| {
                let mb = self.engine.store_mb.load(Relaxed);
                let m = stats.store_bytes as f64 / 1_048_576.0;
                // One decimal below 10 MB, so a small store does not read as empty.
                let used = if m < 10.0 {
                    format!("{m:.1}")
                } else {
                    format!("{}", m.round())
                };
                let text = format!(
                    "store {used} / {} MB",
                    (stats.store_budget as f64 / 1_048_576.0).round()
                );
                ui.menu_button(num(text), |ui| {
                    ui.label(RichText::new("Event store size").color(theme::dim()));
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
            }),
            4 if stats.evicted > 0 => seg(ui, &mut |ui| {
                ui.label(num(format!("{} oldest events evicted", number(stats.evicted))))
                    .on_hover_text("The store is full: the oldest events make room for new ones. A larger store keeps more.");
            }),
            5 if stats.paused => seg(ui, &mut |ui| {
                ui.label(num(format!(
                    "paused, {} arrived since",
                    number(stats.arrived_while_paused)
                )));
            }),
            6 => seg(ui, &mut |ui| {
                ui.label(if self.engine.elevated {
                    "elevated"
                } else {
                    "not elevated"
                });
            }),
            7 if self.engine.demo => seg(ui, &mut |ui| {
                ui.label(RichText::new("demo data").color(theme::dim()));
            }),
            8 => {
                let Placed::Inline(w) = placed else { return };
                let notice = self
                    .engine
                    .notice
                    .lock()
                    .map(|n| n.clone())
                    .unwrap_or_default();
                if !notice.is_empty() {
                    seg(ui, &mut |ui| {
                        ui.add_sized(
                            [(w - 20.0).max(20.0), 18.0],
                            egui::Label::new(RichText::new(notice.clone()).color(theme::dim()))
                                .truncate(),
                        )
                        .on_hover_text(&notice);
                    });
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_lines)]
    fn layout(&mut self, ui: &mut egui::Ui, now: i64) {
        let shared = Arc::clone(&self.engine.shared);
        self.bands.clear();
        self.root_rect = ui.max_rect();
        let mut content = egui::Rect::NOTHING;
        let r = egui::Panel::top("targets")
            .frame(card(P.raised, theme::BAR_PAD_X, theme::BAR_PAD_Y))
            .show_separator_line(false)
            .show(ui, |ui| {
                self.target_bar(ui);
                content = ui.min_rect();
            });
        self.band(ui, "targets", &r.response.rect, content, false);
        {
            let g = lock(&shared);
            self.strip.alert_marks.clear();
            self.strip.alert_marks.extend(
                g.insights
                    .alerts()
                    .iter()
                    .filter(|a| a.severity >= tracer_engine::alerts::Severity::Medium)
                    .map(|a| (a.ts, a.severity == tracer_engine::alerts::Severity::High)),
            );
        }
        let mut strip_out = Default::default();
        let r = egui::Panel::top("strip")
            .frame(card(P.raised, 0, 0))
            .show_separator_line(false)
            .show(ui, |ui| {
                strip_out = self
                    .strip
                    .show(ui, &shared, now, self.engine.strip_pending_secs());
                content = ui.min_rect();
            });
        self.band(ui, "strip", &r.response.rect, content, false);
        let r = egui::Panel::top("filters")
            .frame(card(P.raised, theme::BAR_PAD_X, theme::BAR_PAD_Y))
            .show_separator_line(false)
            .show(ui, |ui| {
                self.filter_row(ui);
                content = ui.min_rect();
            });
        self.band(ui, "filters", &r.response.rect, content, false);
        let r = egui::Panel::bottom("status")
            .frame(card(P.raised, 0, 2))
            .show_separator_line(false)
            .show(ui, |ui| {
                self.status_bar(ui);
                content = ui.min_rect();
            });
        self.band(ui, "status", &r.response.rect, content, false);
        if self.details_open {
            let r = egui::Panel::right("details")
                .frame(card(P.raised, 14, 12))
                .show_separator_line(false)
                .default_size(400.0)
                .size_range(260.0..=900.0)
                .show(ui, |ui| self.details(ui));
            self.band(ui, "details", &r.response.rect, r.response.rect, true);
        }
        if !self.snap.rules.is_empty() {
            egui::Panel::top("chips")
                .frame(card(P.raised, theme::BAR_PAD_X, 2))
                .show_separator_line(false)
                .show(ui, |ui| self.chips_bar(ui));
        }
        let mut table_out = crate::table::TableOut::default();
        let mut acts: Vec<Act> = Vec::new();
        let central = egui::CentralPanel::default()
            .frame(card(P.base, 0, 2))
            .show(ui, |ui| {
                if self.empty_state(ui) {
                    table_out.at_bottom = true;
                    return;
                }
                let mctx = rowmenu::MenuCtx {
                    targets: &self.snap.targets,
                    bookmarks: &self.bookmarks,
                    simple: self.simple,
                };
                table_out =
                    self.table
                        .show(ui, &shared, &self.bookmarks, &mut |ui, r, cell, sel| {
                            rowmenu::row_menu(ui, r, cell, sel, &mctx, &mut acts)
                        })
            });
        self.band(
            ui,
            "table",
            &central.response.rect,
            central.response.rect,
            false,
        );
        if !acts.is_empty() {
            let ctx = ui.ctx().clone();
            self.apply(&ctx, acts);
        }
        self.at_bottom = table_out.at_bottom;
        if let Some(act) = strip_out.act.take() {
            self.strip_act(act);
        }
        if let Some(ts) = strip_out.clicked {
            let row = lock(&shared).rank_for_ts(ts);
            self.table.scroll_to_row(row);
        }

        // Motion: only the strip. The window never asks for frames from here: a clock thread steps
        // the strip while it has heat in view, the ticker advances the recording timer.
        self.engine.strip_active.store(strip_out.active, Relaxed);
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
            .frame(floating(16, 12))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "The shape says what happened; the colour says which kind of event it is.",
                    )
                    .color(theme::dim()),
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
                            ui.label(RichText::new(*words).color(theme::dim()));
                        });
                    }
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    row_icon(ui, theme::Icon::Dot.glyph(), theme::dim());
                    ui.label(RichText::new("Any other operation").font(theme::mono_font()));
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized(
                        [22.0, 18.0],
                        egui::Label::new(RichText::new(theme::FAIL_MARK).color(theme::alarm())),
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
            .frame(floating(12, 10))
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
                    ui.label(RichText::new("Loading…").color(theme::dim()));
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
                            // One clickable row painted by hand: a real widget with its own sense
                            // (the old row was a container re-sensed after the fact, which never
                            // received the click).
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), theme::ROW_HEIGHT),
                                Sense::click(),
                            );
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Button, true, p.name.as_str())
                            });
                            if resp.hovered() {
                                ui.painter().rect_filled(rect, 0.0, P.selected);
                            }
                            let font = theme::mono_font();
                            let mut x = rect.left() + 4.0;
                            for (text, color, w) in [
                                (p.name.as_str(), P.text, 190.0),
                                (&*p.pid.to_string(), theme::dim(), 60.0),
                                (p.path.as_deref().unwrap_or(""), theme::dim(), f32::MAX),
                            ] {
                                let clip = egui::Rect::from_min_max(
                                    pos2(x, rect.top()),
                                    pos2((x + w).min(rect.right()), rect.bottom()),
                                );
                                ui.painter().with_clip_rect(clip).text(
                                    pos2(x, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    text,
                                    font.clone(),
                                    color,
                                );
                                x += w;
                            }
                            if resp.clicked() {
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
        if theme::glass() && self.faux.is_none() {
            // The system backdrop shows through; every glass surface paints its own tint.
            [0.0, 0.0, 0.0, 0.0]
        } else {
            P.base.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // egui may run several passes per frame (a layout that changed asks for another one): the
        // frame is counted, timed and spaced on its first pass only.
        let first_pass = ui.ctx().current_pass_index() == 0;
        self.glass_tick(ui);
        if self.wallpaper_only {
            return;
        }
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
        self.shortcuts(ui.ctx());
        if self.filters_open {
            self.filters_window(ui.ctx());
        }
        if let Some(s) = self.shot.as_mut() {
            s.frame(ui.ctx());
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

        self.layout(ui, now);
        if self.picker_open {
            self.picker(ui.ctx());
        }
        self.dialogs(ui.ctx());
        self.pick_ui(ui.ctx());
        self.panels(ui.ctx());
        self.everyday(ui.ctx());
        self.save_settings();
        self.tour_window(ui.ctx());
        if self.demo_menu {
            self.demo_menu_area(ui.ctx());
        }
        if self.legend_open {
            self.legend(ui.ctx());
        }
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

#[cfg(test)]
mod layout_tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::NodeT;

    fn test_app(demo: bool, paused_text: bool) -> App {
        let engine = Engine::new(
            crate::engine::Settings {
                store_bytes: 4 << 20,
                capture: tracer_capture::CaptureConfig::default(),
                targets: vec!["discord.exe".into(), "steam.exe".into()],
                demo,
            },
            None,
        );
        if paused_text {
            lock(&engine.shared).pause();
        }
        let ctx_theme = |ctx: &egui::Context| theme::apply(ctx);
        let _ = ctx_theme;
        App::new(engine, false, false, false)
    }

    /// Interactive widget rects of one frame, as the accessibility tree reports them.
    fn rects(harness: &Harness<'_, App>, scale: f32) -> Vec<(String, egui::Rect)> {
        use egui::accesskit::Role;
        let mut out = Vec::new();
        for n in harness.root().children_recursive() {
            let node = n.accesskit_node();
            if !matches!(
                node.role(),
                Role::Button | Role::TextInput | Role::CheckBox | Role::MenuItem | Role::ComboBox
            ) {
                continue;
            }
            if let Some(b) = node.bounding_box() {
                let label = node.label().unwrap_or_default();
                out.push((
                    label,
                    egui::Rect::from_min_max(
                        egui::pos2(b.x0 as f32 / scale, b.y0 as f32 / scale),
                        egui::pos2(b.x1 as f32 / scale, b.y1 as f32 / scale),
                    ),
                ));
            }
        }
        out
    }

    /// Every band spans the whole window (equal, zero side insets) and its content sits with the
    /// same padding on the left and on the right (within 1 px), at several widths and scales.
    #[test]
    fn bands_are_flush_and_symmetric_at_every_width_and_scale() {
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            for width in [800.0f32, 1024.0, 1280.0, 1600.0, 1920.0] {
                for (demo, paused) in [(false, false), (true, true)] {
                    let mut harness = Harness::builder()
                        .with_size(egui::vec2(width, 500.0))
                        .with_pixels_per_point(scale)
                        .build_ui_state(
                            |ui, app: &mut App| {
                                theme::apply(ui.ctx());
                                app.layout(ui, now_filetime());
                            },
                            test_app(demo, paused),
                        );
                    harness.run();
                    let tol = 1.0 / scale + 0.01;
                    // The area the app owns (the host's own padding, if any, is not ours).
                    let screen = harness.state().root_rect;
                    let bands = harness.state().bands.clone();
                    assert!(bands.len() >= 4, "bands recorded: {bands:?}");
                    for b in &bands {
                        if b.name == "details" {
                            continue; // the drawer is flush on the right only
                        }
                        let (l, r) = (
                            b.panel.left() - screen.left(),
                            screen.right() - b.panel.right(),
                        );
                        assert!(
                            l.abs() <= tol && r.abs() <= tol && (l - r).abs() <= tol,
                            "{} at width {width} scale {scale}: left gap {l}, right gap {r}",
                            b.name
                        );
                        if matches!(b.name, "targets" | "strip" | "filters" | "status") {
                            let (cl, cr) = (
                                b.content.left() - b.panel.left(),
                                b.panel.right() - b.content.right(),
                            );
                            assert!(
                                (cl - cr).abs() <= tol,
                                "{} content padding at width {width} scale {scale}: left {cl}, right {cr}",
                                b.name
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn no_two_interactive_widgets_overlap_at_any_width_or_scale() {
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            for width in [800.0f32, 1024.0, 1280.0, 1600.0, 1920.0] {
                for (demo, paused) in [(false, false), (true, true)] {
                    let mut harness = Harness::builder()
                        .with_size(egui::vec2(width, 500.0))
                        .with_pixels_per_point(scale)
                        .build_ui_state(
                            |ui, app: &mut App| {
                                theme::apply(ui.ctx());
                                app.layout(ui, now_filetime());
                            },
                            test_app(demo, paused),
                        );
                    harness.run();
                    let r = rects(&harness, scale);
                    assert!(
                        r.len() >= 4,
                        "{width}@{scale}: only {} widgets found",
                        r.len()
                    );
                    for (i, (la, a)) in r.iter().enumerate() {
                        assert!(
                            a.max.x <= width + 0.5,
                            "{width}@{scale}: '{la}' runs past the window edge ({a:?})"
                        );
                        for (lb, b) in r.iter().skip(i + 1) {
                            let inter = a.intersect(*b);
                            assert!(
                                inter.width() <= 0.5 || inter.height() <= 0.5,
                                "{width}@{scale}: '{la}' {a:?} overlaps '{lb}' {b:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn app() -> App {
        let engine = Engine::new(
            crate::engine::Settings {
                store_bytes: 4 << 20,
                capture: tracer_capture::CaptureConfig::default(),
                targets: vec![],
                demo: false,
            },
            None,
        );
        App::new(engine, false, false, false)
    }

    /// Drives the real UI: ⌖ menu -> "Choose from list…" -> the list loads in the background ->
    /// typing filters it -> clicking a row adds that program as a target.
    #[test]
    fn choosing_a_program_from_the_list_adds_it_as_a_target() {
        let mut h = Harness::builder()
            .with_size(egui::vec2(1000.0, 600.0))
            .build_ui_state(
                |ui, app: &mut App| {
                    theme::apply(ui.ctx());
                    app.layout(ui, now_filetime());
                    if app.picker_open {
                        app.picker(ui.ctx());
                    }
                },
                app(),
            );
        h.run();
        h.get_by_label("⌖").click();
        h.run();
        h.get_by_label("Choose from list…").click();
        h.run();
        assert!(h.state().picker_open, "the picker must open");
        // The list loads on a worker thread, never on the UI thread.
        let t0 = std::time::Instant::now();
        while h.state().engine.processes.lock().unwrap().is_none() {
            assert!(t0.elapsed().as_secs() < 10, "the process list never loaded");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        h.run();
        let name = {
            let g = h.state().engine.processes.lock().unwrap();
            g.as_ref()
                .unwrap()
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case("explorer.exe") || p.name.ends_with(".exe"))
                .map(|p| p.name.clone())
                .unwrap()
        };
        h.state_mut().picker_filter = name.clone();
        h.run();
        h.get_all_by_label(&name)
            .next()
            .expect("row is listed")
            .click();
        h.run();
        let t = h.state().engine.targets.lock().unwrap().clone();
        assert!(
            t.iter().any(|x| x.eq_ignore_ascii_case(&name)),
            "clicking {name} must add it, targets: {t:?}"
        );
    }

    /// Drives the real toolbar: "Add target" -> a text box -> type a name -> Enter adds it.
    #[test]
    fn add_target_takes_a_typed_name() {
        let mut h = Harness::builder()
            .with_size(egui::vec2(1000.0, 600.0))
            .build_ui_state(
                |ui, app: &mut App| {
                    theme::apply(ui.ctx());
                    app.layout(ui, now_filetime());
                },
                app(),
            );
        h.run();
        h.get_by_label("Add target").click();
        h.run();
        assert!(h.state().adding_target, "the text box must open");
        // The toolbar's box comes before the search box in the tree.
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .expect("the add-target box")
            .type_text("notepad.exe");
        h.run();
        assert_eq!(h.state().target_text, "notepad.exe");
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        let t = h.state().engine.targets.lock().unwrap().clone();
        assert_eq!(t, ["notepad.exe"], "targets: {t:?}");
        assert!(!h.state().adding_target);
    }

    /// Pause does nothing while no events arrive, so it must read as disabled; Space must not
    /// toggle it either.
    #[test]
    fn pause_is_disabled_while_not_capturing() {
        let mut h = Harness::builder()
            .with_size(egui::vec2(1000.0, 600.0))
            .build_ui_state(
                |ui, app: &mut App| {
                    theme::apply(ui.ctx());
                    app.layout(ui, now_filetime());
                },
                app(),
            );
        h.run();
        h.get_by_label("Pause").click();
        h.run();
        assert!(
            !lock(&h.state().engine.shared).is_paused(),
            "a disabled button must not act"
        );
        assert!(!h.state().pause_allowed());
        h.state().toggle_pause();
        assert!(
            !lock(&h.state().engine.shared).is_paused(),
            "Space must not pause"
        );
    }

    #[test]
    fn the_camera_indicator_text_is_plain_and_lists_who_and_what() {
        use tracer_engine::consent::{ConsentUse, Device};
        let u = |d, app: &str| ConsentUse {
            device: d,
            subkey: app.into(),
            app: app.into(),
            started: true,
            ts: 0,
        };
        assert_eq!(
            device_use_text(&[u(Device::Camera, "Zoom.exe")]),
            "Camera: Zoom.exe, now"
        );
        assert_eq!(
            device_use_text(&[u(Device::Camera, "A"), u(Device::Microphone, "A")]),
            "Camera: A · Microphone: A, now"
        );
        assert_eq!(
            device_use_text(&[
                u(Device::Camera, "A"),
                u(Device::Camera, "B"),
                u(Device::Camera, "C")
            ]),
            "Camera: A, B +1, now"
        );
    }
}
