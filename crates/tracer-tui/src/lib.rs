//! The terminal front end: a thin ratatui renderer over `tracer-view`. It redraws at a fixed rate
//! from snapshots and never once per event; the decode thread only fills the shared state.
#![forbid(unsafe_code)]

pub mod input;
pub mod theme;
pub mod ui;

use ratatui::crossterm::event::{self, Event};
use std::io;
use std::time::{Duration, Instant};
use tracer_view::{Shared, Status, lock};

/// Puts the terminal back (raw mode, alternate screen) when dropped, also on early return.
struct RestoreGuard;

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

/// Runs the UI until the user quits or `keep_going` returns `false` (checked every frame).
/// `status` is called once a second to refresh the header.
pub fn run(
    shared: &Shared,
    mut status: impl FnMut() -> Status,
    mut keep_going: impl FnMut() -> bool,
) -> io::Result<()> {
    let mut terminal = ratatui::init();
    let _guard = RestoreGuard;
    let mut ui = input::Ui::new(true);
    let frame = Duration::from_millis(1000 / theme::FPS);
    let mut next_frame = Instant::now();
    let mut next_second = Instant::now() + Duration::from_secs(1);
    let mut current = status();

    while !ui.quit && keep_going() {
        // Input: wait for a key until the next frame is due, then drain what is pending.
        let wait = next_frame.saturating_duration_since(Instant::now());
        if event::poll(wait)? {
            loop {
                if let Event::Key(key) = event::read()? {
                    let mut view = lock(shared);
                    input::handle_key(&mut ui, &mut view, key);
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        if Instant::now() < next_frame {
            continue;
        }
        next_frame = Instant::now() + frame;

        let area = terminal.size()?;
        let rows = ui::table_rows(
            ratatui::layout::Rect::new(0, 0, area.width, area.height),
            ui.side_panel,
        );
        ui.page = rows.saturating_sub(1).max(1);
        let snap = {
            let mut view = lock(shared);
            if Instant::now() >= next_second {
                view.tick();
                next_second += Duration::from_secs(1);
                // Do not fall behind after a long stall.
                if next_second < Instant::now() {
                    next_second = Instant::now() + Duration::from_secs(1);
                }
                current = status();
            }
            view.snapshot(rows)
        };
        terminal.draw(|f| ui::draw(f, &snap, &current, &ui))?;
    }
    Ok(())
}
