//! Every visual constant of the window in one place. The hues are the TUI's (magenta process,
//! blue image, green file, yellow registry, red failures), tuned for a dark background.

use eframe::egui::{Color32, Context, FontId, TextStyle, Visuals};
use tracer_view::style::{Severity, Tint};

pub const BG: Color32 = Color32::from_rgb(14, 16, 20);
pub const PANEL: Color32 = Color32::from_rgb(20, 23, 29);
pub const STRIPE: Color32 = Color32::from_rgb(24, 27, 34);
pub const TEXT: Color32 = Color32::from_rgb(205, 210, 220);
pub const DIM: Color32 = Color32::from_rgb(104, 110, 122);
pub const ACCENT: Color32 = Color32::from_rgb(86, 182, 194);
pub const FAIL: Color32 = Color32::from_rgb(224, 108, 117);
pub const WARN: Color32 = Color32::from_rgb(229, 192, 123);
pub const OK: Color32 = Color32::from_rgb(152, 195, 121);
pub const ROW_HEIGHT: f32 = 18.0;
/// Space left of the first column and right of the last.
pub const CELL_PAD: f32 = 8.0;

pub fn mono_font() -> FontId {
    FontId::monospace(12.5)
}

pub fn tint(t: Tint) -> Color32 {
    match t {
        Tint::Magenta => Color32::from_rgb(198, 120, 221),
        Tint::Blue => Color32::from_rgb(97, 175, 239),
        Tint::Green => OK,
        Tint::Yellow => WARN,
        Tint::Cyan => ACCENT,
        Tint::Red => FAIL,
        Tint::Gray => DIM,
    }
}

/// Colour of a row's path text: failures red, unresolved dimmed (as in the terminal views).
pub fn path_color(s: Severity) -> Color32 {
    match s {
        Severity::Normal => TEXT,
        Severity::Failure => FAIL,
        Severity::Unresolved => DIM,
    }
}

pub fn apply(ctx: &Context) {
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = STRIPE;
    v.override_text_color = Some(TEXT);
    v.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(38, 42, 52);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Monospace, mono_font());
        s.spacing.item_spacing.y = 2.0;
    });
}
