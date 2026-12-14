//! Every visual default in one place. Change a constant here and nothing else needs to move.
//! Colours are the 16 ANSI colours, so they follow the terminal's own palette.

use ratatui::style::{Color, Modifier, Style};
use tracer_view::style::{Severity, Tint};

/// Frames per second the screen is redrawn at (never once per event).
pub const FPS: u64 = 30;
/// Width of the side panel in columns.
pub const SIDE_WIDTH: u16 = 40;
/// The side panel is hidden when the terminal is narrower than this (Tab still toggles it).
pub const SIDE_MIN_TERMINAL_WIDTH: u16 = 110;
/// Rows scrolled by the arrow keys / the mouse-free equivalents.
pub const SCROLL_STEP: usize = 1;
/// Rows of the sparkline panel (including its border).
pub const SPARK_HEIGHT: u16 = 6;
/// Table columns.
pub const COL_TIME: usize = 12;
pub const COL_PROC: usize = 20;
pub const COL_KIND: usize = 5;
pub const COL_OP: usize = 11;

pub fn tint(t: Tint) -> Color {
    match t {
        Tint::Magenta => Color::Magenta,
        Tint::Blue => Color::Blue,
        Tint::Green => Color::Green,
        Tint::Yellow => Color::Yellow,
        Tint::Cyan => Color::Cyan,
        Tint::Red => Color::Red,
        Tint::Gray => Color::DarkGray,
    }
}

pub fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub fn failure() -> Style {
    Style::new().fg(Color::Red)
}

pub fn failure_label() -> Style {
    Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
}

/// Style of the path text for a row (failures red, unresolved dimmed).
pub fn path_style(s: Severity) -> Style {
    match s {
        Severity::Normal => Style::new(),
        Severity::Failure => failure(),
        Severity::Unresolved => dim().add_modifier(Modifier::ITALIC),
    }
}

pub fn live() -> Style {
    Style::new()
        .fg(Color::Black)
        .bg(Color::Green)
        .add_modifier(Modifier::BOLD)
}

pub fn paused() -> Style {
    Style::new()
        .fg(Color::Black)
        .bg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

pub fn accent() -> Style {
    Style::new().fg(Color::Cyan)
}

pub fn border() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub fn warn() -> Style {
    Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
}
