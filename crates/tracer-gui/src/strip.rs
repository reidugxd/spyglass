//! The thermal strip: the window's one bold element. One lane per monitored target, the last 60
//! seconds from left to right in 250 ms cells, coloured by events per second on the thermal ramp
//! (logarithmic). Hovering reads a cell out; clicking jumps the table to that moment. It is the
//! only thing in the window that moves: it advances one cell every 250 ms, never between cells.

use crate::theme::{self, P};
use eframe::egui::{self, Align2, Rect, Sense, Stroke, pos2, vec2};
use std::time::Duration;
use tracer_view::heat::{BUCKET_MS, BUCKETS, bucket_start, rate};
use tracer_view::{Shared, lock};

const TICKS_PER_BUCKET: i64 = BUCKET_MS * 10_000;
const AXIS_HEIGHT: f32 = 18.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct StripOut {
    /// The FILETIME of the clicked cell (its middle).
    pub clicked: Option<i64>,
    /// Any lane has activity in the window (the strip has something to scroll).
    pub active: bool,
}

pub struct Strip {
    counts: Vec<u32>,
    labels: Vec<String>,
    /// The moment the table was last jumped to, marked on the strip while it is in view.
    pub marker: Option<i64>,
}

impl Strip {
    pub fn new() -> Self {
        Strip {
            counts: Vec::new(),
            labels: Vec::new(),
            marker: None,
        }
    }

    /// Time until the strip's next cell begins (when it must be drawn again).
    pub fn next_step(now_filetime: i64) -> Duration {
        let ticks = TICKS_PER_BUCKET - now_filetime.rem_euclid(TICKS_PER_BUCKET);
        Duration::from_micros(ticks as u64 / 10)
    }

    pub fn height(lanes: usize) -> f32 {
        let l = lanes.max(1) as f32;
        l * theme::LANE_HEIGHT
            + (l - 1.0) * theme::LANE_GAP
            + AXIS_HEIGHT
            + 2.0 * f32::from(theme::BAR_PAD_Y)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, view: &Shared, now_filetime: i64) -> StripOut {
        let lanes = {
            let g = lock(view);
            let n = g.heat_fill(now_filetime, &mut self.counts);
            if self.labels.len() != n
                || g.lanes()
                    .iter()
                    .zip(&self.labels)
                    .any(|(l, s)| l.label != *s)
            {
                self.labels = g.lanes().iter().map(|l| l.label.clone()).collect();
            }
            n
        };
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, Self::height(lanes)), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, P.raised);

        let pad_y = f32::from(theme::BAR_PAD_Y);
        let x0 = rect.left() + theme::CELL_PAD + theme::LANE_LABEL_WIDTH;
        let x1 = rect.right() - theme::CELL_PAD;
        let cw = ((x1 - x0) / BUCKETS as f32).max(0.5);
        let top = rect.top() + pad_y;
        let lane_y = |i: usize| top + i as f32 * (theme::LANE_HEIGHT + theme::LANE_GAP);
        let mono = theme::mono_font();
        let mut active = false;

        for i in 0..lanes {
            let y = lane_y(i);
            let track =
                Rect::from_min_size(pos2(x0, y), vec2(cw * BUCKETS as f32, theme::LANE_HEIGHT));
            painter.rect_filled(track, 0.0, P.base);
            let lane = &self.counts[i * BUCKETS..(i + 1) * BUCKETS];
            for (k, &c) in lane.iter().enumerate() {
                if let Some(color) = theme::heat_color(rate(c)) {
                    active = true;
                    painter.rect_filled(
                        Rect::from_min_size(
                            pos2(x0 + k as f32 * cw, y),
                            vec2(cw + 0.6, theme::LANE_HEIGHT),
                        ),
                        0.0,
                        color,
                    );
                }
            }
            // Label on the left, the last two seconds' rate beside it.
            let recent: u32 = lane[BUCKETS - 8..].iter().sum();
            painter.text(
                pos2(rect.left() + theme::CELL_PAD, y + theme::LANE_HEIGHT / 2.0),
                Align2::LEFT_CENTER,
                &self.labels[i],
                theme::bold_font(13.0),
                P.text,
            );
            painter.text(
                pos2(x0 - 10.0, y + theme::LANE_HEIGHT / 2.0),
                Align2::RIGHT_CENTER,
                format_rate(recent as f32 / 2.0),
                mono.clone(),
                P.secondary,
            );
        }

        // Time axis.
        let axis_y = lane_y(lanes) - theme::LANE_GAP + 3.0 + AXIS_HEIGHT / 2.0;
        for (x, align, text) in [
            (x0, Align2::LEFT_CENTER, "60 s ago"),
            (
                x0 + cw * BUCKETS as f32 / 2.0,
                Align2::CENTER_CENTER,
                "30 s ago",
            ),
            (x0 + cw * BUCKETS as f32, Align2::RIGHT_CENTER, "now"),
        ] {
            painter.text(
                pos2(x, axis_y),
                align,
                text,
                theme::ui_font(12.0),
                P.secondary,
            );
        }

        // The jumped-to moment.
        if let Some(ts) = self.marker {
            let k = (ts - bucket_start(now_filetime, 0)).div_euclid(TICKS_PER_BUCKET);
            if (0..BUCKETS as i64).contains(&k) {
                let x = x0 + (k as f32 + 0.5) * cw;
                painter.line_segment(
                    [
                        pos2(x, top - 2.0),
                        pos2(x, lane_y(lanes) - theme::LANE_GAP + 2.0),
                    ],
                    Stroke::new(1.5, P.accent),
                );
            }
        }

        // Hover and click.
        let mut out = StripOut {
            active,
            ..StripOut::default()
        };
        if let Some(pos) = resp.hover_pos() {
            let lane = ((pos.y - top) / (theme::LANE_HEIGHT + theme::LANE_GAP)).floor();
            if let Some(k) = bucket_at(pos.x, x0, cw)
                && lane >= 0.0
                && (lane as usize) < lanes
            {
                let lane = lane as usize;
                let x = x0 + (k as f32 + 0.5) * cw;
                painter.line_segment(
                    [
                        pos2(x, lane_y(lane)),
                        pos2(x, lane_y(lane) + theme::LANE_HEIGHT),
                    ],
                    Stroke::new(1.0, P.text),
                );
                let count = self.counts[lane * BUCKETS + k];
                let ts = bucket_start(now_filetime, k) + TICKS_PER_BUCKET / 2;
                resp.clone().on_hover_text(format!(
                    "{}: {} at {}",
                    self.labels[lane],
                    format_rate(rate(count)),
                    tracer_view::style::time_of_day(ts)
                ));
                if resp.clicked() {
                    out.clicked = Some(ts);
                    self.marker = Some(ts);
                }
            }
        }
        out
    }
}

/// The cell under x, if any.
fn bucket_at(x: f32, x0: f32, cw: f32) -> Option<usize> {
    let k = ((x - x0) / cw).floor();
    (k >= 0.0 && (k as usize) < BUCKETS).then_some(k as usize)
}

/// `812/s`, `1.2k/s`, `34k/s`.
pub fn format_rate(per_sec: f32) -> String {
    if per_sec >= 10_000.0 {
        format!("{:.0}k/s", per_sec / 1000.0)
    } else if per_sec >= 1_000.0 {
        format!("{:.1}k/s", per_sec / 1000.0)
    } else {
        format!("{per_sec:.0}/s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_short_and_plain() {
        assert_eq!(format_rate(0.0), "0/s");
        assert_eq!(format_rate(812.0), "812/s");
        assert_eq!(format_rate(1234.0), "1.2k/s");
        assert_eq!(format_rate(34_500.0), "34k/s");
    }

    #[test]
    fn a_pixel_maps_to_one_cell_or_none() {
        assert_eq!(bucket_at(100.0, 100.0, 4.0), Some(0));
        assert_eq!(bucket_at(103.9, 100.0, 4.0), Some(0));
        assert_eq!(bucket_at(104.0, 100.0, 4.0), Some(1));
        assert_eq!(bucket_at(99.0, 100.0, 4.0), None);
        assert_eq!(bucket_at(100.0 + 4.0 * BUCKETS as f32, 100.0, 4.0), None);
    }

    #[test]
    fn the_strip_steps_at_cell_boundaries() {
        let now = 133_800_000_000_000_000 + 1_000_000; // 100 ms into a cell
        let d = Strip::next_step(now);
        assert!(
            d > Duration::from_millis(100) && d <= Duration::from_millis(250),
            "{d:?}"
        );
        assert_eq!(
            Strip::next_step(now - now.rem_euclid(TICKS_PER_BUCKET)),
            Duration::from_millis(250)
        );
    }
}
