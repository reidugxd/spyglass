//! Glass at run time (M8 step 3.5): applies the system backdrop once the window exists, and paints
//! the deterministic test wallpapers used for screenshots (`--faux-bg`), so the look can be judged
//! over a dark, a bright and a busy background without touching the desktop or any other window.

use super::App;
use crate::{backdrop, theme};
use eframe::egui::{self, Color32, Pos2, Rect, Shape, pos2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wallpaper {
    Dark,
    Bright,
    Busy,
}

impl Wallpaper {
    pub fn parse(s: &str) -> Option<Wallpaper> {
        match s.to_ascii_lowercase().as_str() {
            "dark" => Some(Wallpaper::Dark),
            "bright" => Some(Wallpaper::Bright),
            "busy" => Some(Wallpaper::Busy),
            _ => None,
        }
    }
}

/// A small deterministic generator (no dependency): the same wallpaper every run.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32) / 16_777_216.0
    }
}

fn gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

pub fn paint_wallpaper(painter: &egui::Painter, rect: Rect, w: Wallpaper) {
    match w {
        Wallpaper::Dark => {
            gradient(
                painter,
                rect,
                Color32::from_rgb(8, 10, 22),
                Color32::from_rgb(2, 2, 6),
            );
            painter.circle_filled(
                pos2(rect.width() * 0.8, rect.height() * 0.3),
                220.0,
                Color32::from_rgb(20, 18, 48),
            );
        }
        Wallpaper::Bright => {
            gradient(
                painter,
                rect,
                Color32::from_rgb(255, 255, 255),
                Color32::from_rgb(236, 244, 255),
            );
            painter.circle_filled(
                pos2(rect.width() * 0.3, rect.height() * 0.6),
                260.0,
                Color32::from_rgb(255, 250, 220),
            );
        }
        Wallpaper::Busy => {
            gradient(
                painter,
                rect,
                Color32::from_rgb(30, 120, 200),
                Color32::from_rgb(240, 120, 40),
            );
            let mut g = Lcg(7);
            for _ in 0..260 {
                let c = Pos2::new(g.next() * rect.width(), g.next() * rect.height());
                let col = Color32::from_rgb(
                    (g.next() * 255.0) as u8,
                    (g.next() * 255.0) as u8,
                    (g.next() * 255.0) as u8,
                );
                if g.next() < 0.5 {
                    painter.circle_filled(c, 6.0 + g.next() * 38.0, col);
                } else {
                    let d = pos2(
                        c.x + (g.next() - 0.5) * 140.0,
                        c.y + (g.next() - 0.5) * 140.0,
                    );
                    painter.line_segment([c, d], egui::Stroke::new(1.0 + g.next() * 5.0, col));
                }
            }
        }
    }
}

impl App {
    /// Decided in `main`: which system backdrop to try, and an optional test wallpaper.
    pub fn set_glass_plan(&mut self, kind: backdrop::Kind, faux: Option<&str>) {
        self.glass_kind = kind;
        self.faux = faux.and_then(Wallpaper::parse);
        self.glass_done = kind == backdrop::Kind::None;
    }

    /// Once per frame, before anything is painted.
    pub(super) fn glass_tick(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        if self.glass_tries == 0 {
            theme::set_motion(ctx, backdrop::animations_enabled());
        }
        if let Some(w) = self.faux {
            if !theme::glass() {
                theme::set_glass(true);
                theme::apply_visuals(ctx);
            }
            paint_wallpaper(ui.painter(), ctx.content_rect(), w);
        } else if !self.glass_done {
            // The window exists after the first frame; its handle is found by title.
            match backdrop::apply("Spyglass", self.glass_kind) {
                Ok(()) => {
                    if let Some(b) = &self.engine.bench {
                        b.milestone(
                            "backdrop_applied",
                            &format!("\"kind\":\"{:?}\"", self.glass_kind),
                        );
                    }
                    theme::set_glass(true);
                    theme::apply_visuals(ctx);
                    self.glass_done = true;
                }
                Err(e)
                    if self.glass_kind == backdrop::Kind::Strong
                        && e != backdrop::WINDOW_NOT_FOUND =>
                {
                    // The undocumented API is gone or refused: the documented Acrylic instead.
                    eprintln!("spyglass-gui: Strong frost unavailable ({e}); using Acrylic");
                    self.glass_kind = backdrop::Kind::Acrylic;
                    ctx.request_repaint();
                }
                Err(e) if self.glass_tries > 60 => {
                    eprintln!("spyglass-gui: no system backdrop ({e}); using the solid theme");
                    self.glass_done = true;
                }
                Err(_) => ctx.request_repaint(),
            }
        }
        self.glass_tries += 1;
    }

    /// Applies a new Frosted glass choice while running: the window's transparency and its
    /// backdrop change at once (back to the solid theme for Off, or when Windows says no).
    pub fn set_frost(&mut self, ctx: &egui::Context, f: crate::settings::Frost) {
        self.frost = f;
        let kind = backdrop::decide(
            f,
            backdrop::transparency_enabled(),
            backdrop::battery_saver(),
        );
        self.frost_blocked = f != crate::settings::Frost::Off && kind == backdrop::Kind::None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(
            kind != backdrop::Kind::None,
        ));
        if kind == backdrop::Kind::None {
            let _ = backdrop::apply("Spyglass", backdrop::Kind::None);
            theme::set_glass(false);
            theme::apply_visuals(ctx);
            self.glass_done = true;
        } else {
            self.glass_done = false;
            self.glass_tries = 1;
        }
        self.glass_kind = kind;
        ctx.request_repaint();
    }
}
