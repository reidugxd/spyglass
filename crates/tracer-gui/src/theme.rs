//! The look of the window, as data. Change a value here and no layout code needs to move.
//!
//! Direction: "a thermal camera for processes". Everything is quiet (cold-night surfaces, two text
//! tones, small muted kind glyphs) except the thermal strip, which alone uses the heat ramp. Regions
//! are separated by surface tone, never by borders, shadows, rounded corners or gradients. Colour
//! semantics are shared with the terminal UI through [`tracer_view::style::Tint`]: the kind of an
//! event selects a `Tint`, this module decides what that tint looks like here.

use crate::fonts;
use eframe::egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals, epaint::Shadow,
};
use tracer_engine::model::Kind;
use tracer_view::style::{Severity, Tint, kind_tint};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Every colour of the window.
pub struct Palette {
    /// The cold-night base: the table and the window.
    pub base: Color32,
    /// Raised surfaces: bars, the thermal strip's lanes, the drawer, buttons.
    pub raised: Color32,
    /// The selected row (kept dark enough for secondary text to stay at WCAG AA).
    pub selected: Color32,
    /// A button at rest, under the pointer and pressed.
    pub control: Color32,
    pub control_hover: Color32,
    pub control_active: Color32,
    pub text: Color32,
    pub secondary: Color32,
    /// Focus and selection marks.
    pub accent: Color32,
    /// Failures only (always with the cross).
    pub fail: Color32,
    /// Muted hues of the event kinds, chosen away from the heat ramp's hues.
    pub process: Color32,
    pub image: Color32,
    pub file: Color32,
    pub registry: Color32,
    pub network: Color32,
    /// The thermal ramp, coldest to hottest. Used ONLY by the thermal strip.
    pub ramp: [Color32; 6],
}

pub const P: Palette = Palette {
    base: rgb(0x120E24),
    raised: rgb(0x1E1838),
    selected: rgb(0x221B40),
    control: rgb(0x2A2350),
    control_hover: rgb(0x352D63),
    control_active: rgb(0x40377A),
    text: rgb(0xD9D4E8),
    secondary: rgb(0x8A84A3),
    accent: rgb(0x9CB4FF),
    fail: rgb(0xFF6B70),
    process: rgb(0x8FB4F0),
    image: rgb(0x5CC9BE),
    file: rgb(0x86C795),
    registry: rgb(0xA8CF8A),
    network: rgb(0x8BB8C2),
    ramp: [
        rgb(0x2B1B5E),
        rgb(0x7A1FA2),
        rgb(0xE0457B),
        rgb(0xFF8A3D),
        rgb(0xFFE08A),
        rgb(0xFFFFFF),
    ],
};

/// The thermal scale is logarithmic between these two rates: at or below the floor a cell is the
/// coldest colour, at or above the ceiling it is white. A floor keeps ordinary background activity
/// cold, so a burst stands out.
pub const HEAT_FLOOR_RATE: f32 = 30.0;
pub const HEAT_WHITE_RATE: f32 = 10_000.0;

pub const ROW_HEIGHT: f32 = 20.0;
pub const CELL_PAD: f32 = 12.0;
pub const BAR_PAD_X: i8 = 14;
pub const BAR_PAD_Y: i8 = 8;
pub const LANE_HEIGHT: f32 = 20.0;
pub const LANE_GAP: f32 = 2.0;
pub const LANE_LABEL_WIDTH: f32 = 168.0;
pub const SELECTION_BAR_WIDTH: f32 = 3.0;

/// What a [`Tint`] looks like in this window.
pub fn tint(t: Tint) -> Color32 {
    match t {
        Tint::Magenta => P.process,
        Tint::Blue => P.image,
        Tint::Green => P.file,
        Tint::Yellow => P.registry,
        Tint::Cyan => P.network,
        Tint::Red => P.fail,
        Tint::Gray => P.secondary,
    }
}

pub fn kind_color(k: Kind) -> Color32 {
    tint(kind_tint(k))
}

/// The small glyph that marks an event kind (the shape carries the kind as much as the hue).
pub fn kind_glyph(k: Kind) -> &'static str {
    match k {
        Kind::Process => "◆",
        Kind::Image => "▲",
        Kind::File => "■",
        Kind::Registry => "●",
        Kind::Network => "◇",
    }
}

/// Marks a failure next to its status text (colour is never the only cue).
pub const FAIL_MARK: &str = "✕";

/// Colour of the file or key name for a row.
pub fn name_color(s: Severity) -> Color32 {
    match s {
        Severity::Unresolved => P.secondary,
        _ => P.text,
    }
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Position on the ramp (0..=1) of an event rate, on a log scale between the floor and the ceiling.
pub fn heat_position(rate: f32) -> f32 {
    ((rate.max(HEAT_FLOOR_RATE) / HEAT_FLOOR_RATE).ln() / (HEAT_WHITE_RATE / HEAT_FLOOR_RATE).ln())
        .clamp(0.0, 1.0)
}

/// The thermal colour of `rate` events per second (`None` for no events at all).
pub fn heat_color(rate: f32) -> Option<Color32> {
    if rate <= 0.0 {
        return None;
    }
    let x = heat_position(rate) * (P.ramp.len() - 1) as f32;
    let i = (x.floor() as usize).min(P.ramp.len() - 2);
    Some(lerp(P.ramp[i], P.ramp[i + 1], x - i as f32))
}

pub fn ui_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, fonts::bold())
}

/// Paths, PIDs, times and numbers.
pub fn mono_font() -> FontId {
    FontId::monospace(13.0)
}

pub fn apply(ctx: &Context) {
    fonts::install(ctx);
    let mut v = Visuals::dark();
    v.override_text_color = Some(P.text);
    v.panel_fill = P.base;
    v.window_fill = P.raised;
    v.extreme_bg_color = P.base;
    v.text_edit_bg_color = Some(P.raised);
    v.faint_bg_color = P.raised;
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow::NONE;
    v.window_stroke = Stroke::NONE;
    v.selection.bg_fill = P.selected;
    v.selection.stroke = Stroke::new(1.0, P.accent);
    let w = &mut v.widgets;
    for s in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        s.corner_radius = CornerRadius::ZERO;
        s.bg_stroke = Stroke::NONE;
        s.expansion = 0.0;
        s.fg_stroke.color = P.text;
    }
    w.inactive.bg_fill = P.control;
    w.inactive.weak_bg_fill = P.control;
    w.hovered.bg_fill = P.control_hover;
    w.hovered.weak_bg_fill = P.control_hover;
    w.active.bg_fill = P.control_active;
    w.active.weak_bg_fill = P.control_active;
    w.open.bg_fill = P.control_hover;
    w.open.weak_bg_fill = P.control_hover;
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.animation_time = 0.0;
        s.text_styles.insert(TextStyle::Body, ui_font(14.0));
        s.text_styles.insert(TextStyle::Button, ui_font(14.0));
        s.text_styles.insert(TextStyle::Small, ui_font(12.0));
        s.text_styles.insert(TextStyle::Heading, bold_font(16.0));
        s.text_styles.insert(TextStyle::Monospace, mono_font());
        s.spacing.item_spacing = eframe::egui::vec2(8.0, 4.0);
        s.spacing.button_padding = eframe::egui::vec2(10.0, 3.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f64 {
        let f = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn hue(c: Color32) -> f64 {
        let (r, g, b) = (f64::from(c.r()), f64::from(c.g()), f64::from(c.b()));
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        let d = mx - mn;
        let h = if d == 0.0 {
            0.0
        } else if mx == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if mx == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h * 60.0
    }

    fn hue_gap(a: Color32, b: Color32) -> f64 {
        let d = (hue(a) - hue(b)).abs();
        d.min(360.0 - d)
    }

    #[test]
    fn the_spec_colours_are_what_was_asked_for() {
        assert_eq!(P.base, Color32::from_rgb(0x12, 0x0E, 0x24));
        assert_eq!(P.raised, Color32::from_rgb(0x1E, 0x18, 0x38));
        assert_eq!(P.text, Color32::from_rgb(0xD9, 0xD4, 0xE8));
        assert_eq!(P.secondary, Color32::from_rgb(0x8A, 0x84, 0xA3));
        let ramp = [0x2B1B5E, 0x7A1FA2, 0xE0457B, 0xFF8A3D, 0xFFE08A, 0xFFFFFF];
        for (c, h) in P.ramp.iter().zip(ramp) {
            assert_eq!(*c, rgb(h));
        }
    }

    #[test]
    fn all_text_meets_wcag_aa_on_every_surface_it_sits_on() {
        for (name, fg) in [
            ("text", P.text),
            ("secondary", P.secondary),
            ("accent", P.accent),
            ("fail", P.fail),
            ("process", P.process),
            ("image", P.image),
            ("file", P.file),
            ("registry", P.registry),
            ("network", P.network),
        ] {
            for (bn, bg) in [
                ("base", P.base),
                ("raised", P.raised),
                ("selected", P.selected),
            ] {
                let c = contrast(fg, bg);
                assert!(c >= 4.5, "{name} on {bn}: {c:.2}:1");
            }
        }
        // Button text on every state of a button.
        for bg in [P.control, P.control_hover, P.control_active] {
            assert!(contrast(P.text, bg) >= 4.5, "{bg:?}");
        }
    }

    #[test]
    fn kind_hues_are_distinct_from_each_other_and_from_the_heat_ramp() {
        let kinds = [P.process, P.image, P.file, P.registry];
        for (i, a) in kinds.iter().enumerate() {
            for b in &kinds[i + 1..] {
                assert!(hue_gap(*a, *b) >= 30.0, "{a:?} vs {b:?}");
            }
            for r in &P.ramp[..5] {
                assert!(
                    hue_gap(*a, *r) >= 30.0,
                    "{a:?} vs ramp {r:?}: {:.0} deg",
                    hue_gap(*a, *r)
                );
            }
        }
        assert_eq!(
            [Kind::Process, Kind::Image, Kind::File, Kind::Registry].map(kind_glyph),
            ["◆", "▲", "■", "●"]
        );
    }

    #[test]
    fn the_ramp_gets_brighter_and_the_scale_is_logarithmic() {
        for w in P.ramp.windows(2) {
            assert!(luminance(w[0]) < luminance(w[1]));
        }
        assert_eq!(heat_color(0.0), None);
        assert_eq!(heat_color(HEAT_WHITE_RATE), Some(P.ramp[5]));
        assert_eq!(heat_color(1e9), Some(P.ramp[5]), "clamped");
        // One decade of rate moves the position by the same amount anywhere above the floor.
        let step = |a: f32| heat_position(a * 10.0) - heat_position(a);
        assert!(
            (step(100.0) - step(300.0)).abs() < 0.02,
            "{} {}",
            step(100.0),
            step(300.0)
        );
        // Background activity is cold, a burst is hot, and anything at all is still visible.
        assert_eq!(heat_color(4.0), Some(P.ramp[0]));
        assert!(heat_position(150.0) < 0.35, "{}", heat_position(150.0));
        assert!(heat_position(7_000.0) > 0.9, "{}", heat_position(7_000.0));
        assert!(luminance(heat_color(4.0).unwrap()) < luminance(heat_color(400.0).unwrap()));
    }

    #[test]
    fn failures_are_the_only_red() {
        assert_eq!(tint(Tint::Red), P.fail);
        for k in [Kind::Process, Kind::Image, Kind::File, Kind::Registry] {
            assert_ne!(kind_color(k), P.fail);
        }
    }
}
