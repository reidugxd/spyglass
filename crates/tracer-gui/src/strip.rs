//! The thermal strip: the window's one bold element. One lane per monitored target, the last 60
//! seconds from left to right, a cell every 250 ms, coloured on the thermal ramp (logarithmic) by
//! the TRUE event rate over the second ending at that cell: a sliding window sampled every 250 ms,
//! computed from events binned by their own ETW timestamps. Nothing is invented: a cell with no
//! events is empty, and what ETW has not delivered yet is drawn as such.
//!
//! * Recorded time has a dark track; time when nothing was being recorded (before the capture
//!   started, while stopped) has no track at all, only the surface: "not recording", never zero.
//! * The newest cells (ETW delivers in batches about a second apart) are "pending": faded and
//!   hatched, because their count is still growing.
//! * Hovering reads a cell out; clicking a recorded cell jumps the table to that moment.
//! * It is the only thing in the window that moves: it advances one cell every 250 ms.

use crate::theme::{self, P};
use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, pos2, vec2};
use std::time::Duration;
use tracer_view::heat::{BUCKET_MS, BUCKETS, Span, bucket_start, rate, recorded, window_rate};
use tracer_view::{Shared, lock};

const TICKS_PER_BUCKET: i64 = BUCKET_MS * 10_000;
const AXIS_HEIGHT: f32 = 18.0;

#[derive(Debug, Clone, Default)]
pub struct StripOut {
    /// Something chosen in the strip's right-click menu.
    pub act: Option<StripAct>,
    /// The FILETIME of the clicked cell (its middle).
    pub clicked: Option<i64>,
    /// The strip has something to advance: heat in view, or a recording in progress.
    pub active: bool,
}

/// What the strip's context menu asks the window to do (`ts` is a FILETIME).
#[derive(Debug, Clone, PartialEq)]
pub enum StripAct {
    JumpHere(i64),
    OnlyRange(i64),
    TopPrograms(i64),
    StopWatching(String),
}

pub struct Strip {
    counts: Vec<u32>,
    labels: Vec<String>,
    spans: Vec<Span>,
    recorded: Vec<bool>,
    /// The moment the table was last jumped to, marked on the strip while it is in view.
    pub marker: Option<i64>,
    /// (FILETIME, high severity) of alerts to mark on the strip; refreshed by the app each frame.
    pub alert_marks: Vec<(i64, bool)>,
    menu_at: Option<(i64, usize)>,
    /// Show each 250 ms cell's own rate instead of the one-second average (kept for the session).
    pub detail: bool,
}

impl Strip {
    pub fn new() -> Self {
        Strip {
            counts: Vec::new(),
            labels: Vec::new(),
            spans: Vec::new(),
            recorded: Vec::with_capacity(BUCKETS),
            marker: None,
            alert_marks: Vec::new(),
            menu_at: None,
            detail: false,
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

    /// `pending_secs`: how much of the newest strip ETW may not have delivered yet (0 for feeds
    /// that stamp events with the time they are made).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        view: &Shared,
        now_filetime: i64,
        pending_secs: f32,
    ) -> StripOut {
        let lanes = {
            let g = lock(view);
            let n = g.heat_fill(now_filetime, &mut self.counts);
            g.heat_spans(&mut self.spans);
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
        self.recorded.clear();
        self.recorded
            .extend((0..BUCKETS).map(|k| recorded(&self.spans, bucket_start(now_filetime, k))));
        let pending_cells =
            ((pending_secs * 1000.0 / BUCKET_MS as f32).ceil() as usize).min(BUCKETS);
        // The current cell is always incomplete, whatever the source.
        let first_pending = BUCKETS - pending_cells.max(1);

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
        let mut active = self.spans.last().is_some_and(|s| s.1 == i64::MAX);

        for i in 0..lanes {
            let y = lane_y(i);
            let lane = &self.counts[i * BUCKETS..(i + 1) * BUCKETS];
            for k in 0..BUCKETS {
                let Some(r) = cell_rate(lane, &self.recorded, k, self.detail) else {
                    continue; // not recording: no track, only the surface
                };
                let cell = Rect::from_min_max(
                    pos2(cell_edge(x0, cw, k), y),
                    pos2(cell_edge(x0, cw, k + 1), y + theme::LANE_HEIGHT),
                );
                painter.rect_filled(cell, 0.0, P.base);
                let heat = theme::heat_color(r);
                active |= heat.is_some();
                let pending = k >= first_pending;
                if let Some(c) = heat {
                    let color = if pending { theme::pending(c) } else { c };
                    painter.rect_filled(cell, 0.0, color);
                }
                if pending {
                    hatch(&painter, cell);
                }
            }
            // Label on the left, the latest COMPLETE second's rate beside it (not the pending cells).
            let recent = window_rate(lane, &self.recorded, first_pending.saturating_sub(1));
            painter.text(
                pos2(rect.left() + theme::CELL_PAD, y + theme::LANE_HEIGHT / 2.0),
                Align2::LEFT_CENTER,
                &self.labels[i],
                theme::bold_font(13.0),
                P.text,
            );
            if let Some(r) = recent {
                painter.text(
                    pos2(x0 - 10.0, y + theme::LANE_HEIGHT / 2.0),
                    Align2::RIGHT_CENTER,
                    format_rate(r),
                    mono.clone(),
                    theme::dim(),
                );
            }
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
                theme::dim(),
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

        // Alerts: a small red triangle above the lanes at the moment each one was raised.
        for &(ts, high) in &self.alert_marks {
            let k = (ts - bucket_start(now_filetime, 0)).div_euclid(TICKS_PER_BUCKET);
            if (0..BUCKETS as i64).contains(&k) {
                let x = x0 + (k as f32 + 0.5) * cw;
                let s = if high { 5.0 } else { 3.5 };
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        pos2(x - s, top - 4.0),
                        pos2(x + s, top - 4.0),
                        pos2(x, top + s - 2.0),
                    ],
                    if high { P.fail } else { theme::alarm() },
                    Stroke::NONE,
                ));
            }
        }

        // The Smooth / Detail switch, under the lane labels. Added after the strip's own response, so
        // it takes the click when the pointer is over it.
        let switch = Rect::from_min_size(
            pos2(rect.left() + theme::CELL_PAD, axis_y - 8.0),
            vec2(150.0, 16.0),
        );
        let switch_resp = ui
            .interact(switch, ui.scope_id().with("strip-detail"), Sense::click())
            .on_hover_text(if self.detail {
                "Showing each 250 ms cell's own rate: a service that wakes once a second shows as a pulse. Click for the one-second average."
            } else {
                "Showing the average rate over one second. Click to see each 250 ms cell on its own."
            });
        painter.text(
            switch.left_center(),
            Align2::LEFT_CENTER,
            if self.detail {
                "Detail (250 ms)"
            } else {
                "Smooth (1 s)"
            },
            theme::ui_font(12.0),
            if switch_resp.hovered() {
                P.text
            } else {
                P.accent
            },
        );
        if switch_resp.clicked() {
            self.detail = !self.detail;
        }

        // Hover and click.
        let mut out = StripOut {
            active,
            ..StripOut::default()
        };
        if resp.secondary_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let lane = ((pos.y - top) / (theme::LANE_HEIGHT + theme::LANE_GAP)).floor();
            self.menu_at = bucket_at(pos.x, x0, cw)
                .filter(|_| lane >= 0.0 && (lane as usize) < lanes)
                .map(|k| {
                    (
                        bucket_start(now_filetime, k) + TICKS_PER_BUCKET / 2,
                        lane as usize,
                    )
                });
        }
        let menu_at = self.menu_at;
        let labels = &self.labels;
        resp.context_menu(|ui| {
            let Some((ts, lane)) = menu_at else {
                ui.label("Right-click a moment in a lane");
                return;
            };
            if ui.button("Jump table here").clicked() {
                out.act = Some(StripAct::JumpHere(ts));
                ui.close();
            }
            if ui.button("Show only this time range").clicked() {
                out.act = Some(StripAct::OnlyRange(ts));
                ui.close();
            }
            if ui.button("Top programs in this moment").clicked() {
                out.act = Some(StripAct::TopPrograms(ts));
                ui.close();
            }
            if let Some(label) = labels.get(lane)
                && label != "All processes"
                && ui.button(format!("Stop watching {label}")).clicked()
            {
                out.act = Some(StripAct::StopWatching(label.clone()));
                ui.close();
            }
        });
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
                let cells = &self.counts[lane * BUCKETS..(lane + 1) * BUCKETS];
                let ts = bucket_start(now_filetime, k) + TICKS_PER_BUCKET / 2;
                let tip = match cell_rate(cells, &self.recorded, k, self.detail) {
                    None => "Not recording".to_owned(),
                    Some(r) if self.detail && k >= first_pending => format!(
                        "{}: {} so far in this 250 ms cell at {} (still arriving)",
                        self.labels[lane],
                        format_rate(r),
                        tracer_view::style::time_of_day(ts)
                    ),
                    Some(r) if self.detail => format!(
                        "{}: {} in this 250 ms cell at {}",
                        self.labels[lane],
                        format_rate(r),
                        tracer_view::style::time_of_day(ts)
                    ),
                    Some(r) if k >= first_pending => format!(
                        "{}: {} so far at {} (the newest events are still arriving)",
                        self.labels[lane],
                        format_rate(r),
                        tracer_view::style::time_of_day(ts)
                    ),
                    Some(r) => format!(
                        "{}: {} at {} (average over one second; this cell alone holds {})",
                        self.labels[lane],
                        format_rate(r),
                        tracer_view::style::time_of_day(ts),
                        format_rate(rate(cells[k])),
                    ),
                };
                resp.clone().on_hover_text(tip);
                if resp.clicked() && self.recorded[k] {
                    out.clicked = Some(ts);
                    self.marker = Some(ts);
                }
            }
        }
        out
    }
}

/// The rate drawn for cell `k`: the one-second average (smooth) or the cell's own count scaled to
/// events per second (detail). `None` when nothing was recorded then.
fn cell_rate(counts: &[u32], recorded: &[bool], k: usize, detail: bool) -> Option<f32> {
    if detail {
        recorded[k].then(|| rate(counts[k]))
    } else {
        window_rate(counts, recorded, k)
    }
}

/// The pixel edge between cell `k - 1` and cell `k`: rounded to a whole pixel and shared by both
/// neighbours, so adjacent cells meet exactly (no seams, no overlap).
fn cell_edge(x0: f32, cw: f32, k: usize) -> f32 {
    (x0 + k as f32 * cw).round()
}

/// Fine vertical lines over a pending cell: "this is still being filled in".
fn hatch(painter: &egui::Painter, cell: Rect) {
    let hatch: Color32 = theme::PENDING_HATCH;
    let mut x = cell.left() + 1.0;
    while x < cell.right() {
        painter.line_segment(
            [pos2(x, cell.top()), pos2(x, cell.bottom())],
            Stroke::new(1.0, hatch),
        );
        x += 3.0;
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
    fn detail_shows_the_pulse_and_smooth_shows_the_average() {
        let mut counts = vec![0u32; 12];
        for i in (0..12).step_by(4) {
            counts[i] = 1_367;
        }
        let rec = vec![true; 12];
        let detail: Vec<_> = (4..8)
            .map(|k| cell_rate(&counts, &rec, k, true).unwrap())
            .collect();
        let smooth: Vec<_> = (4..8)
            .map(|k| cell_rate(&counts, &rec, k, false).unwrap())
            .collect();
        assert_eq!(detail, [5_468.0, 0.0, 0.0, 0.0], "the once-a-second pulse");
        assert!(
            smooth.iter().all(|r| *r == 1_367.0),
            "the same events as a steady rate"
        );
        assert_eq!(cell_rate(&counts, &[false; 12], 3, true), None);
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

    #[test]
    fn adjacent_cells_meet_on_whole_pixels_and_never_overlap() {
        for cw in [0.9f32, 3.7, 4.53, 4.55, 6.0] {
            for k in 0..BUCKETS {
                let (a, b) = (cell_edge(100.3, cw, k), cell_edge(100.3, cw, k + 1));
                assert!(b >= a, "cell {k} at width {cw} overlaps its neighbour");
                assert_eq!(a, a.round(), "edges are whole pixels");
            }
        }
    }
}
