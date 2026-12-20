//! The right-click menu of a table row, the filter chips and the small dialogs (M7.1 step 3).
//!
//! The menu is drawn while the table is borrowed, so it never touches `App`: it reads a [`MenuCtx`]
//! and pushes [`Act`] values; `App::apply` performs them afterwards. Anything slow (hashing, the
//! process lookup, launching) runs on a worker thread and reports back through the outbox.

use super::{App, P, bar, number};
use crate::actions::{self, Launched, Launcher};
use crate::theme;
use eframe::egui::{self, RichText};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use tracer_engine::model::Kind;
use tracer_view::rules::{Action, Field, Rule, RuleSet};
use tracer_view::{RowData, lock};

/// What the user asked for in the menu.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Rule(Action, Field),
    HideBefore(i64),
    HideAfter(i64),
    Bookmark(Vec<u64>),
    ShowInExplorer(String),
    OpenInRegedit(String),
    Properties(String),
    ProgramFolder { pid: u32, name: String },
    ProgramDetails { pid: u32, name: String },
    Watch { name: String, children: bool },
    Unwatch(String),
    Copy(String),
    CopyRow(Vec<u64>),
    CopyJson(Vec<u64>),
    Search(String),
    VirusTotal { pid: u32, name: String },
    ShowDetails(u64),
}

/// Read-only facts the menu needs (built per frame from `App`'s fields).
pub struct MenuCtx<'a> {
    pub targets: &'a [String],
    pub bookmarks: &'a BTreeSet<u64>,
    pub simple: bool,
}

/// The raw failure name of a row, when it failed.
fn failure(r: &RowData) -> Option<&str> {
    (!r.result.is_empty()).then(|| r.result.as_str())
}

fn fields(r: &RowData) -> Vec<(String, Field)> {
    let mut v = Vec::new();
    if let Some(p) = &r.process {
        v.push((format!("This program ({p})"), Field::Program(p.to_string())));
    }
    v.push((format!("This PID ({})", r.pid), Field::Pid(r.pid)));
    let what = crate::plain::what(r.kind, r.op);
    v.push((
        format!("This operation ({what})"),
        Field::Operation(r.op.as_str().to_owned()),
    ));
    if let Some(path) = &r.path {
        v.push(("This path".to_owned(), Field::Path(path.to_string())));
        // A registry row's path IS the key; a file row's path is the file, so its folder is the parent.
        if r.kind == Kind::Registry {
            v.push((
                "This key and everything below it".to_owned(),
                Field::Subtree(path.to_string()),
            ));
        } else if let Some(dir) = actions::parent_folder(path) {
            v.push((
                "This file's folder and everything below it".to_owned(),
                Field::Subtree(dir.to_owned()),
            ));
        }
    }
    if let Some(res) = failure(r) {
        v.push((
            format!("This result ({})", crate::plain::result(res)),
            Field::Result(res.to_owned()),
        ));
    }
    v
}

/// The whole right-click menu of one row. `sel` is the current selection (the row is in it).
pub fn row_menu(
    ui: &mut egui::Ui,
    r: &RowData,
    cell: &str,
    sel: &BTreeSet<u64>,
    m: &MenuCtx<'_>,
    out: &mut Vec<Act>,
) {
    let many = sel.len() > 1;
    let seqs: Vec<u64> = if many {
        sel.iter().copied().collect()
    } else {
        vec![r.seq]
    };
    for (title, action) in [
        ("Include", Action::Include),
        ("Exclude", Action::Exclude),
        ("Highlight", Action::Highlight),
    ] {
        ui.menu_button(title, |ui| {
            for (label, field) in fields(r) {
                if ui.button(label).clicked() {
                    out.push(Act::Rule(action, field));
                    ui.close();
                }
            }
        });
    }
    if let Some(p) = &r.process
        && ui
            .button(format!("Only problems for {p}"))
            .on_hover_text(
                "Hide this program's successful events; other programs stay as they are.",
            )
            .clicked()
    {
        out.push(Act::Rule(
            Action::OnlyProblems,
            Field::Program(p.to_string()),
        ));
        ui.close();
    }
    ui.separator();
    if ui.button("Hide events before this one").clicked() {
        out.push(Act::HideBefore(r.ts));
        ui.close();
    }
    if ui.button("Hide events after this one").clicked() {
        out.push(Act::HideAfter(r.ts));
        ui.close();
    }
    let marked = m.bookmarks.contains(&r.seq);
    if ui
        .add(
            egui::Button::new(if marked {
                "Remove bookmark"
            } else {
                "Add bookmark"
            })
            .shortcut_text("Ctrl+B"),
        )
        .clicked()
    {
        out.push(Act::Bookmark(seqs.clone()));
        ui.close();
    }
    ui.separator();
    ui.menu_button("Jump to", |ui| {
        let file_like = matches!(r.kind, Kind::File | Kind::Image | Kind::Process);
        match (&r.path, r.kind) {
            (Some(p), Kind::Registry) => {
                if ui.button("Open key in Registry Editor").clicked() {
                    out.push(Act::OpenInRegedit(p.to_string()));
                    ui.close();
                }
            }
            (Some(p), _) if file_like => {
                if ui.button("Show in Explorer").clicked() {
                    out.push(Act::ShowInExplorer(p.to_string()));
                    ui.close();
                }
                if ui.button("File properties").clicked() {
                    out.push(Act::Properties(p.to_string()));
                    ui.close();
                }
            }
            _ => {
                ui.label(RichText::new("This event has no path").color(P.secondary));
            }
        }
        if let Some(p) = &r.process
            && ui.button("Open program's folder").clicked()
        {
            out.push(Act::ProgramFolder {
                pid: r.pid,
                name: p.to_string(),
            });
            ui.close();
        }
    });
    if let Some(p) = &r.process {
        ui.menu_button("Program", |ui| {
            if ui.button("Program details").clicked() {
                out.push(Act::ProgramDetails {
                    pid: r.pid,
                    name: p.to_string(),
                });
                ui.close();
            }
            let watched = m.targets.iter().any(|t| t.eq_ignore_ascii_case(p));
            if !watched && ui.button("Watch this program").clicked() {
                out.push(Act::Watch {
                    name: p.to_string(),
                    children: false,
                });
                ui.close();
            }
            if !watched && ui.button("Watch with child processes").clicked() {
                out.push(Act::Watch {
                    name: p.to_string(),
                    children: true,
                });
                ui.close();
            }
            if watched && ui.button("Stop watching").clicked() {
                out.push(Act::Unwatch(p.to_string()));
                ui.close();
            }
        });
    }
    ui.menu_button("Copy", |ui| {
        let mut item = |ui: &mut egui::Ui, label: &str, act: Act| {
            if ui.button(label).clicked() {
                out.push(act);
                ui.close();
            }
        };
        if !cell.is_empty() {
            item(ui, "Cell", Act::Copy(cell.to_owned()));
        }
        if let Some(p) = &r.path {
            item(ui, "Path", Act::Copy(p.to_string()));
        }
        item(ui, "Row (tab-separated)", Act::CopyRow(vec![r.seq]));
        item(ui, "Event as JSON", Act::CopyJson(vec![r.seq]));
        if many {
            item(
                ui,
                &format!("Selected rows ({})", number(sel.len() as u64)),
                Act::CopyRow(seqs.clone()),
            );
        }
    });
    ui.menu_button("Search online", |ui| {
        ui.label(
            RichText::new("Opens your browser with a web search for this text.").color(P.secondary),
        );
        let mut item = |ui: &mut egui::Ui, label: &str, text: String| {
            if ui.button(label).clicked() {
                out.push(Act::Search(text));
                ui.close();
            }
        };
        if let Some(p) = &r.path {
            item(ui, "The path", format!("\"{p}\""));
        }
        item(
            ui,
            "The operation",
            format!(
                "{} {} Windows",
                r.op.as_str(),
                crate::plain::what(r.kind, r.op)
            ),
        );
        if let Some(res) = failure(r) {
            item(ui, "The result", format!("{res} Windows error"));
        }
    });
    if let Some(p) = &r.process
        && ui
            .button("Check hash on VirusTotal")
            .on_hover_text("Computes the SHA-256 of the program on this PC and opens its VirusTotal page. Only the hash is sent, never the file.")
            .clicked()
    {
        out.push(Act::VirusTotal {
            pid: r.pid,
            name: p.to_string(),
        });
        ui.close();
    }
    ui.separator();
    if ui
        .add(egui::Button::new("Show details").shortcut_text("Enter"))
        .clicked()
    {
        out.push(Act::ShowDetails(r.seq));
        ui.close();
    }
    let _ = m.simple;
}

// ---- dialogs -------------------------------------------------------------------------------

pub enum Dialog {
    /// Something we would not start; the text can be copied instead.
    Copyable {
        why: String,
        text: String,
    },
    /// One-time confirmation before the first VirusTotal lookup.
    VirusTotal {
        pid: u32,
        name: String,
    },
    Program(Arc<Mutex<ProgInfo>>),
    /// The busiest programs around a moment on the strip.
    Top {
        ts: i64,
        list: Vec<(String, u64)>,
    },
}

#[derive(Default)]
pub struct ProgInfo {
    pub name: String,
    pub pid: u32,
    pub path: Option<String>,
    pub parent: Option<String>,
    pub started: Option<String>,
    pub signer: String,
    pub running: bool,
    pub done: bool,
}

/// Looks one process up in a fresh snapshot (off the UI thread).
fn find_process(pid: u32, name: &str) -> Option<etw_core::winutil::ProcessEntry> {
    etw_core::winutil::snapshot_processes()
        .ok()?
        .into_iter()
        .find(|p| (pid == 0 || p.pid == pid) && p.name.eq_ignore_ascii_case(name))
}

impl App {
    /// Rules as the view has them now.
    fn rules_now(&self) -> RuleSet {
        lock(&self.engine.shared).filter().rules.clone()
    }

    /// Changes the rules; the previous state goes on the undo stack (Ctrl+Z).
    pub(super) fn change_rules(&mut self, f: impl FnOnce(&mut RuleSet)) {
        let before = self.rules_now();
        let mut after = before.clone();
        f(&mut after);
        if after == before {
            return;
        }
        self.rules_undo.push(before);
        if self.rules_undo.len() > 100 {
            self.rules_undo.remove(0);
        }
        self.engine.edit_filter(move |flt| flt.rules = after);
    }

    pub(super) fn undo_rules(&mut self) {
        if let Some(prev) = self.rules_undo.pop() {
            self.engine.edit_filter(move |flt| flt.rules = prev);
        }
    }

    /// Every active rule as a removable chip. Nothing narrows the view without being listed here.
    pub(super) fn chips_bar(&mut self, ui: &mut egui::Ui) {
        let rules = self.snap.rules.clone();
        let mut remove: Option<usize> = None;
        let (mut clear_before, mut clear_after, mut clear_all) = (false, false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Filters").color(P.secondary));
            let chip = |ui: &mut egui::Ui, text: String, tint: egui::Color32| {
                ui.add(
                    egui::Button::new(RichText::new(format!("{text}  ✕")).color(tint))
                        .fill(P.control),
                )
                .on_hover_text("Remove this filter")
                .clicked()
            };
            for (i, r) in rules.rules.iter().enumerate() {
                let tint = if r.action == Action::Highlight {
                    P.accent
                } else {
                    P.text
                };
                if chip(ui, r.label(), tint) {
                    remove = Some(i);
                }
            }
            let clock = |ts: i64| {
                let mut s = String::new();
                tracer_view::style::time_of_day_into(&mut s, ts);
                s
            };
            if let Some(t) = rules.not_before
                && chip(ui, format!("From {}", clock(t)), P.text)
            {
                clear_before = true;
            }
            if let Some(t) = rules.not_after
                && chip(ui, format!("Until {}", clock(t)), P.text)
            {
                clear_after = true;
            }
            if ui
                .button("Clear all")
                .on_hover_text("Remove every filter chip (Ctrl+Z brings them back)")
                .clicked()
            {
                clear_all = true;
            }
        });
        if clear_all {
            self.change_rules(|s| *s = RuleSet::default());
        } else if clear_before {
            self.change_rules(|s| s.not_before = None);
        } else if clear_after {
            self.change_rules(|s| s.not_after = None);
        } else if let Some(i) = remove {
            self.change_rules(|s| {
                s.rules.remove(i);
            });
        }
    }

    pub(super) fn menu_ctx(&self) -> MenuCtx<'_> {
        MenuCtx {
            targets: &self.snap.targets,
            bookmarks: &self.bookmarks,
            simple: self.simple,
        }
    }

    fn launcher(&self) -> Launcher {
        Launcher
    }

    /// Starts something off the UI thread; a refusal becomes a "copy this instead" dialog.
    fn launch(&self, job: impl FnOnce(Launcher) -> Launched + Send + 'static) {
        let l = self.launcher();
        let outbox = Arc::clone(&self.outbox);
        let repaint = Arc::clone(&self.engine.repaint);
        let _ = std::thread::Builder::new()
            .name("launch".into())
            .spawn(move || {
                if let Launched::Refused { text, why } = job(l)
                    && let Ok(mut o) = outbox.lock()
                {
                    o.push(Dialog::Copyable {
                        why: why.to_owned(),
                        text,
                    });
                    repaint.request();
                }
            });
    }

    pub(super) fn tsv(&self, seq: u64) -> Option<String> {
        let e = lock(&self.engine.shared).event(seq)?;
        let v = serde_json::to_value(&e).ok()?;
        let g = |k: &str| {
            v.get(k)
                .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned))
        };
        let status = v
            .pointer("/detail/status_name")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let line = format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            g("ts").unwrap_or_default(),
            g("proc").unwrap_or_default(),
            g("pid").unwrap_or_default(),
            g("op").unwrap_or_default(),
            g("path").unwrap_or_default(),
            status
        );
        Some(tracer_view::privacy::apply(&line).into_owned())
    }

    /// Performs what the menu asked for.
    pub(super) fn apply(&mut self, ctx: &egui::Context, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Rule(a, f) => self.change_rules(|s| s.add(Rule::new(a, f))),
                Act::HideBefore(ts) => self.change_rules(|s| s.not_before = Some(ts)),
                Act::HideAfter(ts) => self.change_rules(|s| s.not_after = Some(ts)),
                Act::Bookmark(seqs) => {
                    for s in seqs {
                        if !self.bookmarks.remove(&s) {
                            self.bookmarks.insert(s);
                        }
                    }
                }
                Act::ShowInExplorer(p) => self.launch(move |l| l.show_in_explorer(&p)),
                Act::OpenInRegedit(p) => self.launch(move |l| l.open_in_regedit(&p)),
                Act::Properties(p) => self.launch(move |l| l.properties(&p)),
                Act::ProgramFolder { pid, name } => self.launch(move |l| {
                    match find_process(pid, &name).and_then(|p| p.path) {
                        Some(path) => match actions::parent_folder(&path) {
                            Some(dir) => l.open_folder(dir),
                            None => Launched::Refused {
                                text: path,
                                why: "This program has no folder.",
                            },
                        },
                        None => Launched::Refused {
                            text: name,
                            why: "The program is no longer running, so its folder is not known.",
                        },
                    }
                }),
                Act::ProgramDetails { pid, name } => self.show_program(pid, name),
                Act::Watch { name, children } => {
                    let mut t = self.snap.targets.clone();
                    if !t.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                        t.push(name);
                    }
                    if children {
                        self.engine.set_children(true);
                    }
                    self.engine.set_targets(t);
                }
                Act::Unwatch(name) => {
                    let t: Vec<String> = self
                        .snap
                        .targets
                        .iter()
                        .filter(|x| !x.eq_ignore_ascii_case(&name))
                        .cloned()
                        .collect();
                    self.engine.set_targets(t);
                }
                Act::Copy(text) => ctx.copy_text(text),
                Act::CopyRow(seqs) => {
                    let lines: Vec<String> = seqs.iter().filter_map(|s| self.tsv(*s)).collect();
                    ctx.copy_text(lines.join("\n"));
                }
                Act::CopyJson(seqs) => {
                    let shared = lock(&self.engine.shared);
                    let lines: Vec<String> = seqs
                        .iter()
                        .filter_map(|s| shared.event(*s))
                        .filter_map(|e| serde_json::to_string_pretty(&e).ok())
                        .collect();
                    drop(shared);
                    ctx.copy_text(lines.join("\n"));
                }
                Act::Search(text) => {
                    let url = actions::search_url(&text);
                    self.launch(move |l| l.open_url(&url));
                }
                Act::VirusTotal { pid, name } => {
                    if self.vt_confirmed {
                        self.virustotal(pid, name);
                    } else {
                        self.push_dialog(Dialog::VirusTotal { pid, name });
                    }
                }
                Act::ShowDetails(seq) => {
                    self.table.selected = Some(seq);
                    self.details_open = true;
                }
            }
        }
    }

    /// Hash the program on a worker, then open the VirusTotal page (or offer the URL to copy).
    pub(super) fn virustotal(&mut self, pid: u32, name: String) {
        let outbox = Arc::clone(&self.outbox);
        let repaint = Arc::clone(&self.engine.repaint);
        let launcher = self.launcher();
        let _ = std::thread::Builder::new().name("hash".into()).spawn(move || {
            let say = |why: &str, text: String| {
                if let Ok(mut o) = outbox.lock() {
                    o.push(Dialog::Copyable {
                        why: why.to_owned(),
                        text,
                    });
                }
                repaint.request();
            };
            let Some(path) = find_process(pid, &name).and_then(|p| p.path) else {
                return say(
                    "The program is no longer running, so its file is not known. Start it again while recording and retry.",
                    name,
                );
            };
            match actions::sha256_file(std::path::Path::new(&path)) {
                Ok(hash) => {
                    let url = actions::virustotal_url(&hash);
                    if let Launched::Refused { text, why } = launcher.open_url(&url) {
                        say(why, text);
                    }
                }
                Err(e) => say("The program's file could not be read.", format!("{path}: {e}")),
            }
        });
    }

    fn show_program(&mut self, pid: u32, name: String) {
        let info = Arc::new(Mutex::new(ProgInfo {
            name: name.clone(),
            pid,
            signer: "Checking…".to_owned(),
            ..ProgInfo::default()
        }));
        self.push_dialog(Dialog::Program(Arc::clone(&info)));
        let repaint = Arc::clone(&self.engine.repaint);
        let _ = std::thread::Builder::new()
            .name("program".into())
            .spawn(move || {
                let snap = etw_core::winutil::snapshot_processes().unwrap_or_default();
                let me = snap
                    .iter()
                    .find(|p| (pid == 0 || p.pid == pid) && p.name.eq_ignore_ascii_case(&name));
                let parent = me
                    .and_then(|m| snap.iter().find(|p| p.pid == m.ppid))
                    .map(|p| format!("{} (PID {})", p.name, p.pid));
                let path = me.and_then(|m| m.path.clone());
                let started = me.filter(|m| m.create_time > 0).map(|m| {
                    let mut s = String::new();
                    tracer_view::style::time_of_day_into(&mut s, m.create_time as i64);
                    s
                });
                let signer = match &path {
                    Some(p) => crate::signer::describe(std::path::Path::new(p)),
                    None => "Unknown (the program is not running)".to_owned(),
                };
                if let Ok(mut i) = info.lock() {
                    i.running = me.is_some();
                    i.path = path;
                    i.parent = parent;
                    i.started = started;
                    i.signer = signer;
                    i.done = true;
                }
                repaint.request();
            });
    }

    fn push_dialog(&mut self, d: Dialog) {
        self.next_dialog += 1;
        self.dialogs.push((self.next_dialog, d));
    }

    /// Moves dialogs from the workers' outbox to the screen and draws them.
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        let arrived: Vec<Dialog> = self
            .outbox
            .lock()
            .map(|mut o| o.drain(..).collect())
            .unwrap_or_default();
        for d in arrived {
            self.push_dialog(d);
        }
        let mut close: Vec<usize> = Vec::new();
        let mut confirm: Option<(u32, String)> = None;
        for (i, (id, d)) in self.dialogs.iter().enumerate() {
            let title = match d {
                Dialog::Copyable { .. } => "Not started",
                Dialog::VirusTotal { .. } => "Check on VirusTotal",
                Dialog::Program(_) => "Program details",
                Dialog::Top { .. } => "Top programs in this moment",
            };
            let mut open = true;
            egui::Window::new(title)
                .id(#[allow(deprecated)] egui::Id::new(("dialog", *id)))
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .frame(bar(P.raised, 16, 14).stroke(egui::Stroke::NONE))
                .show(ctx, |ui| match d {
                    Dialog::Copyable { why, text } => {
                        ui.set_max_width(460.0);
                        ui.label(why);
                        ui.add_space(6.0);
                        let mut shown = text.clone();
                        ui.add(
                            egui::TextEdit::multiline(&mut shown)
                                .font(theme::mono_font())
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Copy").clicked() {
                                ctx.copy_text(text.clone());
                            }
                            if ui.button("Close").clicked() {
                                close.push(i);
                            }
                        });
                    }
                    Dialog::VirusTotal { pid, name } => {
                        ui.set_max_width(460.0);
                        ui.label(format!(
                            "Spyglass will compute the SHA-256 fingerprint of {name} on this PC and open its VirusTotal page in your browser."
                        ));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Only the fingerprint (hash) is sent. The file itself is never uploaded.")
                                .color(P.secondary),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Check hash").clicked() {
                                confirm = Some((*pid, name.clone()));
                                close.push(i);
                            }
                            if ui.button("Cancel").clicked() {
                                close.push(i);
                            }
                        });
                    }
                    Dialog::Top { ts, list } => {
                        ui.set_min_width(300.0);
                        let mut when = String::new();
                        tracer_view::style::time_of_day_into(&mut when, *ts);
                        ui.label(RichText::new(format!("Around {when} (5 seconds)")).color(P.secondary));
                        if list.is_empty() {
                            ui.label("Nothing was recorded then.");
                        }
                        for (name, n) in list {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(name).font(theme::mono_font()));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| ui.label(format!("{} events", number(*n))),
                                );
                            });
                        }
                        if ui.button("Close").clicked() {
                            close.push(i);
                        }
                    }
                    Dialog::Program(info) => {
                        let Ok(p) = info.lock() else { return };
                        ui.set_min_width(380.0);
                        egui::Grid::new(("prog", *id)).num_columns(2).show(ui, |ui| {
                            let row = |ui: &mut egui::Ui, k: &str, v: &str| {
                                ui.label(RichText::new(k).color(P.secondary));
                                ui.label(RichText::new(v).font(theme::mono_font()));
                                ui.end_row();
                            };
                            row(ui, "Program", &p.name);
                            row(ui, "PID", &p.pid.to_string());
                            let wait = |s: &Option<String>| match (s, p.done) {
                                (Some(s), _) => s.clone(),
                                (None, true) => "Unknown (no longer running)".to_owned(),
                                (None, false) => "Looking…".to_owned(),
                            };
                            row(ui, "File", &wait(&p.path));
                            row(ui, "Started by", &wait(&p.parent));
                            row(ui, "Started at", &wait(&p.started));
                            row(ui, "Signed by", &p.signer);
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if let Some(path) = &p.path
                                && ui.button("Copy file path").clicked()
                            {
                                ctx.copy_text(path.clone());
                            }
                            if ui.button("Close").clicked() {
                                close.push(i);
                            }
                        });
                    }
                });
            if !open {
                close.push(i);
            }
        }
        close.sort_unstable();
        close.dedup();
        for i in close.into_iter().rev() {
            self.dialogs.remove(i);
        }
        if let Some((pid, name)) = confirm {
            self.vt_confirmed = true;
            self.virustotal(pid, name);
        }
    }
}

impl App {
    /// `--demo-menu` (screenshots): a few filter chips and the row menu drawn open on the first row.
    pub fn demo_setup(&mut self) {
        self.demo_menu = true;
        self.change_rules(|s| {
            s.add(Rule::new(
                Action::Exclude,
                Field::Program("steam.exe".into()),
            ));
            s.add(Rule::new(
                Action::Highlight,
                Field::Operation("Write".into()),
            ));
            s.add(Rule::new(
                Action::Exclude,
                Field::Subtree("C:\\Windows".into()),
            ));
        });
    }

    pub(super) fn demo_menu_area(&mut self, ctx: &egui::Context) {
        let Some(row) = self.table.first_row() else {
            return;
        };
        let mut acts = Vec::new();
        let sel = BTreeSet::from([row.seq]);
        #[allow(deprecated)]
        let area = egui::Area::new(egui::Id::new("demo-menu"));
        area.fixed_pos(egui::pos2(330.0, 260.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_width(230.0);
                    let m = self.menu_ctx();
                    rowmenu_draw(ui, &row, &sel, &m, &mut acts);
                });
            });
    }
}

fn rowmenu_draw(
    ui: &mut egui::Ui,
    row: &RowData,
    sel: &BTreeSet<u64>,
    m: &MenuCtx<'_>,
    acts: &mut Vec<Act>,
) {
    let cell = row.path.as_deref().unwrap_or("");
    row_menu(ui, row, cell, sel, m, acts);
}

/// Half of the window the strip's menu looks at (2.5 s in FILETIME ticks).
const MOMENT_HALF: i64 = 25_000_000;

impl App {
    /// A choice from the thermal strip's right-click menu.
    pub(super) fn strip_act(&mut self, act: crate::strip::StripAct) {
        use crate::strip::StripAct;
        match act {
            StripAct::JumpHere(ts) => {
                let row = lock(&self.engine.shared).rank_for_ts(ts);
                self.table.scroll_to_row(row);
            }
            StripAct::OnlyRange(ts) => self.change_rules(|s| {
                s.not_before = Some(ts - MOMENT_HALF);
                s.not_after = Some(ts + MOMENT_HALF);
            }),
            StripAct::TopPrograms(ts) => {
                let list = lock(&self.engine.shared).top_processes_between(
                    ts - MOMENT_HALF,
                    ts + MOMENT_HALF,
                    8,
                );
                self.push_dialog(Dialog::Top { ts, list });
            }
            StripAct::StopWatching(name) => self.unwatch(&name),
        }
    }

    pub(super) fn unwatch(&mut self, name: &str) {
        let t: Vec<String> = self
            .snap
            .targets
            .iter()
            .filter(|x| !x.eq_ignore_ascii_case(name))
            .cloned()
            .collect();
        self.engine.set_targets(t);
    }
}
