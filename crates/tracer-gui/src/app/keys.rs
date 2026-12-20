//! Keyboard shortcuts (M7.1 step 4). Every shortcut except Ctrl+F is ignored while a text box has
//! the keyboard, so typing "e" or a space in the search box never pauses the capture. The same
//! table feeds the tooltips and menus (`SHORTCUTS`), so what is shown is what works.

use super::{App, Phase};
use eframe::egui::{self, Key, Modifiers};
use tracer_view::lock;

/// (keys, what it does): shown in the Help menu and used in tooltips.
pub const SHORTCUTS: [(&str, &str); 14] = [
    ("Ctrl+E", "Start or stop the capture"),
    ("Space", "Pause or resume"),
    ("Ctrl+F", "Search"),
    ("Ctrl+L", "Show the active filters"),
    ("Ctrl+Z", "Undo the last filter change"),
    ("Ctrl+B", "Add or remove a bookmark"),
    ("F3", "Next bookmark"),
    ("Shift+F3", "Previous bookmark"),
    ("Ctrl+C", "Copy the selected rows"),
    ("End", "Jump to the newest event"),
    ("Enter", "Show details of the selected event"),
    ("Esc", "Clear the search, close the details or a window"),
    ("Ctrl+X", "Clear the display"),
    ("Right-click", "Filter, find the file, copy, check online"),
];

impl App {
    /// Starts or stops the capture (the Start/Stop button's logic).
    pub(super) fn toggle_capture(&mut self) {
        let phase = self.engine.phase();
        if matches!(
            phase,
            Phase::Starting | Phase::Running | Phase::WaitingForUac
        ) {
            self.engine.stop_capture(false);
        } else if !matches!(phase, Phase::Synthetic(_) | Phase::Preloading { .. }) {
            if self.engine.elevated {
                self.engine.start_capture();
            } else {
                self.engine.relaunch_elevated();
            }
        }
    }

    /// Pause only means something while events arrive (a capture, or the demo/synthetic feed); a
    /// view that is already paused can always be resumed.
    pub(super) fn pause_allowed(&self) -> bool {
        self.snap.capturing || self.snap.synthetic || lock(&self.engine.shared).is_paused()
    }

    pub(super) fn toggle_pause(&self) {
        if !self.pause_allowed() {
            return;
        }
        let mut g = lock(&self.engine.shared);
        g.toggle_pause();
        self.engine.repaint.set_paused(g.is_paused());
    }

    pub(super) fn clear_display(&mut self) {
        lock(&self.engine.shared).clear();
        self.table.clear_selection();
        self.bookmarks.clear();
        self.strip.marker = None;
    }

    /// Selects `seq` and scrolls to it when the filter shows it.
    fn go_to(&mut self, seq: u64) -> bool {
        let Some(rank) = lock(&self.engine.shared).rank_for_seq(seq) else {
            return false;
        };
        self.table.scroll_to_row(rank);
        self.table.selected = Some(seq);
        self.table.multi.clear();
        self.table.multi.insert(seq);
        true
    }

    /// The next (or previous) bookmark that the current filter shows, wrapping around.
    pub(super) fn step_bookmark(&mut self, forward: bool) {
        let from = self.table.selected;
        let order: Vec<u64> = if forward {
            let after = from.map_or(0, |s| s + 1);
            self.bookmarks
                .range(after..)
                .chain(self.bookmarks.range(..after))
                .copied()
                .collect()
        } else {
            let before = from.unwrap_or(u64::MAX);
            self.bookmarks
                .range(..before)
                .rev()
                .chain(self.bookmarks.range(before..).rev())
                .copied()
                .collect()
        };
        for seq in order {
            if self.go_to(seq) {
                return;
            }
        }
    }

    fn selected_rows_text(&self) -> String {
        let seqs: Vec<u64> = if self.table.multi.is_empty() {
            self.table.selected.into_iter().collect()
        } else {
            self.table.multi.iter().copied().collect()
        };
        seqs.iter()
            .filter_map(|s| self.tsv(*s))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        // Ctrl+F works everywhere: it is how you get INTO the search box.
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.focus_search = true;
        }
        if typing {
            return;
        }
        let (ctrl_e, space, ctrl_l, ctrl_z, ctrl_b, f3, shift_f3, end, enter, esc, copy, cut) = ctx
            .input_mut(|i| {
                (
                    i.consume_key(Modifiers::COMMAND, Key::E),
                    i.consume_key(Modifiers::NONE, Key::Space),
                    i.consume_key(Modifiers::COMMAND, Key::L),
                    i.consume_key(Modifiers::COMMAND, Key::Z),
                    i.consume_key(Modifiers::COMMAND, Key::B),
                    i.consume_key(Modifiers::NONE, Key::F3),
                    i.consume_key(Modifiers::SHIFT, Key::F3),
                    i.consume_key(Modifiers::NONE, Key::End),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.consume_key(Modifiers::NONE, Key::Escape),
                    i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                    i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
                )
            });
        if ctrl_e {
            self.toggle_capture();
        }
        if space {
            self.toggle_pause();
        }
        if ctrl_l {
            self.filters_open = !self.filters_open;
        }
        if ctrl_z {
            self.undo_rules();
        }
        if ctrl_b {
            let seqs: Vec<u64> = if self.table.multi.is_empty() {
                self.table.selected.into_iter().collect()
            } else {
                self.table.multi.iter().copied().collect()
            };
            for s in seqs {
                if !self.bookmarks.remove(&s) {
                    self.bookmarks.insert(s);
                }
            }
        }
        if f3 {
            self.step_bookmark(true);
        }
        if shift_f3 {
            self.step_bookmark(false);
        }
        if end {
            self.table.scroll_to_end();
            self.strip.marker = None;
        }
        if enter && self.table.selected.is_some() {
            self.details_open = true;
        }
        if esc {
            // One level at a time: a window, then the details drawer, then the search text.
            if !self.dialogs.is_empty() {
                self.dialogs.pop();
            } else if self.filters_open {
                self.filters_open = false;
            } else if self.details_open {
                self.details_open = false;
            } else if !self.query_text.is_empty() {
                self.query_text.clear();
                self.engine.set_query("");
            }
        }
        if copy {
            let text = self.selected_rows_text();
            if !text.is_empty() {
                ctx.copy_text(text);
            }
        }
        if cut {
            self.clear_display();
        }
    }

    /// Ctrl+L: every active filter in one small window (the same chips as under the toolbar).
    pub(super) fn filters_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        egui::Window::new("Filters")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_max_width(520.0);
                if self.snap.rules.is_empty() {
                    ui.label("No filters yet. Right-click a row to add one.");
                } else {
                    self.chips_bar(ui);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.rules_undo.is_empty(), egui::Button::new("Undo"))
                        .on_hover_text("Ctrl+Z")
                        .clicked()
                    {
                        self.undo_rules();
                    }
                });
            });
        if !open {
            self.filters_open = false;
        }
    }
}
