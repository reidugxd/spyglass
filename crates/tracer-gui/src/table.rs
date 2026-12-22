//! The event table (M7 S4/S5): custom-painted, virtualized, with a cache of formatted cells.
//!
//! Hot path per frame: `ViewState::fill_rows` (shared strings, no allocation) -> [`RowCache::lookup`]
//! for each VISIBLE row -> paint the cached cells. A row is formatted only the first time it becomes
//! visible; formatting writes into per-cell `String` buffers whose capacity is reserved once per
//! layout, so it never allocates either. The text layout (egui's `Galley`) of a cell is created
//! when the row is formatted and reused by every later frame. What egui itself allocates per
//! frame (shape lists, the layout of new rows) is egui's and is reported separately by a test.
//!
//! Columns: time | process | pid | kind glyph + operation | path (directory in secondary text, the
//! file or key name in primary text) | result (a cross and the status for failures only).

use crate::theme::{self, P};
use eframe::egui::{self, Color32, FontId, Rect, RichText, Sense, pos2, vec2};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;
use tracer_engine::alerts::{Alert, Severity};
use tracer_view::style::{ellipsize_middle_into, time_of_day_into};
use tracer_view::{RowData, Shared, lock};

/// Draws the context menu of a row: the row, the text of the clicked cell, the selection.
pub type RowMenu<'a> = dyn FnMut(&mut egui::Ui, &RowData, &str, &BTreeSet<u64>) + 'a;

pub const COLS: usize = 8;
pub const C_TIME: usize = 0;
pub const C_PROC: usize = 1;
pub const C_PID: usize = 2;
pub const C_GLYPH: usize = 3;
pub const C_OP: usize = 4;
pub const C_DIR: usize = 5;
pub const C_NAME: usize = 6;
pub const C_RESULT: usize = 7;
const HEADERS_SIMPLE: [(&str, usize); 5] = [
    ("Time", C_TIME),
    ("Program", C_PROC),
    ("What happened", C_GLYPH),
    ("Where", C_DIR),
    ("Result", C_RESULT),
];
const HEADERS: [(&str, usize); 6] = [
    ("Time", C_TIME),
    ("Process", C_PROC),
    ("PID", C_PID),
    ("Operation", C_GLYPH),
    ("Path", C_DIR),
    ("Result", C_RESULT),
];

/// Maximum characters of each column (the path columns take what the window leaves).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub chars: [u16; COLS],
    /// Simple mode: no PID column, plain words for the operation and the result.
    pub simple: bool,
    pub hide_time: bool,
    pub hide_pid: bool,
}

/// The columns the user can drag (the path column takes what is left).
pub const RESIZABLE: [usize; 5] = [C_TIME, C_PROC, C_PID, C_OP, C_RESULT];
const MAX_CHARS: u16 = 80;

/// Narrowest a column may be dragged to.
pub fn min_chars(col: usize, simple: bool) -> u16 {
    match col {
        C_TIME => 8,
        C_PROC => 8,
        C_PID => 4,
        C_OP => {
            if simple {
                12
            } else {
                6
            }
        }
        _ => 8,
    }
}

/// Characters of the fixed columns and the gaps between them (two characters between columns).
const FIXED: [u16; COLS] = [12, 18, 7, 1, 11, 0, 0, 26];
/// Simple mode: time, program, icon, plain words (22), result (28); the PID column is gone.
const FIXED_SIMPLE: [u16; COLS] = [12, 18, 0, 1, 22, 0, 0, 28];

impl Layout {
    pub fn for_width(width_chars: usize) -> Self {
        Self::for_mode(width_chars, false)
    }

    pub fn for_mode(width_chars: usize, simple: bool) -> Self {
        Self::for_view(width_chars, simple, false, false)
    }
    pub fn for_view(width_chars: usize, simple: bool, hide_time: bool, hide_pid: bool) -> Self {
        Self::for_cols(width_chars, simple, hide_time, hide_pid, &[0; COLS])
    }

    /// `ov`: the user's column widths in characters (0 = the default), see [`RESIZABLE`].
    pub fn for_cols(
        width_chars: usize,
        simple: bool,
        hide_time: bool,
        hide_pid: bool,
        ov: &[u16; COLS],
    ) -> Self {
        let mut chars = if simple { FIXED_SIMPLE } else { FIXED };
        for c in RESIZABLE {
            if ov[c] > 0 {
                chars[c] = ov[c].clamp(min_chars(c, simple), MAX_CHARS);
            }
        }
        if hide_time {
            chars[C_TIME] = 0;
        }
        if hide_pid || simple {
            chars[C_PID] = 0;
        }
        let gap = |c: usize| {
            if chars[c] > 0 {
                usize::from(chars[c]) + 2
            } else {
                0
            }
        };
        // Time, program and pid with their gaps, the icon (1 + 2), the operation, the gap before
        // the result, and the result itself.
        let fixed = gap(C_TIME)
            + gap(C_PROC)
            + gap(C_PID)
            + 3
            + gap(C_OP)
            + 2
            + usize::from(chars[C_RESULT]);
        let path = width_chars.saturating_sub(fixed).clamp(10, 1000) as u16;
        chars[C_DIR] = path;
        chars[C_NAME] = path;
        Layout {
            chars,
            simple,
            hide_time,
            hide_pid,
        }
    }

    /// Characters available to the whole path (directory plus name).
    pub fn path_chars(&self) -> usize {
        usize::from(self.chars[C_DIR])
    }
}

pub struct Cell<G> {
    pub text: String,
    pub galley: Option<G>,
}

struct Slot<G> {
    seq: u64,
    epoch: u64,
    cells: [Cell<G>; COLS],
}

/// A direct-mapped cache of formatted rows, keyed by sequence number. A row never changes once
/// stored, so an entry is valid until the layout or the text rendering changes (the epoch).
pub struct RowCache<G> {
    slots: Vec<Slot<G>>,
    epoch: u64,
    layout: Layout,
    pub hits: u64,
    pub misses: u64,
}

impl<G> RowCache<G> {
    pub fn new(slots: usize, layout: Layout) -> Self {
        let mut c = RowCache {
            slots: Vec::new(),
            epoch: 1,
            layout,
            hits: 0,
            misses: 0,
        };
        c.grow(slots.max(8));
        c
    }

    fn grow(&mut self, n: usize) {
        let cap = |c: usize| usize::from(self.layout.chars[c]) * 4 + 16;
        let caps: [usize; COLS] = std::array::from_fn(cap);
        self.slots = (0..n)
            .map(|_| Slot {
                seq: u64::MAX,
                epoch: 0,
                cells: std::array::from_fn(|c| Cell {
                    text: String::with_capacity(caps[c]),
                    galley: None,
                }),
            })
            .collect();
    }

    /// Makes sure at least `n` rows can be cached at once (a window needs its visible rows plus
    /// some margin; growing drops the cache and is rare).
    pub fn ensure_slots(&mut self, n: usize) {
        if self.slots.len() < n {
            self.grow(n.next_power_of_two());
        }
    }

    /// A different layout (window resized) invalidates every cell and re-reserves the buffers.
    pub fn set_layout(&mut self, layout: Layout) {
        if layout == self.layout {
            return;
        }
        self.layout = layout;
        self.epoch += 1;
        for slot in &mut self.slots {
            for (c, cell) in slot.cells.iter_mut().enumerate() {
                cell.galley = None;
                let want = usize::from(layout.chars[c]) * 4 + 16;
                cell.text.reserve(want.saturating_sub(cell.text.capacity()));
            }
        }
    }

    /// The text itself changes (privacy mode toggled): every cell must be formatted again.
    pub fn invalidate_text(&mut self) {
        self.epoch += 1;
    }

    /// Text rendering changed (pixels per point, fonts): keep the text, drop the layouts.
    pub fn invalidate_layouts(&mut self) {
        self.epoch += 1;
        for slot in &mut self.slots {
            for cell in &mut slot.cells {
                cell.galley = None;
            }
        }
    }

    /// The slot index of `row`, formatting it first if it is not cached. The flag tells the caller
    /// the cells were just (re)formatted and have no layout yet.
    pub fn lookup(&mut self, row: &RowData) -> (usize, bool) {
        let i = (row.seq % self.slots.len() as u64) as usize;
        let slot = &mut self.slots[i];
        if slot.seq == row.seq && slot.epoch == self.epoch {
            self.hits += 1;
            return (i, false);
        }
        self.misses += 1;
        slot.seq = row.seq;
        slot.epoch = self.epoch;
        format_row(&mut slot.cells, row, &self.layout);
        (i, true)
    }

    pub fn cells(&mut self, i: usize) -> &mut [Cell<G>; COLS] {
        &mut self.slots[i].cells
    }
}

/// Writes the cells of `r` into their (cleared) buffers.
fn format_row<G>(cells: &mut [Cell<G>; COLS], r: &RowData, l: &Layout) {
    for c in cells.iter_mut() {
        c.text.clear();
        c.galley = None;
    }
    if l.chars[C_TIME] > 0 {
        time_of_day_into(&mut cells[C_TIME].text, r.ts);
    }
    ellipsize_middle_into(
        &mut cells[C_PROC].text,
        r.process.as_deref().unwrap_or("?"),
        usize::from(l.chars[C_PROC]),
    );
    if l.chars[C_PID] > 0 {
        let _ = write!(cells[C_PID].text, "{}", r.pid);
    }
    cells[C_GLYPH]
        .text
        .push(theme::event_icon(r.kind, r.op).icon.glyph());
    cells[C_OP].text.push_str(if l.simple {
        crate::plain::what(r.kind, r.op)
    } else {
        r.op.as_str()
    });
    match r.path.as_deref() {
        Some(p) => push_path(cells, &tracer_view::privacy::apply(p), l.path_chars()),
        None => cells[C_NAME].text.push_str("(unresolved)"),
    }
    if !r.result.is_empty() {
        let t = &mut cells[C_RESULT].text;
        t.push_str(theme::FAIL_MARK);
        t.push(' ');
        let text = if l.simple {
            crate::plain::result(r.result.as_str())
        } else {
            r.result.as_str()
        };
        ellipsize_middle_into(t, text, usize::from(l.chars[C_RESULT]) - 2);
    }
}

/// Splits a path into directory and name. When it does not fit, the directory gives way (middle
/// ellipsis) so the file or key name stays whole; a name longer than the column is ellipsized itself.
fn push_path<G>(cells: &mut [Cell<G>; COLS], path: &str, max: usize) {
    let (dir, name) = path.rsplit_once('\\').map_or(("", path), |(d, n)| {
        // keep the trailing backslash with the directory
        (&path[..d.len() + 1], n)
    });
    let total = path.chars().count();
    if total <= max {
        cells[C_DIR].text.push_str(dir);
        cells[C_NAME].text.push_str(name);
        return;
    }
    let name_chars = name.chars().count();
    if name_chars >= max {
        ellipsize_middle_into(&mut cells[C_NAME].text, name, max);
    } else {
        ellipsize_middle_into(&mut cells[C_DIR].text, dir, max - name_chars);
        cells[C_NAME].text.push_str(name);
    }
}

fn cell_color(col: usize, r: &RowData) -> Color32 {
    match col {
        C_TIME | C_PID | C_DIR => theme::dim(),
        C_GLYPH => theme::icon_color(r.kind, theme::event_icon(r.kind, r.op).dim),
        C_RESULT => theme::alarm(),
        C_NAME => theme::name_color(r.severity),
        _ => P.text,
    }
}

/// What a frame of the table tells the app.
#[derive(Debug, Clone, Copy, Default)]
pub struct TableOut {
    /// A row was clicked this frame.
    pub clicked: Option<u64>,
    /// The view is scrolled to its newest rows (so it follows new events).
    pub at_bottom: bool,
}

/// The events that raised an alert, keyed the way a table row can be matched to them.
fn alert_marks(alerts: &[Alert]) -> BTreeMap<(i64, u32), Severity> {
    let mut marks = BTreeMap::new();
    for a in alerts {
        let worst = marks.entry((a.ts, a.pid)).or_insert(a.severity);
        *worst = a.severity.max(*worst);
    }
    marks
}

/// The table widget's state: the cache, the reused row buffer and the selection.
pub struct Table {
    /// (time, pid) of the events that raised an alert, with the worst severity among them.
    marks: BTreeMap<(i64, u32), Severity>,
    marks_gen: u64,
    cache: RowCache<Arc<egui::Galley>>,
    rows: Vec<RowData>,
    ppp: f32,
    font: FontId,
    icon_font: FontId,
    /// The selected row (a sequence number; rows never change once stored).
    pub selected: Option<u64>,
    /// Every selected row (Ctrl/Shift click); `selected` is the one the drawer shows.
    pub multi: BTreeSet<u64>,
    anchor_row: Option<usize>,
    menu_row: Option<RowData>,
    menu_cell: String,
    pending_offset: Option<f32>,
    viewport_h: f32,
    /// Stay on the newest rows as events arrive. A jump to a moment turns it off; scrolling back
    /// to the bottom or `scroll_to_end` turns it on.
    follow: bool,
    /// Simple mode (plain words, no PID column).
    pub simple: bool,
    /// Columns the user hid from the header menu.
    pub hide_time: bool,
    pub hide_pid: bool,
    /// The user's column widths in characters (0 = default): [simple, advanced].
    pub cols: [[u16; COLS]; 2],
    drag_acc: f32,
}

impl Table {
    pub fn new() -> Self {
        Table {
            cache: RowCache::new(256, Layout::for_width(160)),
            rows: Vec::with_capacity(256),
            ppp: 0.0,
            font: theme::mono_font(),
            icon_font: theme::icon_font(theme::ROW_ICON_SIZE),
            selected: None,
            multi: BTreeSet::new(),
            marks: BTreeMap::new(),
            marks_gen: 0,
            anchor_row: None,
            menu_row: None,
            menu_cell: String::new(),
            pending_offset: None,
            viewport_h: 400.0,
            follow: true,
            simple: true,
            hide_time: false,
            hide_pid: false,
            cols: [[0; COLS]; 2],
            drag_acc: 0.0,
        }
    }

    /// Privacy mode was toggled: every cached cell is formatted again.
    pub fn invalidate_text(&mut self) {
        self.cache.invalidate_text();
    }

    #[cfg(test)]
    pub fn cache_stats(&self) -> (u64, u64) {
        (self.cache.hits, self.cache.misses)
    }

    /// Forgets every selection and the row a context menu was opened on (after Clear).
    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.multi.clear();
        self.menu_row = None;
        self.anchor_row = None;
    }

    /// Drag handles on the column borders of the header (drag to resize, double-click to fit).
    /// Runs once per frame on the header only, never per row.
    fn resize_handles(
        &mut self,
        ui: &mut egui::Ui,
        hrect: Rect,
        g: &Geometry,
        l: &Layout,
        cw: f32,
    ) {
        let mode = usize::from(!self.simple);
        for col in RESIZABLE {
            if l.chars[col] == 0 {
                continue;
            }
            let x = if col == C_RESULT {
                g.x(C_RESULT) - cw
            } else {
                g.x(col) + f32::from(l.chars[col]) * cw + cw
            };
            let rect = Rect::from_center_size(pos2(x, hrect.center().y), vec2(8.0, hrect.height()));
            let id = ui.make_persistent_id(("column-resize", col));
            let resp = ui.interact(rect, id, Sense::click_and_drag());
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                ui.painter().line_segment(
                    [pos2(x, hrect.top() + 4.0), pos2(x, hrect.bottom() - 4.0)],
                    egui::Stroke::new(1.0, theme::dim()),
                );
            }
            if resp.dragged() {
                let dx = resp.drag_delta().x / cw;
                self.drag_acc += if col == C_RESULT { -dx } else { dx };
                let steps = self.drag_acc.trunc();
                if steps != 0.0 {
                    self.drag_acc -= steps;
                    let now = i32::from(l.chars[col]) + steps as i32;
                    self.cols[mode][col] = now
                        .clamp(i32::from(min_chars(col, self.simple)), i32::from(MAX_CHARS))
                        as u16;
                }
            } else if resp.drag_stopped() {
                self.drag_acc = 0.0;
            }
            if resp.double_clicked() {
                let fit = self.fit_chars(col);
                self.cols[mode][col] = fit;
            }
        }
    }

    /// The width that shows every visible row of `col` whole (and its title).
    fn fit_chars(&mut self, col: usize) -> u16 {
        let text_col = col;
        let mut best = HEADERS
            .iter()
            .chain(HEADERS_SIMPLE.iter())
            .find(|(_, c)| *c == col || (col == C_OP && *c == C_GLYPH))
            .map_or(0, |(t, _)| t.chars().count());
        let rows = std::mem::take(&mut self.rows);
        for r in &rows {
            let (slot, _) = self.cache.lookup(r);
            best = best.max(self.cache.cells(slot)[text_col].text.chars().count());
        }
        self.rows = rows;
        (best as u16).clamp(min_chars(col, self.simple), MAX_CHARS)
    }

    /// The first row drawn last frame (screenshots only).
    pub fn first_row(&self) -> Option<RowData> {
        self.rows.first().cloned()
    }

    /// Scrolls so that `row` (an index into the filtered view) is in the middle of the table.
    pub fn scroll_to_row(&mut self, row: usize) {
        let y = row as f32 * theme::ROW_HEIGHT - self.viewport_h / 2.0;
        self.pending_offset = Some(y.max(0.0));
        self.follow = false;
    }

    /// Scrolls to the newest rows; the table follows new events from there.
    pub fn scroll_to_end(&mut self) {
        self.pending_offset = Some(f32::MAX / 4.0);
        self.follow = true;
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        view: &Shared,
        bookmarks: &BTreeSet<u64>,
        menu: &mut RowMenu<'_>,
    ) -> TableOut {
        {
            let g = lock(view);
            if self.marks_gen != g.insights.alert_generation() {
                self.marks_gen = g.insights.alert_generation();
                self.marks = alert_marks(g.insights.alerts());
            }
        }
        let ppp = ui.ctx().pixels_per_point();
        if (ppp - self.ppp).abs() > f32::EPSILON {
            self.ppp = ppp;
            self.cache.invalidate_layouts();
        }
        let cw = ui.fonts_mut(|f| f.glyph_width(&self.font, 'M'));
        let width = ui.available_width();
        let layout = Layout::for_cols(
            ((width - 2.0 * theme::CELL_PAD) / cw) as usize,
            self.simple,
            self.hide_time,
            self.hide_pid,
            &self.cols[usize::from(!self.simple)],
        );
        self.cache.set_layout(layout);

        // Header: secondary text on the raised surface.
        let (hrect, hresp) =
            ui.allocate_exact_size(vec2(width, theme::ROW_HEIGHT + 6.0), Sense::click());
        hresp.context_menu(|ui| {
            ui.label(RichText::new("Columns").color(theme::dim()));
            let mut t = !self.hide_time;
            if ui.checkbox(&mut t, "Time").changed() {
                self.hide_time = !t;
            }
            ui.add_enabled_ui(!self.simple, |ui| {
                let mut p = !self.hide_pid;
                if ui
                    .checkbox(&mut p, "PID")
                    .on_disabled_hover_text("Switch to Advanced to show the PID")
                    .changed()
                {
                    self.hide_pid = !p;
                }
            });
            ui.separator();
            if ui.button("Reset columns").clicked() {
                self.hide_time = false;
                self.hide_pid = false;
                ui.close();
            }
        });
        ui.painter().rect_filled(hrect, 0.0, P.raised);
        let g = Geometry::new(
            hrect.left() + theme::CELL_PAD,
            hrect.right() - theme::CELL_PAD,
            cw,
            &layout,
        );
        let headers: &[(&str, usize)] = if self.simple {
            &HEADERS_SIMPLE
        } else {
            &HEADERS
        };
        for &(title, col) in headers {
            if (col == C_TIME && self.hide_time) || (col == C_PID && self.hide_pid) {
                continue;
            }
            ui.painter().text(
                pos2(g.x(col), hrect.center().y),
                egui::Align2::LEFT_CENTER,
                title,
                theme::ui_font(12.5),
                theme::dim(),
            );
        }
        self.resize_handles(ui, hrect, &g, &layout, cw);

        let total = lock(view).visible_len();
        // A scrollbar that reserves a column on the right would make the right inset larger than the
        // left one; a floating bar overlays the rows instead.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(self.follow);
        if let Some(y) = self.pending_offset.take() {
            area = area.vertical_scroll_offset(y);
        }
        let mut out = TableOut::default();
        let result = area.show_viewport(ui, |ui, viewport| {
            let (rect, resp) = ui.allocate_exact_size(
                vec2(width, total as f32 * theme::ROW_HEIGHT),
                Sense::click(),
            );
            let first = (viewport.min.y / theme::ROW_HEIGHT).floor().max(0.0) as usize;
            let last = ((viewport.max.y / theme::ROW_HEIGHT).ceil() as usize + 1).min(total);
            let n = last.saturating_sub(first);
            self.cache.ensure_slots(n * 2);
            lock(view).fill_rows(first, n, &mut self.rows);
            let mods = ui.input(|i| i.modifiers);
            if (resp.clicked() || resp.secondary_clicked())
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let row = ((pos.y - rect.top()) / theme::ROW_HEIGHT).floor().max(0.0) as usize;
                let hit = row
                    .checked_sub(first)
                    .and_then(|k| self.rows.get(k))
                    .map(|r| (r.seq, r.clone()));
                if hit.is_none() {
                    self.menu_row = None;
                }
                if let Some((seq, data)) = hit {
                    if resp.secondary_clicked() {
                        // A right-click on a row outside the selection selects just that row.
                        if !self.multi.contains(&seq) {
                            self.multi.clear();
                            self.multi.insert(seq);
                            self.anchor_row = Some(row);
                        }
                        let simple = self.simple;
                        let cols: &[usize] = if simple {
                            &[C_TIME, C_PROC, C_GLYPH, C_DIR, C_RESULT]
                        } else {
                            &[C_TIME, C_PROC, C_PID, C_GLYPH, C_DIR, C_RESULT]
                        };
                        let col = cols
                            .iter()
                            .copied()
                            .rev()
                            .find(|&c| g.x(c) <= pos.x)
                            .unwrap_or(C_TIME);
                        self.menu_cell = match col {
                            C_DIR => {
                                tracer_view::privacy::apply(data.path.as_deref().unwrap_or(""))
                                    .into_owned()
                            }
                            C_RESULT => data.result.as_str().to_owned(),
                            C_PROC => data.process.as_deref().unwrap_or("").to_owned(),
                            _ => {
                                let (s, _) = self.cache.lookup(&data);
                                let c = if col == C_GLYPH { C_OP } else { col };
                                self.cache.cells(s)[c].text.clone()
                            }
                        };
                        self.menu_row = Some(data);
                    } else if mods.command {
                        if !self.multi.remove(&seq) {
                            self.multi.insert(seq);
                        }
                        self.anchor_row = Some(row);
                    } else if mods.shift && self.anchor_row.is_some() {
                        let a = self.anchor_row.unwrap_or(row);
                        let (lo, hi) = (a.min(row), a.max(row));
                        let mut span = Vec::new();
                        lock(view).fill_rows(lo, (hi - lo + 1).min(20_000), &mut span);
                        self.multi.clear();
                        self.multi.extend(span.iter().map(|r| r.seq));
                    } else {
                        self.multi.clear();
                        self.multi.insert(seq);
                        self.anchor_row = Some(row);
                    }
                    self.selected = Some(seq);
                    if resp.clicked() {
                        out.clicked = Some(seq);
                    }
                }
            }
            resp.context_menu(|ui| {
                if let Some(r) = &self.menu_row {
                    menu(ui, r, &self.menu_cell, &self.multi);
                }
            });
            let painter = ui.painter();
            let g = Geometry::new(
                rect.left() + theme::CELL_PAD,
                rect.right() - theme::CELL_PAD,
                cw,
                &layout,
            );
            // The icon says what the event does; hovering it says so in words.
            if let Some(pos) = resp.hover_pos() {
                let row = ((pos.y - rect.top()) / theme::ROW_HEIGHT).floor().max(0.0) as usize;
                if let Some(r) = row.checked_sub(first).and_then(|k| self.rows.get(k)) {
                    let in_what_col = pos.x >= g.x(C_GLYPH) - 4.0
                        && pos.x <= g.x(C_GLYPH) + if self.simple { 25.0 } else { 2.5 } * cw;
                    if in_what_col {
                        // Both names, always: the plain words and the raw operation.
                        let tip = if self.simple {
                            format!(
                                "{}\n{} ({})",
                                crate::plain::what(r.kind, r.op),
                                theme::icon_tooltip(r.kind, r.op),
                                r.op.as_str()
                            )
                        } else {
                            theme::icon_tooltip(r.kind, r.op).to_string()
                        };
                        resp.clone().on_hover_text(tip);
                    } else if self.simple && !r.result.is_empty() && pos.x >= g.x(C_RESULT) {
                        resp.clone().on_hover_text(format!(
                            "{}\n{}",
                            crate::plain::result(r.result.as_str()),
                            r.result.as_str()
                        ));
                    }
                }
            }
            for (k, r) in self.rows.iter().enumerate() {
                let y = rect.top() + (first + k) as f32 * theme::ROW_HEIGHT;
                let row_rect =
                    Rect::from_min_size(pos2(rect.left(), y), vec2(width, theme::ROW_HEIGHT));
                if r.highlight {
                    painter.rect_filled(row_rect, 0.0, P.highlight);
                }
                if bookmarks.contains(&r.seq) {
                    painter.circle_filled(
                        pos2(rect.left() + 6.0, y + theme::ROW_HEIGHT / 2.0),
                        3.0,
                        P.accent,
                    );
                }
                if self.multi.contains(&r.seq) || self.selected == Some(r.seq) {
                    painter.rect_filled(row_rect, 0.0, P.selected);
                    painter.rect_filled(
                        Rect::from_min_size(
                            row_rect.min,
                            vec2(theme::SELECTION_BAR_WIDTH, theme::ROW_HEIGHT),
                        ),
                        0.0,
                        P.accent,
                    );
                }
                // Over the selection bar (the fill still shows the selection), and never in the
                // accent colour, which is what a selection looks like.
                if let Some(&sev) = self.marks.get(&(r.ts, r.pid)) {
                    let color = if sev >= Severity::Medium {
                        theme::alarm()
                    } else {
                        theme::dim()
                    };
                    painter.rect_filled(
                        Rect::from_min_size(
                            row_rect.min,
                            vec2(theme::SELECTION_BAR_WIDTH, theme::ROW_HEIGHT),
                        ),
                        0.0,
                        color,
                    );
                }
                let (slot, fresh) = self.cache.lookup(r);
                let cells = self.cache.cells(slot);
                let mut name_x = g.x(C_NAME);
                for (c, cell) in cells.iter_mut().enumerate() {
                    if fresh && !cell.text.is_empty() {
                        // egui's own work, once per row (it takes the text by value).
                        cell.galley = Some(painter.layout_no_wrap(
                            cell.text.clone(),
                            if c == C_GLYPH {
                                self.icon_font.clone()
                            } else {
                                self.font.clone()
                            },
                            cell_color(c, r),
                        ));
                    }
                    let Some(gal) = &cell.galley else { continue };
                    let x = match c {
                        C_NAME => name_x,
                        C_DIR => {
                            name_x = g.x(C_DIR) + gal.size().x;
                            g.x(C_DIR)
                        }
                        _ => g.x(c),
                    };
                    painter.galley(
                        pos2(x, y + (theme::ROW_HEIGHT - gal.size().y) / 2.0),
                        Arc::clone(gal),
                        cell_color(c, r),
                    );
                }
            }
        });
        self.viewport_h = result.inner_rect.height();
        out.at_bottom = result.state.clamped_offset().y + result.inner_rect.height()
            >= result.content_size.y - theme::ROW_HEIGHT;
        out
    }
}

/// Left edges of the columns.
struct Geometry {
    xs: [f32; COLS],
}

impl Geometry {
    fn new(left: f32, right: f32, cw: f32, l: &Layout) -> Self {
        let step = |c: usize| {
            if l.chars[c] == 0 && (c == C_TIME || c == C_PID) {
                0.0
            } else {
                (f32::from(l.chars[c]) + 2.0) * cw
            }
        };
        let mut xs = [0.0; COLS];
        xs[C_TIME] = left;
        xs[C_PROC] = xs[C_TIME] + step(C_TIME);
        xs[C_PID] = xs[C_PROC] + step(C_PROC);
        xs[C_GLYPH] = if l.simple {
            xs[C_PROC] + step(C_PROC)
        } else {
            xs[C_PID] + step(C_PID)
        };
        xs[C_OP] = xs[C_GLYPH] + 3.0 * cw;
        xs[C_DIR] = xs[C_OP] + step(C_OP);
        xs[C_NAME] = xs[C_DIR];
        xs[C_RESULT] = right - f32::from(l.chars[C_RESULT]) * cw;
        Geometry { xs }
    }

    fn x(&self, col: usize) -> f32 {
        self.xs[col]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
    use std::cell::Cell as StdCell;
    use tracer_engine::model::{Event, Kind, Op};
    use tracer_view::{ViewConfig, ViewState};

    // Counts the allocations made by the CURRENT thread only, so parallel tests do not disturb it.
    struct Counting;
    thread_local! { static ALLOCS: StdCell<usize> = const { StdCell::new(0) }; }
    fn bump() {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
    }
    // SAFETY: forwards to the system allocator unchanged, only counting calls.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: AllocLayout) -> *mut u8 {
            bump();
            // SAFETY: same contract as the caller's.
            unsafe { System.alloc(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: AllocLayout) {
            // SAFETY: same contract as the caller's.
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: AllocLayout, n: usize) -> *mut u8 {
            bump();
            // SAFETY: same contract as the caller's.
            unsafe { System.realloc(p, l, n) }
        }
    }
    #[global_allocator]
    static A: Counting = Counting;

    fn count<R>(f: impl FnOnce() -> R) -> (R, usize) {
        let before = ALLOCS.with(StdCell::get);
        let r = f();
        (r, ALLOCS.with(StdCell::get) - before)
    }

    #[test]
    fn a_row_with_two_alerts_is_marked_with_the_worst_one() {
        let high = tracer_engine::alerts::AlertEngine::default().external_stop(7);
        let mut low = high.clone();
        low.severity = Severity::Low;
        let marks = alert_marks(&[high.clone(), low]);
        assert_eq!(marks.get(&(high.ts, high.pid)), Some(&Severity::High));
    }

    fn event(i: usize) -> Event {
        let mut detail = serde_json::Map::new();
        if i.is_multiple_of(7) {
            detail.insert("status".into(), "0xc0000034".into());
            detail.insert("status_name".into(), "OBJECT_NAME_NOT_FOUND".into());
        }
        Event {
            ts: 116_444_736_000_000_000 + i as i64 * 7_000,
            pid: 1000 + (i % 50) as u32,
            tid: 1,
            process: Some(format!("proc{}.exe", i % 9)),
            kind: if i.is_multiple_of(2) {
                Kind::File
            } else {
                Kind::Registry
            },
            op: if i.is_multiple_of(2) {
                Op::Read
            } else {
                Op::SetValue
            },
            path: Some(format!(
                "C:\\Users\\someone\\AppData\\Local\\Some Long Directory Name\\{}\\file_{i:06}.dat",
                i % 13
            )),
            detail,
            unresolved: false,
        }
    }

    fn state(n: usize) -> ViewState {
        let mut s = ViewState::new(ViewConfig {
            store_bytes: 256 << 20,
            ..ViewConfig::default()
        });
        for i in 0..n {
            s.push(event(i));
        }
        s
    }

    #[test]
    fn row_access_formatting_and_cache_hits_allocate_nothing_once_warm() {
        let view = state(5_000);
        let mut rows = Vec::new();
        view.fill_rows(0, 64, &mut rows); // warm the row buffer
        let mut cache: RowCache<()> = RowCache::new(128, Layout::for_width(160));
        for r in &rows {
            cache.lookup(r);
        }

        // Row access at other positions: shared strings and inline labels, no allocation.
        let (_, a) = count(|| {
            for first in [100, 2_000, 4_900, 0, 777] {
                view.fill_rows(first, 50, &mut rows);
            }
        });
        assert_eq!(a, 0, "fill_rows allocated {a} times");

        // Hits: the same rows again.
        view.fill_rows(0, 64, &mut rows);
        let (_, a) = count(|| {
            for r in &rows {
                assert!(!cache.lookup(r).1);
            }
        });
        assert_eq!(a, 0, "cache hits allocated {a} times");

        // Misses: rows never seen, formatted into the reserved buffers (time, name (pid), kind, op,
        // a long ellipsized path, the failure label).
        view.fill_rows(3_000, 64, &mut rows);
        let ((), a) = count(|| {
            for r in &rows {
                let (_, fresh) = cache.lookup(r);
                assert!(fresh);
            }
        });
        assert_eq!(a, 0, "formatting 64 new rows allocated {a} times");
    }

    #[test]
    fn a_relayout_reserves_the_new_buffers_once_and_formatting_stays_allocation_free() {
        let view = state(500);
        let mut rows = Vec::new();
        view.fill_rows(0, 64, &mut rows);
        let mut cache: RowCache<()> = RowCache::new(128, Layout::for_width(100));
        cache.set_layout(Layout::for_width(400)); // a wider window: bigger buffers, reserved here
        let ((), a) = count(|| {
            for r in &rows {
                cache.lookup(r);
            }
        });
        assert_eq!(a, 0, "{a}");
    }

    #[test]
    fn cells_hold_the_expected_text() {
        let view = state(10);
        let mut rows = Vec::new();
        view.fill_rows(0, 10, &mut rows);
        let mut cache: RowCache<()> = RowCache::new(16, Layout::for_width(200));
        let (i, fresh) = cache.lookup(&rows[7]);
        assert!(fresh);
        let c = cache.cells(i);
        assert_eq!(c[C_PROC].text, "proc7.exe");
        assert_eq!(c[C_PID].text, "1007");
        assert_eq!(
            c[C_GLYPH].text,
            theme::event_icon(Kind::Registry, Op::SetValue)
                .icon
                .glyph()
                .to_string()
        );
        assert_eq!(c[C_OP].text, "SetValue");
        assert_eq!(c[C_NAME].text, "file_000007.dat");
        assert!(c[C_DIR].text.starts_with("C:\\Users") && c[C_DIR].text.ends_with('\\'));
        assert_eq!(c[C_RESULT].text, "✕ OBJECT_NAME_NOT_FOUND");
        assert_eq!(c[C_TIME].text.len(), 12);
    }

    #[test]
    fn simple_mode_uses_plain_words_and_has_no_pid() {
        let view = state(10);
        let mut rows = Vec::new();
        view.fill_rows(0, 10, &mut rows);
        let mut cache: RowCache<()> = RowCache::new(16, Layout::for_mode(200, true));
        let (i, _) = cache.lookup(&rows[7]);
        let c = cache.cells(i);
        assert_eq!(c[C_OP].text, "Changed registry value");
        assert!(c[C_PID].text.is_empty());
        assert_eq!(c[C_RESULT].text, "✕ Not found");
    }

    #[test]
    fn a_dragged_width_takes_room_from_the_path_and_is_clamped() {
        let base = Layout::for_cols(200, false, false, false, &[0; COLS]);
        let mut ov = [0u16; COLS];
        ov[C_PROC] = 30;
        let wide = Layout::for_cols(200, false, false, false, &ov);
        assert_eq!(wide.chars[C_PROC], 30);
        assert_eq!(wide.path_chars() + 12, base.path_chars());
        ov[C_PROC] = 1;
        assert_eq!(
            Layout::for_cols(200, false, false, false, &ov).chars[C_PROC],
            min_chars(C_PROC, false)
        );
        ov[C_PROC] = 5000;
        assert_eq!(
            Layout::for_cols(200, false, false, false, &ov).chars[C_PROC],
            MAX_CHARS
        );
    }

    #[test]
    fn long_paths_keep_the_name_whole_and_ellipsize_the_directory() {
        let view = state(3);
        let mut rows = Vec::new();
        view.fill_rows(0, 3, &mut rows);
        let mut cache: RowCache<()> = RowCache::new(8, Layout::for_width(120));
        let (i, _) = cache.lookup(&rows[0]);
        let max = Layout::for_width(120).path_chars();
        let c = cache.cells(i);
        assert_eq!(c[C_NAME].text, "file_000000.dat", "the name is never cut");
        assert!(c[C_DIR].text.contains('…'));
        assert_eq!(
            c[C_DIR].text.chars().count() + c[C_NAME].text.chars().count(),
            max
        );
        cache.set_layout(Layout::for_width(400));
        let (i, fresh) = cache.lookup(&rows[0]);
        assert!(fresh, "a new layout formats again");
        assert!(!cache.cells(i)[C_DIR].text.contains('…'));
    }

    #[test]
    fn a_name_longer_than_the_column_is_ellipsized_and_unresolved_has_no_directory() {
        let mut cells: [Cell<()>; COLS] = std::array::from_fn(|_| Cell {
            text: String::new(),
            galley: None,
        });
        push_path(&mut cells, "C:\\d\\a_very_long_file_name_indeed.txt", 12);
        assert!(cells[C_DIR].text.is_empty());
        assert_eq!(cells[C_NAME].text.chars().count(), 12);
        assert!(cells[C_NAME].text.contains('…'));
        let view = state(1);
        let mut rows = Vec::new();
        view.fill_rows(0, 1, &mut rows);
        let mut r = rows[0].clone();
        r.path = None;
        let mut cache: RowCache<()> = RowCache::new(8, Layout::for_width(120));
        let (i, _) = cache.lookup(&r);
        assert_eq!(cache.cells(i)[C_NAME].text, "(unresolved)");
        assert!(cache.cells(i)[C_DIR].text.is_empty());
    }

    /// Information, not a gate: what egui itself allocates for one frame of the table, with the
    /// rows cached (frame 3) against a frame that must format new rows (frame 4, which scrolls).
    /// `cargo test -p tracer-gui egui_per_frame -- --nocapture`
    #[test]
    fn egui_per_frame_allocations_are_reported() {
        let ctx = egui::Context::default();
        let shared = tracer_view::shared(state(5_000));
        let mut table = Table::new();
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0))),
            ..Default::default()
        };
        let frame = |table: &mut Table| {
            count(|| {
                let mut out = ctx.run_ui(input(), |ui| {
                    table.show(ui, &shared, &BTreeSet::new(), &mut |_, _, _, _| {});
                });
                out.textures_delta.clear();
            })
            .1
        };
        let _warm1 = frame(&mut table);
        let _warm2 = frame(&mut table);
        let cached = frame(&mut table);
        let (h0, m0) = table.cache_stats();
        for i in 0..40 {
            tracer_view::lock(&shared).push(event(10_000 + i));
        }
        let scrolled = frame(&mut table);
        let (h1, m1) = table.cache_stats();
        eprintln!(
            "egui allocations per frame (not ours): {cached} with every visible row cached; {scrolled} when {} new rows had to be formatted and laid out (cache: {h0}/{m0} hits/misses before, {h1}/{m1} after)",
            m1 - m0
        );
        assert!(m1 > m0, "the new rows were formatted");
    }
}
