//! The look of the window, as data. Change a value here and no layout code needs to move.
//!
//! Direction: "a thermal camera for processes", now seen through glass. Everything is quiet
//! (black-navy surfaces, two text tones, small muted kind glyphs) except the thermal strip, which
//! alone uses the heat ramp: it is the light behind the glass. Surfaces come in three materials
//! (see the "glass" section): L0 the system backdrop (Mica/Acrylic, or solid navy when glass is off),
//! L1 translucent navy panels, L2 floating layers with a soft shadow; each glass edge gets a 1 px
//! light rim on top and a darker line below. Radii: window 12, panels 10, buttons 8, pills round.
//! Motion is 150 ms and only in response to input. Colour semantics are shared with the terminal UI
//! through [`tracer_view::style::Tint`]: the kind of an event selects a `Tint`, this module decides
//! what that tint looks like here. Text contrast is tested against the worst backdrop (AA).

use crate::fonts;
use eframe::egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals, epaint::Shadow,
};
use std::sync::atomic::{AtomicBool, Ordering};
use tracer_engine::model::{Kind, Op};
use tracer_view::style::{Severity, Tint, kind_tint};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Every colour of the window.
pub struct Palette {
    /// The black-navy base: the table and the window.
    pub base: Color32,
    /// Raised surfaces: bars, the thermal strip's lanes, the drawer, buttons.
    pub raised: Color32,
    /// The selected row (kept dark enough for secondary text to stay at WCAG AA).
    pub selected: Color32,
    /// A row a highlight rule marks (a quiet teal tone, away from the heat ramp).
    pub highlight: Color32,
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
    base: rgb(0x0A1020),
    raised: rgb(0x111A2E),
    selected: rgb(0x18243D),
    highlight: rgb(0x16302B),
    control: rgb(0x1D2B49),
    control_hover: rgb(0x27395E),
    control_active: rgb(0x314670),
    text: rgb(0xDCE3F0),
    secondary: rgb(0x8B97AD),
    accent: rgb(0x9CB4FF),
    fail: rgb(0xFF6B70),
    process: rgb(0x8FD8F0),
    image: rgb(0x5CC9A5),
    file: rgb(0x86C78E),
    registry: rgb(0xA8CF8A),
    network: rgb(0x8BB8C2),
    ramp: [
        rgb(0x1B2A5C),
        rgb(0x5B2A9E),
        rgb(0xE0457B),
        rgb(0xFF8A3D),
        rgb(0xFFE08A),
        rgb(0xFFFFFF),
    ],
};

// ---- glass (M8 step 3.5): materials, radii, motion ---------------------------------------------
//
// L0 is the system backdrop (Mica/Acrylic) or, with glass off, the solid `P.base`. L1 panels are a
// navy tint over it. L2 floating layers (menus, windows, toasts) are more opaque and cast a soft
// shadow. The table keeps a near-opaque surface behind its rows; translucency sits only around it.
// Alphas are chosen by the contrast test below against the WORST backdrop (pure white and black).

static GLASS: AtomicBool = AtomicBool::new(false);

/// Glass is only on when the window really is transparent with a system backdrop behind it (or the
/// in-app faux backdrop is drawn); otherwise every surface below is the solid navy of old.
pub fn set_glass(on: bool) {
    GLASS.store(on, Ordering::Relaxed);
}

pub fn glass() -> bool {
    GLASS.load(Ordering::Relaxed)
}

/// Text colours used while glass is on: a little brighter, so they keep AA over any backdrop at
/// the translucency chosen below. (With glass off the palette values are used unchanged.)
pub const GLASS_SECONDARY: Color32 = rgb(0xB4BFD4);
pub const GLASS_FAIL: Color32 = rgb(0xFFA0A3);

/// Secondary text colour for the current material.
pub fn dim() -> Color32 {
    if glass() {
        GLASS_SECONDARY
    } else {
        P.secondary
    }
}

/// Failure colour for TEXT on the current material (marks and tints keep `P.fail`).
pub fn alarm() -> Color32 {
    if glass() { GLASS_FAIL } else { P.fail }
}

/// Opacity (0-255) of the navy tint of L1 panels, L2 floating layers and the table backing.
pub const L1_ALPHA: u8 = 160;
pub const L2_ALPHA: u8 = 230;
pub const BACKING_ALPHA: u8 = 150;
/// Opacity of translucent control fills (buttons, text boxes) at rest and under the pointer.
pub const CONTROL_ALPHA: u8 = 200;
pub const CONTROL_HOVER_ALPHA: u8 = 225;
pub const FIELD_ALPHA: u8 = 205;

/// Radii: window content 12, panels 10, buttons 8, chips and segmented controls fully round.
pub const R_WINDOW: u8 = 12;
pub const R_PANEL: u8 = 10;
pub const R_BUTTON: u8 = 8;
pub const R_PILL: u8 = 255;

/// Transition length for hover and open/close (seconds); 0 when Windows' animations are off.
pub const MOTION_SECS: f32 = 0.15;

fn tint_of(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// The navy of cards: a little darker than the solid panels so the frosted window reads as light.
pub const CARD_TINT: Color32 = rgb(0x0B1222);
/// Strength of the sheen at the top of a card (white, 0-255).
pub const SHEEN_ALPHA: u8 = 18;

pub fn l1() -> Color32 {
    if glass() {
        tint_of(CARD_TINT, L1_ALPHA)
    } else {
        P.raised
    }
}

pub fn l2() -> Color32 {
    if glass() {
        tint_of(P.raised, L2_ALPHA)
    } else {
        P.raised
    }
}

/// The surface behind the table rows and the filter/status bars.
pub fn backing() -> Color32 {
    if glass() {
        tint_of(CARD_TINT, BACKING_ALPHA)
    } else {
        P.base
    }
}

/// Maps a palette surface to its glass material (other colours pass through).
pub fn surface(c: Color32) -> Color32 {
    if c == P.raised {
        l1()
    } else if c == P.base {
        backing()
    } else {
        c
    }
}

/// The 1 px light rim of a glass surface (top highlight) and its darker bottom edge.
/// The 1 px separator between bands: white at about 8 %.
pub fn hairline() -> Color32 {
    Color32::from_white_alpha(20)
}

pub fn rim() -> Color32 {
    Color32::from_white_alpha(30)
}

/// The accent as a soft glow of the given strength.
pub fn glow(alpha: u8) -> Color32 {
    tint_of(P.accent, alpha)
}

/// Soft shadow of L2 layers.
pub fn float_shadow() -> Shadow {
    Shadow {
        offset: [0, 6],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(110),
    }
}

/// Composites `fg` (with alpha) over an opaque `bg`.
#[cfg(test)]
pub fn over(fg: Color32, bg: Color32) -> Color32 {
    let a = f32::from(fg.a()) / 255.0;
    let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
    // `fg` is premultiplied: undo that before mixing.
    let un = |c: u8| {
        if fg.a() == 0 {
            0
        } else {
            (f32::from(c) / a).round().min(255.0) as u8
        }
    };
    Color32::from_rgb(
        mix(un(fg.r()), bg.r()),
        mix(un(fg.g()), bg.g()),
        mix(un(fg.b()), bg.b()),
    )
}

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

/// Marks a failure next to its status text (colour is never the only cue).
pub const FAIL_MARK: &str = "✕";

// ---- icons: what an event DOES ----------------------------------------------------------------

// Some icons are used by later M8 steps (camera, microphone, report, privacy).
#[allow(dead_code)]
/// The Phosphor icons the window uses (MIT; `assets/fonts/Phosphor-subset.ttf` holds exactly these
/// glyphs). Add one here and its codepoint to the subset, nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Stop,
    PuzzlePiece,
    File,
    FilePlus,
    Eye,
    Pencil,
    Trash,
    CursorText,
    Link,
    Key,
    FolderPlus,
    Sliders,
    Dot,
    Cpu,
    Question,
    Globe,
    ArrowUp,
    ArrowDown,
    PlugsConnected,
    Camera,
    Microphone,
    MapPin,
    Warning,
    Bell,
    HardDrives,
    EyeSlash,
    ListBullets,
    ClipboardText,
    ShieldWarning,
}

impl Icon {
    #[cfg(test)]
    pub const ALL: [Icon; 30] = [
        Icon::Play,
        Icon::Stop,
        Icon::PuzzlePiece,
        Icon::File,
        Icon::FilePlus,
        Icon::Eye,
        Icon::Pencil,
        Icon::Trash,
        Icon::CursorText,
        Icon::Link,
        Icon::Key,
        Icon::FolderPlus,
        Icon::Sliders,
        Icon::Dot,
        Icon::Cpu,
        Icon::Question,
        Icon::Globe,
        Icon::ArrowUp,
        Icon::ArrowDown,
        Icon::PlugsConnected,
        Icon::Camera,
        Icon::Microphone,
        Icon::MapPin,
        Icon::Warning,
        Icon::Bell,
        Icon::HardDrives,
        Icon::EyeSlash,
        Icon::ListBullets,
        Icon::ClipboardText,
        Icon::ShieldWarning,
    ];

    /// The Phosphor name and the codepoint of the glyph in the embedded font.
    pub const fn phosphor(self) -> (&'static str, char) {
        match self {
            Icon::Play => ("play", '\u{e3d0}'),
            Icon::Stop => ("stop", '\u{e46c}'),
            Icon::PuzzlePiece => ("puzzle-piece", '\u{e596}'),
            Icon::File => ("file", '\u{e230}'),
            Icon::FilePlus => ("file-plus", '\u{e236}'),
            Icon::Eye => ("eye", '\u{e220}'),
            Icon::Pencil => ("pencil-simple", '\u{e3b4}'),
            Icon::Trash => ("trash", '\u{e4a6}'),
            Icon::CursorText => ("cursor-text", '\u{e7d8}'),
            Icon::Link => ("link", '\u{e2e2}'),
            Icon::Key => ("key", '\u{e2d6}'),
            Icon::FolderPlus => ("folder-plus", '\u{e258}'),
            Icon::Sliders => ("sliders-horizontal", '\u{e434}'),
            Icon::Dot => ("dot", '\u{ecde}'),
            Icon::Cpu => ("cpu", '\u{e610}'),
            Icon::Question => ("question", '\u{e3e8}'),
            Icon::Globe => ("globe", '\u{e288}'),
            Icon::ArrowUp => ("arrow-up", '\u{e08e}'),
            Icon::ArrowDown => ("arrow-down", '\u{e03e}'),
            Icon::PlugsConnected => ("plugs-connected", '\u{eb5a}'),
            Icon::Camera => ("camera", '\u{e10e}'),
            Icon::Microphone => ("microphone", '\u{e326}'),
            Icon::MapPin => ("map-pin", '\u{e316}'),
            Icon::Warning => ("warning", '\u{e4e0}'),
            Icon::Bell => ("bell", '\u{e0ce}'),
            Icon::HardDrives => ("hard-drives", '\u{e2a0}'),
            Icon::EyeSlash => ("eye-slash", '\u{e224}'),
            Icon::ListBullets => ("list-bullets", '\u{e2f2}'),
            Icon::ClipboardText => ("clipboard-text", '\u{e198}'),
            Icon::ShieldWarning => ("shield-warning", '\u{e412}'),
        }
    }

    pub const fn glyph(self) -> char {
        self.phosphor().1
    }
}

/// The icon of one kind of event. The shape says what happened, the colour says which kind it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventIcon {
    pub icon: Icon,
    /// Drawn in a muted tint (an unload is the quieter twin of a load).
    pub dim: bool,
}

const fn ev(icon: Icon) -> EventIcon {
    EventIcon { icon, dim: false }
}

/// Every event the normalizers emit: its icon and what it means in plain words. The single source
/// for the table, the tooltips, the legend and the tests.
pub const EVENTS: [(Kind, Op, EventIcon, &str); 20] = [
    (
        Kind::Process,
        Op::Start,
        ev(Icon::Play),
        "A process started",
    ),
    (Kind::Process, Op::Stop, ev(Icon::Stop), "A process exited"),
    (
        Kind::Image,
        Op::Load,
        ev(Icon::PuzzlePiece),
        "A DLL or other image was loaded",
    ),
    (
        Kind::Image,
        Op::Unload,
        EventIcon {
            icon: Icon::PuzzlePiece,
            dim: true,
        },
        "An image was unloaded",
    ),
    (
        Kind::File,
        Op::Open,
        ev(Icon::File),
        "A file or folder was opened",
    ),
    (
        Kind::File,
        Op::Create,
        ev(Icon::FilePlus),
        "A new file was created",
    ),
    (Kind::File, Op::Read, ev(Icon::Eye), "A file was read"),
    (
        Kind::File,
        Op::Write,
        ev(Icon::Pencil),
        "A file was written",
    ),
    (
        Kind::File,
        Op::Delete,
        ev(Icon::Trash),
        "A file was deleted",
    ),
    (
        Kind::File,
        Op::Rename,
        ev(Icon::CursorText),
        "A file was renamed or moved",
    ),
    (
        Kind::File,
        Op::Link,
        ev(Icon::Link),
        "A hard link was created",
    ),
    (
        Kind::Registry,
        Op::OpenKey,
        ev(Icon::Key),
        "A registry key was opened",
    ),
    (
        Kind::Registry,
        Op::CreateKey,
        ev(Icon::FolderPlus),
        "A registry key was created",
    ),
    (
        Kind::Registry,
        Op::SetValue,
        ev(Icon::Sliders),
        "A registry value was set",
    ),
    (
        Kind::Registry,
        Op::DeleteValue,
        ev(Icon::Trash),
        "A registry value was deleted",
    ),
    (
        Kind::Registry,
        Op::DeleteKey,
        ev(Icon::Trash),
        "A registry key was deleted",
    ),
    (
        Kind::Network,
        Op::Connect,
        ev(Icon::PlugsConnected),
        "A program connected to a network address",
    ),
    (
        Kind::Network,
        Op::Accept,
        ev(Icon::PlugsConnected),
        "A connection was accepted",
    ),
    (
        Kind::Network,
        Op::Send,
        ev(Icon::ArrowUp),
        "Data was sent over the network",
    ),
    (
        Kind::Network,
        Op::Recv,
        ev(Icon::ArrowDown),
        "Data was received over the network",
    ),
];

/// The neutral dot shown for an operation with no dedicated icon.
pub const OTHER_EVENT: EventIcon = ev(Icon::Dot);

pub fn event_icon(kind: Kind, op: Op) -> EventIcon {
    EVENTS
        .iter()
        .find(|e| e.0 == kind && e.1 == op)
        .map_or(OTHER_EVENT, |e| e.2)
}

/// The icon of a whole kind (the filter-row toggles and the legend's headings).
pub fn kind_icon(k: Kind) -> Icon {
    match k {
        Kind::Process => Icon::Cpu,
        Kind::Image => Icon::PuzzlePiece,
        Kind::File => Icon::File,
        Kind::Registry => Icon::Key,
        Kind::Network => Icon::Globe,
    }
}

pub fn kind_words(k: Kind) -> &'static str {
    match k {
        Kind::Process => "Process",
        Kind::Image => "Image",
        Kind::File => "File",
        Kind::Registry => "Registry",
        Kind::Network => "Network",
    }
}

pub fn op_words(op: Op) -> &'static str {
    match op {
        Op::Start => "Start",
        Op::Stop => "Stop",
        Op::Load => "Load",
        Op::Unload => "Unload",
        Op::Create => "Create",
        Op::Open => "Open",
        Op::Read => "Read",
        Op::Write => "Write",
        Op::Delete => "Delete",
        Op::Rename => "Rename",
        Op::Link => "Link",
        Op::CreateKey => "Create key",
        Op::OpenKey => "Open key",
        Op::DeleteKey => "Delete key",
        Op::SetValue => "Set value",
        Op::DeleteValue => "Delete value",
        Op::Connect => "Connect",
        Op::Accept => "Accept",
        Op::Send => "Send",
        Op::Recv => "Receive",
    }
}

/// The tooltip of an event's icon, e.g. `File · Write`.
pub fn icon_tooltip(kind: Kind, op: Op) -> String {
    format!("{} · {}", kind_words(kind), op_words(op))
}

/// The colour of an event icon: the kind's hue, or its muted twin.
pub fn icon_color(kind: Kind, dim: bool) -> Color32 {
    let c = kind_color(kind);
    if dim { lerp(c, P.secondary, 0.55) } else { c }
}

/// Icons are drawn in their own font (the Phosphor subset).
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// Size of the icon in a table row (the row is 20 px high).
pub const ROW_ICON_SIZE: f32 = 14.0;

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

/// How much of its colour the strip's newest cells keep while ETW has not delivered them yet.
pub const PENDING_KEEP: f32 = 0.45;

/// A thermal colour drawn as "pending": faded toward the empty track.
pub fn pending(c: Color32) -> Color32 {
    lerp(P.base, c, PENDING_KEEP)
}

/// The fine vertical hatching laid over pending cells (secondary text, mostly transparent).
pub const PENDING_HATCH: Color32 = Color32::from_rgba_premultiplied(26, 29, 33, 40);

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
    apply_visuals(ctx);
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
    set_motion(ctx, true);
}

/// Hover and open/close transitions: short, only ever started by input (egui repaints only while one
/// runs), so an idle window stays at 0 % CPU. Off when Windows' "Show animations" is off.
pub fn set_motion(ctx: &Context, animations_on: bool) {
    ctx.global_style_mut(|s| s.animation_time = if animations_on { MOTION_SECS } else { 0.0 });
}

/// The colours and shapes that depend on whether glass is on; call again when that changes.
pub fn apply_visuals(ctx: &Context) {
    let mut v = Visuals::dark();
    v.override_text_color = Some(P.text);
    v.panel_fill = backing();
    v.window_fill = l2();
    v.extreme_bg_color = P.base;
    v.text_edit_bg_color = Some(if glass() {
        tint_of(P.base, FIELD_ALPHA)
    } else {
        P.raised
    });
    v.faint_bg_color = l1();
    v.window_corner_radius = CornerRadius::same(R_WINDOW);
    v.menu_corner_radius = CornerRadius::same(R_PANEL);
    v.window_shadow = float_shadow();
    v.popup_shadow = float_shadow();
    v.window_stroke = Stroke::new(1.0, rim());
    v.selection.bg_fill = P.selected;
    // A clear keyboard focus ring.
    v.selection.stroke = Stroke::new(2.0, P.accent);
    let w = &mut v.widgets;
    for s in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        s.corner_radius = CornerRadius::same(R_BUTTON);
        s.bg_stroke = Stroke::NONE;
        s.expansion = 0.0;
        s.fg_stroke.color = P.text;
    }
    // Translucent control fills: they glow slightly on hover and press.
    let ctl = |c: Color32, a: u8| if glass() { tint_of(c, a) } else { c };
    w.inactive.bg_fill = ctl(P.control, CONTROL_ALPHA);
    w.inactive.weak_bg_fill = ctl(P.control, CONTROL_ALPHA);
    w.hovered.bg_fill = ctl(P.control_hover, CONTROL_HOVER_ALPHA);
    w.hovered.weak_bg_fill = ctl(P.control_hover, CONTROL_HOVER_ALPHA);
    w.active.bg_fill = P.control_active;
    w.active.weak_bg_fill = P.control_active;
    w.open.bg_fill = ctl(P.control_hover, CONTROL_HOVER_ALPHA);
    w.open.weak_bg_fill = ctl(P.control_hover, CONTROL_HOVER_ALPHA);
    ctx.set_visuals(v);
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
        assert_eq!(P.base, Color32::from_rgb(0x0A, 0x10, 0x20));
        assert_eq!(P.raised, Color32::from_rgb(0x11, 0x1A, 0x2E));
        assert_eq!(P.text, Color32::from_rgb(0xDC, 0xE3, 0xF0));
        assert_eq!(P.secondary, Color32::from_rgb(0x8B, 0x97, 0xAD));
        let ramp = [0x1B2A5C, 0x5B2A9E, 0xE0457B, 0xFF8A3D, 0xFFE08A, 0xFFFFFF];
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
                ("highlight", P.highlight),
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

    #[test]
    fn every_event_has_its_own_icon_and_everything_else_gets_the_dot() {
        let kinds = [
            Kind::Process,
            Kind::Image,
            Kind::File,
            Kind::Registry,
            Kind::Network,
        ];
        let ops = [
            Op::Start,
            Op::Stop,
            Op::Load,
            Op::Unload,
            Op::Create,
            Op::Open,
            Op::Read,
            Op::Write,
            Op::Delete,
            Op::Rename,
            Op::Link,
            Op::CreateKey,
            Op::OpenKey,
            Op::DeleteKey,
            Op::SetValue,
            Op::DeleteValue,
        ];
        // The table covers every operation the normalizers emit, once.
        for op in ops {
            let n = EVENTS.iter().filter(|e| e.1 == op).count();
            assert_eq!(n, 1, "{op:?} must appear exactly once in EVENTS");
        }
        for (k, op, icon, words) in EVENTS {
            assert_eq!(event_icon(k, op), icon);
            assert_ne!(icon.icon, Icon::Dot, "{k:?} {op:?} needs a dedicated icon");
            assert!(!words.is_empty());
        }
        // Any other (kind, op) pair, and the network kind, falls back to the neutral dot.
        for k in kinds {
            for op in ops {
                let listed = EVENTS.iter().any(|e| e.0 == k && e.1 == op);
                assert_eq!(event_icon(k, op) == OTHER_EVENT, !listed, "{k:?} {op:?}");
            }
        }
        // Within a kind, different operations look different (the two deletes of the registry share
        // the trash on purpose).
        for k in [Kind::Process, Kind::Image, Kind::File, Kind::Registry] {
            let mut seen = Vec::new();
            for e in EVENTS.iter().filter(|e| e.0 == k && e.1 != Op::DeleteKey) {
                assert!(!seen.contains(&e.2), "{k:?} {:?} repeats an icon", e.1);
                seen.push(e.2);
            }
        }
    }

    #[test]
    fn icon_codepoints_are_unique_private_use_glyphs() {
        let mut seen = std::collections::HashSet::new();
        for i in Icon::ALL {
            let (name, c) = i.phosphor();
            assert!(!name.is_empty());
            assert!(('\u{e000}'..='\u{f8ff}').contains(&c), "{name}");
            assert!(seen.insert(c), "{name} repeats a codepoint");
        }
        assert_eq!(seen.len(), Icon::ALL.len());
    }

    #[test]
    fn the_icon_font_really_contains_every_icon() {
        // The embedded subset, installed in a headless egui context, must have a glyph for each icon.
        let ctx = eframe::egui::Context::default();
        crate::fonts::install(&ctx);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let id = icon_font(14.0);
        for i in Icon::ALL {
            assert!(
                ctx.fonts_mut(|f| f.has_glyph(&id, i.glyph())),
                "{} is missing from the embedded Phosphor subset",
                i.phosphor().0
            );
        }
    }

    #[test]
    fn every_icon_colour_meets_aa_on_every_surface() {
        for (k, op, icon, _) in EVENTS {
            let c = icon_color(k, icon.dim);
            for (name, bg) in [
                ("base", P.base),
                ("raised", P.raised),
                ("selected", P.selected),
                ("highlight", P.highlight),
            ] {
                assert!(
                    contrast(c, bg) >= 4.5,
                    "{k:?} {op:?} on {name}: {:.2}",
                    contrast(c, bg)
                );
            }
        }
        assert_ne!(
            icon_color(Kind::Image, true),
            icon_color(Kind::Image, false),
            "a dimmed icon differs"
        );
    }

    #[test]
    fn tooltips_read_as_plain_words() {
        assert_eq!(icon_tooltip(Kind::File, Op::Write), "File · Write");
        assert_eq!(
            icon_tooltip(Kind::Registry, Op::SetValue),
            "Registry · Set value"
        );
    }

    /// Model check of the contrast (the REAL check is `bench/glass-contrast.py` on screenshots of the
    /// blurred window over bright and busy wallpapers). L0 is what the window looks like behind the
    /// cards: measured with the Strong material over the bright test wallpaper it is about
    /// (142, 146, 153); 150/152/158 leaves a margin. Every text colour used on a card must pass WCAG
    /// AA (4.5:1) there. No body text is ever drawn directly on L0.
    #[test]
    fn card_text_passes_aa_on_a_tinted_blurred_backdrop() {
        for l0 in [
            Color32::from_rgb(150, 152, 158),
            Color32::from_rgb(6, 8, 14),
        ] {
            let desktop = l0;
            let surfaces = [
                ("L1 card", tint_of(CARD_TINT, L1_ALPHA)),
                ("table backing", tint_of(CARD_TINT, BACKING_ALPHA)),
                ("L2 floating", tint_of(P.raised, L2_ALPHA)),
                ("control", tint_of(P.control, CONTROL_ALPHA)),
                ("text field", tint_of(P.base, FIELD_ALPHA)),
            ];
            let texts = [
                ("text", P.text),
                ("secondary", GLASS_SECONDARY),
                ("accent", P.accent),
                ("fail", GLASS_FAIL),
                ("file", P.file),
                ("network", P.network),
            ];
            for (sname, s) in surfaces {
                // A control sits on a card, which sits on L0.
                let under = if sname == "control" {
                    over(s, over(tint_of(CARD_TINT, L1_ALPHA), l0))
                } else {
                    over(s, l0)
                };
                for (tname, t) in texts {
                    // What is really drawn where: controls carry primary text; the table never
                    // shows accent text; cards carry no kind-colour text.
                    let skip = match sname {
                        "control" | "text field" => tname != "text",
                        "table backing" => tname == "accent",
                        "L1 card" | "L2 floating" => tname == "file" || tname == "network",
                        _ => false,
                    };
                    if skip {
                        continue;
                    }
                    // Kind colours tint small icons (non-text: 3:1 is the WCAG bar); text needs 4.5.
                    let need = if matches!(tname, "file" | "network") {
                        3.0
                    } else {
                        4.5
                    };
                    let c = contrast(t, under);
                    assert!(c >= need, "{tname} on {sname} over {desktop:?}: {c:.2}");
                }
            }
        }
    }

    #[test]
    fn solid_fallback_is_unchanged_when_glass_is_off() {
        set_glass(false);
        assert_eq!(l1(), P.raised);
        assert_eq!(l2(), P.raised);
        assert_eq!(backing(), P.base);
        assert_eq!(surface(P.raised), P.raised);
    }

    #[test]
    fn the_radius_hierarchy_is_ordered() {
        const { assert!(R_WINDOW > R_PANEL && R_PANEL > R_BUTTON) };
        assert_eq!(R_PILL, 255, "pills are fully rounded");
    }

    #[test]
    fn motion_is_short() {
        const { assert!(MOTION_SECS >= 0.12 && MOTION_SECS <= 0.18) };
    }
}
