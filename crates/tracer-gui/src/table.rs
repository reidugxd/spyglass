//! The event table (M7 S4): custom-painted, virtualized, with a cache of formatted cells.
//!
//! Hot path per frame: `ViewState::fill_rows` (shared strings, no allocation) -> [`RowCache::lookup`]
//! for each VISIBLE row -> paint the cached cells. A row is formatted only the first time it becomes
//! visible; formatting writes into per-cell `String` buffers whose capacity is reserved once per
//! layout, so it never allocates either. The text layout (egui's `Galley`) of a cell is created
//! when the row is formatted and reused by every later frame. What egui itself allocates per
//! frame (shape lists, the layout of new rows) is egui's and is reported separately by a test.

use crate::theme;
use eframe::egui::{self, Color32, FontId, Rect, Sense, pos2, vec2};
use std::fmt::Write as _;
use std::sync::Arc;
use tracer_view::style::{ellipsize_middle_into, kind_label, kind_tint, time_of_day_into};
use tracer_view::{RowData, Shared, lock};

pub const COLS: usize = 6;
pub const C_TIME: usize = 0;
pub const C_PROC: usize = 1;
pub const C_KIND: usize = 2;
pub const C_OP: usize = 3;
pub const C_PATH: usize = 4;
pub const C_RESULT: usize = 5;
const HEADERS: [&str; COLS] = ["time", "process", "kind", "operation", "path", "result"];

/// Maximum characters of each column (the path column takes what the window leaves).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub chars: [u16; COLS],
}

const FIXED_CHARS: [u16; COLS] = [12, 26, 5, 11, 0, 24];

impl Layout {
    pub fn for_width(width_chars: usize) -> Self {
        let mut chars = FIXED_CHARS;
        let fixed: usize = chars.iter().map(|c| usize::from(*c) + 1).sum();
        chars[C_PATH] = width_chars.saturating_sub(fixed).clamp(10, 1000) as u16;
        Layout { chars }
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

/// Writes the six cells of `r` into their (cleared) buffers.
fn format_row<G>(cells: &mut [Cell<G>; COLS], r: &RowData, l: &Layout) {
    for c in cells.iter_mut() {
        c.text.clear();
        c.galley = None;
    }
    time_of_day_into(&mut cells[C_TIME].text, r.ts);
    {
        // "name (pid)": the name gives way, the pid stays.
        let pid_len = digits(r.pid) + 3;
        let name_max = usize::from(l.chars[C_PROC]).saturating_sub(pid_len).max(1);
        let t = &mut cells[C_PROC].text;
        ellipsize_middle_into(t, r.process.as_deref().unwrap_or("?"), name_max);
        let _ = write!(t, " ({})", r.pid);
    }
    cells[C_KIND].text.push_str(kind_label(r.kind));
    cells[C_OP].text.push_str(r.op.as_str());
    match r.path.as_deref() {
        Some(p) => ellipsize_middle_into(&mut cells[C_PATH].text, p, usize::from(l.chars[C_PATH])),
        None => cells[C_PATH].text.push_str("(unresolved)"),
    }
    ellipsize_middle_into(
        &mut cells[C_RESULT].text,
        r.result.as_str(),
        usize::from(l.chars[C_RESULT]),
    );
}

fn digits(mut n: u32) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

fn cell_color(col: usize, r: &RowData) -> Color32 {
    match col {
        C_TIME => theme::DIM,
        C_KIND => theme::tint(kind_tint(r.kind)),
        C_PATH => theme::path_color(r.severity),
        C_RESULT => theme::FAIL,
        _ => theme::TEXT,
    }
}

/// The table widget's state: the cache and the reused row buffer.
pub struct Table {
    cache: RowCache<Arc<egui::Galley>>,
    rows: Vec<RowData>,
    ppp: f32,
    font: FontId,
}

impl Table {
    pub fn new() -> Self {
        Table {
            cache: RowCache::new(256, Layout::for_width(120)),
            rows: Vec::with_capacity(256),
            ppp: 0.0,
            font: theme::mono_font(),
        }
    }

    #[cfg(test)]
    pub fn cache_stats(&self) -> (u64, u64) {
        (self.cache.hits, self.cache.misses)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, view: &Shared) {
        let ppp = ui.ctx().pixels_per_point();
        if (ppp - self.ppp).abs() > f32::EPSILON {
            self.ppp = ppp;
            self.cache.invalidate_layouts();
        }
        let char_w = ui.fonts_mut(|f| f.glyph_width(&self.font, 'M'));
        let width = ui.available_width();
        let layout = Layout::for_width(((width - 2.0 * theme::CELL_PAD) / char_w) as usize);
        self.cache.set_layout(layout);
        let header_painter = ui.painter().clone();
        let (hrect, _) =
            ui.allocate_exact_size(vec2(width, theme::ROW_HEIGHT + 4.0), Sense::hover());
        header_painter.rect_filled(hrect, 0.0, theme::PANEL);
        let xs = column_xs(hrect.left() + theme::CELL_PAD, char_w, &layout);
        for (c, h) in HEADERS.iter().enumerate() {
            let x = if c == C_RESULT {
                hrect.right() - theme::CELL_PAD - f32::from(layout.chars[C_RESULT]) * char_w
            } else {
                xs[c]
            };
            header_painter.text(
                pos2(x, hrect.center().y),
                egui::Align2::LEFT_CENTER,
                h,
                self.font.clone(),
                theme::DIM,
            );
        }

        let total = lock(view).visible_len();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show_viewport(ui, |ui, viewport| {
                let (rect, _) = ui.allocate_exact_size(
                    vec2(width, total as f32 * theme::ROW_HEIGHT),
                    Sense::hover(),
                );
                let first = (viewport.min.y / theme::ROW_HEIGHT).floor().max(0.0) as usize;
                let last = ((viewport.max.y / theme::ROW_HEIGHT).ceil() as usize + 1).min(total);
                let n = last.saturating_sub(first);
                self.cache.ensure_slots(n * 2);
                lock(view).fill_rows(first, n, &mut self.rows);
                let painter = ui.painter();
                let xs = column_xs(rect.left() + theme::CELL_PAD, char_w, &layout);
                for (k, r) in self.rows.iter().enumerate() {
                    let y = rect.top() + (first + k) as f32 * theme::ROW_HEIGHT;
                    if (first + k) % 2 == 1 {
                        painter.rect_filled(
                            Rect::from_min_size(
                                pos2(rect.left(), y),
                                vec2(width, theme::ROW_HEIGHT),
                            ),
                            0.0,
                            theme::STRIPE,
                        );
                    }
                    let (slot, fresh) = self.cache.lookup(r);
                    let cells = self.cache.cells(slot);
                    for (c, cell) in cells.iter_mut().enumerate() {
                        if fresh && !cell.text.is_empty() {
                            // egui's own work, once per row (it takes the text by value).
                            cell.galley = Some(painter.layout_no_wrap(
                                cell.text.clone(),
                                self.font.clone(),
                                cell_color(c, r),
                            ));
                        }
                        if let Some(g) = &cell.galley {
                            let x = if c == C_RESULT {
                                rect.right()
                                    - theme::CELL_PAD
                                    - f32::from(layout.chars[C_RESULT]) * char_w
                            } else {
                                xs[c]
                            };
                            painter.galley(
                                pos2(x, y + (theme::ROW_HEIGHT - g.size().y) / 2.0),
                                Arc::clone(g),
                                cell_color(c, r),
                            );
                        }
                    }
                }
            });
    }
}

/// Left edge of each column (the result column is right-aligned by the caller).
fn column_xs(left: f32, char_w: f32, l: &Layout) -> [f32; COLS] {
    let mut xs = [0.0; COLS];
    let mut x = left;
    for (c, slot) in xs.iter_mut().enumerate() {
        *slot = x;
        x += (f32::from(l.chars[c]) + 1.0) * char_w;
    }
    xs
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
        assert_eq!(c[C_PROC].text, "proc7.exe (1007)");
        assert_eq!(c[C_KIND].text, "reg");
        assert_eq!(c[C_OP].text, "SetValue");
        assert!(c[C_PATH].text.ends_with("file_000007.dat"));
        assert_eq!(c[C_RESULT].text, "OBJECT_NAME_NOT_FOUND");
        assert_eq!(c[C_TIME].text.len(), 12);
    }

    #[test]
    fn long_paths_are_ellipsized_to_the_column_and_a_layout_change_reformats() {
        let view = state(3);
        let mut rows = Vec::new();
        view.fill_rows(0, 3, &mut rows);
        let mut cache: RowCache<()> = RowCache::new(8, Layout::for_width(80));
        let (i, _) = cache.lookup(&rows[0]);
        let max = usize::from(Layout::for_width(80).chars[C_PATH]);
        assert!(cache.cells(i)[C_PATH].text.contains('…'));
        assert_eq!(cache.cells(i)[C_PATH].text.chars().count(), max);
        cache.set_layout(Layout::for_width(300));
        let (i, fresh) = cache.lookup(&rows[0]);
        assert!(fresh, "a new layout formats again");
        assert!(!cache.cells(i)[C_PATH].text.contains('…'));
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
                let mut out = ctx.run_ui(input(), |ui| table.show(ui, &shared));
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
