//! Keyboard handling, independent of the terminal so it can be tested.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tracer_engine::model::Kind;
use tracer_view::ViewState;

use crate::theme::SCROLL_STEP;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    /// Typing in the filter box.
    Filter,
}

#[derive(Debug)]
pub struct Ui {
    pub mode: Mode,
    /// Text of the filter box while it is being edited.
    pub input: String,
    /// The query to go back to on Esc.
    saved: String,
    pub side_panel: bool,
    pub help: bool,
    pub quit: bool,
    /// Rows of the table at the last frame (PageUp/PageDown step).
    pub page: usize,
}

impl Ui {
    pub fn new(side_panel: bool) -> Self {
        Ui {
            mode: Mode::Normal,
            input: String::new(),
            saved: String::new(),
            side_panel,
            help: false,
            quit: false,
            page: 20,
        }
    }
}

pub fn handle_key(ui: &mut Ui, view: &mut ViewState, key: KeyEvent) {
    if key.kind == KeyEventKind::Release {
        return;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && key.code == KeyCode::Char('c') {
        ui.quit = true;
        return;
    }
    match ui.mode {
        Mode::Filter => filter_key(ui, view, key),
        Mode::Normal => normal_key(ui, view, key),
    }
}

fn filter_key(ui: &mut Ui, view: &mut ViewState, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            let saved = ui.saved.clone();
            view.edit_filter(|f| f.set_query(&saved));
            ui.input = saved;
            ui.mode = Mode::Normal;
        }
        KeyCode::Enter => ui.mode = Mode::Normal,
        KeyCode::Backspace => {
            ui.input.pop();
            apply(ui, view);
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            ui.input.push(c);
            apply(ui, view);
        }
        _ => {}
    }
}

/// Filters live while typing.
fn apply(ui: &Ui, view: &mut ViewState) {
    let q = ui.input.clone();
    view.edit_filter(|f| f.set_query(&q));
}

fn normal_key(ui: &mut Ui, view: &mut ViewState, key: KeyEvent) {
    if ui.help {
        // Any key closes the help screen.
        ui.help = false;
        return;
    }
    match key.code {
        KeyCode::Char('q') => ui.quit = true,
        KeyCode::Esc => {
            if view.filter().text.is_empty() {
                ui.quit = false;
            } else {
                ui.input.clear();
                view.edit_filter(|f| f.set_query(""));
            }
        }
        KeyCode::Char(' ') | KeyCode::Char('p') => view.toggle_pause(),
        KeyCode::Char('c') => view.clear(),
        KeyCode::Char('/') => {
            ui.saved = view.filter().text.clone();
            ui.input = ui.saved.clone();
            ui.mode = Mode::Filter;
        }
        KeyCode::Char('f') => view.edit_filter(|f| f.failures_only = !f.failures_only),
        KeyCode::Char('o') => view.edit_filter(|f| f.show_ok_open_key = !f.show_ok_open_key),
        KeyCode::Char('1') => view.edit_filter(|f| f.kinds.toggle(Kind::Process)),
        KeyCode::Char('2') => view.edit_filter(|f| f.kinds.toggle(Kind::Image)),
        KeyCode::Char('3') => view.edit_filter(|f| f.kinds.toggle(Kind::File)),
        KeyCode::Char('4') => view.edit_filter(|f| f.kinds.toggle(Kind::Registry)),
        KeyCode::Up | KeyCode::Char('k') => view.scroll_up(SCROLL_STEP),
        KeyCode::Down | KeyCode::Char('j') => view.scroll_down(SCROLL_STEP),
        KeyCode::PageUp => view.scroll_up(ui.page.max(1)),
        KeyCode::PageDown => view.scroll_down(ui.page.max(1)),
        KeyCode::Home | KeyCode::Char('g') => view.scroll_to_start(),
        KeyCode::End | KeyCode::Char('G') => view.follow(),
        KeyCode::Tab => ui.side_panel = !ui.side_panel,
        KeyCode::Char('?') | KeyCode::F(1) => ui.help = true,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyEventState;
    use tracer_view::ViewConfig;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn setup() -> (Ui, ViewState) {
        (Ui::new(true), ViewState::new(ViewConfig::default()))
    }

    #[test]
    fn space_toggles_pause_and_q_quits() {
        let (mut ui, mut v) = setup();
        handle_key(&mut ui, &mut v, key(KeyCode::Char(' ')));
        assert!(v.is_paused());
        handle_key(&mut ui, &mut v, key(KeyCode::Char(' ')));
        assert!(!v.is_paused());
        handle_key(&mut ui, &mut v, key(KeyCode::Char('q')));
        assert!(ui.quit);
    }

    #[test]
    fn ctrl_c_quits_even_while_typing() {
        let (mut ui, mut v) = setup();
        handle_key(&mut ui, &mut v, key(KeyCode::Char('/')));
        let mut k = key(KeyCode::Char('c'));
        k.modifiers = KeyModifiers::CONTROL;
        handle_key(&mut ui, &mut v, k);
        assert!(ui.quit);
    }

    #[test]
    fn the_filter_box_applies_live_and_esc_restores() {
        let (mut ui, mut v) = setup();
        handle_key(&mut ui, &mut v, key(KeyCode::Char('/')));
        assert_eq!(ui.mode, Mode::Filter);
        for c in "k:reg".chars() {
            handle_key(&mut ui, &mut v, key(KeyCode::Char(c)));
        }
        assert_eq!(v.filter().text, "k:reg");
        handle_key(&mut ui, &mut v, key(KeyCode::Esc));
        assert_eq!(ui.mode, Mode::Normal);
        assert_eq!(v.filter().text, "");
    }

    #[test]
    fn enter_keeps_the_query_and_esc_in_normal_mode_clears_it() {
        let (mut ui, mut v) = setup();
        handle_key(&mut ui, &mut v, key(KeyCode::Char('/')));
        handle_key(&mut ui, &mut v, key(KeyCode::Char('x')));
        handle_key(&mut ui, &mut v, key(KeyCode::Enter));
        assert_eq!(v.filter().text, "x");
        handle_key(&mut ui, &mut v, key(KeyCode::Esc));
        assert_eq!(v.filter().text, "");
        assert!(!ui.quit);
    }

    #[test]
    fn toggles_change_the_filter() {
        let (mut ui, mut v) = setup();
        handle_key(&mut ui, &mut v, key(KeyCode::Char('f')));
        assert!(v.filter().failures_only);
        handle_key(&mut ui, &mut v, key(KeyCode::Char('3')));
        assert!(!v.filter().kinds.contains(Kind::File));
        handle_key(&mut ui, &mut v, key(KeyCode::Char('o')));
        assert!(v.filter().show_ok_open_key);
    }

    #[test]
    fn release_events_are_ignored_and_help_closes_on_any_key() {
        let (mut ui, mut v) = setup();
        let mut k = key(KeyCode::Char('q'));
        k.kind = KeyEventKind::Release;
        handle_key(&mut ui, &mut v, k);
        assert!(!ui.quit);
        handle_key(&mut ui, &mut v, key(KeyCode::Char('?')));
        assert!(ui.help);
        handle_key(&mut ui, &mut v, key(KeyCode::Char('q')));
        assert!(!ui.help && !ui.quit);
    }
}
