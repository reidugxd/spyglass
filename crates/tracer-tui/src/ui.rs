//! Drawing. Pure functions of a [`Snapshot`] (plus the little UI state), so a frame can be rendered
//! into a test buffer.

use crate::input::{Mode, Ui};
use crate::theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Sparkline};
use tracer_engine::model::Kind;
use tracer_view::Status;
use tracer_view::state::{Row, Snapshot};
use tracer_view::style::{ellipsize_middle, kind_label, kind_tint, time_of_day};

pub struct Areas {
    pub header: Rect,
    pub table: Rect,
    pub side: Option<Rect>,
    pub filter: Rect,
    pub footer: Rect,
}

pub fn layout(area: Rect, side_panel: bool) -> Areas {
    let [header, body, filter, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    if side_panel && area.width >= theme::SIDE_MIN_TERMINAL_WIDTH {
        let [table, side] =
            Layout::horizontal([Constraint::Min(40), Constraint::Length(theme::SIDE_WIDTH)])
                .areas(body);
        Areas {
            header,
            table,
            side: Some(side),
            filter,
            footer,
        }
    } else {
        Areas {
            header,
            table: body,
            side: None,
            filter,
            footer,
        }
    }
}

/// Rows the table can show in `area` (its border takes two).
pub fn table_rows(area: Rect, side_panel: bool) -> usize {
    usize::from(layout(area, side_panel).table.height.saturating_sub(2))
}

/// `1,234` below 10k, then `12.3k`, `4.5M`.
pub fn fmt_count(n: u64) -> String {
    if n < 10_000 {
        let s = n.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

pub fn draw(f: &mut Frame, snap: &Snapshot, status: &Status, ui: &Ui) {
    let a = layout(f.area(), ui.side_panel);
    draw_header(f, a.header, snap, status);
    draw_table(f, a.table, snap);
    if let Some(side) = a.side {
        draw_side(f, side, snap);
    }
    draw_filter(f, a.filter, snap, ui);
    draw_footer(f, a.footer, snap);
    if ui.help {
        draw_help(f, f.area());
    }
}

fn draw_header(f: &mut Frame, area: Rect, snap: &Snapshot, status: &Status) {
    let state = if snap.paused {
        Span::styled(" PAUSED ", theme::paused())
    } else {
        Span::styled(" LIVE ", theme::live())
    };
    let mut spans = vec![
        Span::styled(" spyglass ", theme::accent()),
        state,
        Span::raw(format!(
            "  {} events  {}/s",
            fmt_count(snap.total_seen),
            fmt_count(snap.eps_now)
        )),
    ];
    if snap.paused {
        spans.push(Span::styled(
            format!("  +{} while paused", fmt_count(snap.arrived_while_paused)),
            theme::dim(),
        ));
    }
    let bad = status.drops > 0 || status.etw_lost > 0;
    spans.push(Span::styled(
        format!("  drops {}  ETW lost {}", status.drops, status.etw_lost),
        if bad { theme::warn() } else { theme::dim() },
    ));
    spans.push(Span::styled(
        format!(
            "  queue {:.0}/{:.0} MB  RAM {:.0} MB",
            status.queue_bytes as f64 / 1_048_576.0,
            status.queue_budget as f64 / 1_048_576.0,
            status.ram_mb
        ),
        theme::dim(),
    ));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn row_line(r: &Row, path_width: usize) -> Line<'static> {
    let color = theme::tint(kind_tint(r.kind));
    let mut path = if r.path.is_empty() && r.unresolved {
        "(unresolved)".to_owned()
    } else {
        r.path.clone()
    };
    let result = r.result.as_ref().map(|s| format!("  {s}"));
    let room = path_width.saturating_sub(result.as_ref().map_or(0, |s| s.chars().count()));
    path = ellipsize_middle(&path, room.max(8));
    let proc_text = format!("{}:{}", r.process, r.pid);
    let mut spans = vec![
        Span::styled(
            format!("{:<w$} ", time_of_day(r.ts), w = theme::COL_TIME),
            theme::dim(),
        ),
        Span::raw(format!(
            "{:<w$} ",
            ellipsize_middle(&proc_text, theme::COL_PROC),
            w = theme::COL_PROC
        )),
        Span::styled(
            format!("{:<w$} ", kind_label(r.kind), w = theme::COL_KIND),
            Style::new().fg(color),
        ),
        Span::styled(
            format!("{:<w$} ", r.op.as_str(), w = theme::COL_OP),
            Style::new().fg(color),
        ),
        Span::styled(path, theme::path_style(r.severity)),
    ];
    if let Some(res) = result {
        spans.push(Span::styled(res, theme::failure_label()));
    }
    Line::from(spans)
}

fn draw_table(f: &mut Frame, area: Rect, snap: &Snapshot) {
    let title = if snap.matching == 0 {
        " Events ".to_owned()
    } else {
        format!(
            " Events  {}/{}{} ",
            fmt_count(snap.position as u64),
            fmt_count(snap.matching as u64),
            if snap.following {
                ""
            } else {
                "  (scrolled, End = follow)"
            }
        )
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .title(title);
    let inner = block.inner(area);
    let fixed = theme::COL_TIME + theme::COL_PROC + theme::COL_KIND + theme::COL_OP + 4;
    let path_width = usize::from(inner.width).saturating_sub(fixed);
    let lines: Vec<Line> = if snap.rows.is_empty() {
        vec![Line::styled(
            if snap.total_seen == 0 {
                "waiting for events (ETW delivers them in bursts, the first can take 1-2 s)..."
            } else {
                "no event matches the filter"
            },
            theme::dim(),
        )]
    } else {
        snap.rows.iter().map(|r| row_line(r, path_width)).collect()
    };
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn top_lines(entries: &[tracer_view::aggregate::TopEntry], width: usize) -> Vec<Line<'static>> {
    if entries.is_empty() {
        return vec![Line::styled("-", theme::dim())];
    }
    entries
        .iter()
        .map(|e| {
            let count = format!("{:>6} ", fmt_count(e.count));
            let room = width.saturating_sub(count.chars().count());
            Line::from(vec![
                Span::styled(count, theme::accent()),
                Span::raw(ellipsize_middle(&e.label, room.max(6))),
            ])
        })
        .collect()
}

fn draw_side(f: &mut Frame, area: Rect, snap: &Snapshot) {
    let n = snap.top_processes.len().max(3) as u16;
    let [spark, procs, paths] = Layout::vertical([
        Constraint::Length(theme::SPARK_HEIGHT),
        Constraint::Length(n + 2),
        Constraint::Min(3),
    ])
    .areas(area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .title(format!(
            " events/s  now {}  peak {} ",
            fmt_count(snap.eps_now),
            fmt_count(snap.eps_peak)
        ));
    let inner = block.inner(spark);
    f.render_widget(block, spark);
    // The newest samples are the rightmost: keep the tail that fits.
    let keep = usize::from(inner.width).min(snap.eps_history.len());
    let tail = snap.eps_history[snap.eps_history.len() - keep..].to_vec();
    f.render_widget(
        Sparkline::default().data(tail).style(theme::accent()),
        inner,
    );

    let w = usize::from(theme::SIDE_WIDTH).saturating_sub(2);
    let pb = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .title(" top processes ");
    f.render_widget(
        Paragraph::new(top_lines(&snap.top_processes, w)).block(pb),
        procs,
    );
    let hb = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .title(" top paths ");
    f.render_widget(
        Paragraph::new(top_lines(&snap.top_paths, w)).block(hb),
        paths,
    );
}

fn draw_filter(f: &mut Frame, area: Rect, snap: &Snapshot, ui: &Ui) {
    let line = if ui.mode == Mode::Filter {
        Line::from(vec![
            Span::styled(" / ", theme::accent()),
            Span::raw(ui.input.clone()),
            Span::styled("_", theme::accent()),
            Span::styled(
                "   p:name  path:text  k:file|reg|proc|image  op:Write  !fail     Enter keep  Esc cancel",
                theme::dim(),
            ),
        ])
    } else {
        let flt = &snap.filter;
        let mut spans = vec![Span::styled(" filter ", theme::dim())];
        if flt.text.is_empty() {
            spans.push(Span::styled("(none: press /)", theme::dim()));
        } else {
            spans.push(Span::raw(flt.text.clone()));
        }
        for (key, kind) in [
            ('1', Kind::Process),
            ('2', Kind::Image),
            ('3', Kind::File),
            ('4', Kind::Registry),
        ] {
            let on = flt.kinds.contains(kind);
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("{key}:{}", kind_label(kind)),
                if on {
                    Style::new().fg(theme::tint(kind_tint(kind)))
                } else {
                    theme::dim().add_modifier(ratatui::style::Modifier::CROSSED_OUT)
                },
            ));
        }
        if flt.failures_only {
            spans.push(Span::styled("  failures only", theme::failure()));
        }
        if flt.show_ok_open_key {
            spans.push(Span::styled("  +OpenKey ok", theme::dim()));
        }
        Line::from(spans)
    };
    f.render_widget(Paragraph::new(line), area);
}

fn draw_footer(f: &mut Frame, area: Rect, snap: &Snapshot) {
    let pause = if snap.paused { "resume" } else { "pause" };
    let text = format!(
        " space {pause} · / filter · f failures · o OpenKey · 1-4 kinds · c clear · ↑↓ PgUp/Dn scroll · End follow · Tab panel · ? help · q quit"
    );
    f.render_widget(Paragraph::new(Line::styled(text, theme::dim())), area);
}

fn draw_help(f: &mut Frame, full: Rect) {
    let w = 64.min(full.width);
    let h = 17.min(full.height);
    let area = Rect {
        x: full.x + (full.width - w) / 2,
        y: full.y + (full.height - h) / 2,
        width: w,
        height: h,
    };
    let rows = [
        ("space / p", "pause or resume the view (capture continues)"),
        ("/", "filter box (applies while you type)"),
        ("  p:NAME", "process name contains NAME, or exact PID"),
        ("  path:TEXT", "path contains TEXT (a bare word works too)"),
        ("  k:file", "kind: file reg proc image"),
        ("  op:Write", "operation name"),
        ("  !fail", "failures only"),
        ("f  o", "failures only; show successful OpenKey"),
        ("1 2 3 4", "toggle proc, image, file, reg"),
        ("↑ ↓ PgUp PgDn", "scroll (j k also)"),
        ("Home  End", "oldest row; follow the newest"),
        ("c", "clear the view"),
        ("Tab", "side panel on/off"),
        ("q  Ctrl+C", "quit (stops the ETW session)"),
    ];
    let mut lines = vec![Line::raw("")];
    for (k, d) in rows {
        lines.push(Line::from(vec![
            Span::styled(format!(" {k:<15}"), theme::accent()),
            Span::raw(d),
        ]));
    }
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(theme::accent())
                .title(" keys (any key closes) "),
        ),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use serde_json::{Map, json};
    use tracer_engine::model::{Event, Op};
    use tracer_view::{ViewConfig, ViewState};

    fn event(i: usize, status: Option<&str>) -> Event {
        let mut detail = Map::new();
        if let Some(s) = status {
            detail.insert("status".into(), json!(s));
        }
        Event {
            ts: 116_444_736_000_000_000,
            pid: 4242,
            tid: 1,
            process: Some("Discord.exe".into()),
            kind: Kind::File,
            op: Op::Open,
            path: Some(format!("C:\\Users\\x\\AppData\\Roaming\\discord\\file{i}")),
            detail,
            unresolved: false,
        }
    }

    fn render(w: u16, h: u16, ui: &Ui, view: &mut ViewState) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let rows = table_rows(Rect::new(0, 0, w, h), ui.side_panel);
        let snap = view.snapshot(rows);
        let status = Status {
            queue_budget: 64 << 20,
            ..Status::default()
        };
        term.draw(|f| draw(f, &snap, &status, ui)).unwrap();
        let buf = term.backend().buffer().clone();
        buf.content()
            .chunks(usize::from(w))
            .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_frame_shows_rows_failures_and_the_side_panel() {
        let mut view = ViewState::new(ViewConfig::default());
        for i in 0..30 {
            view.push(event(i, None));
        }
        view.push(event(99, Some("0xc0000034")));
        view.tick();
        let ui = Ui::new(true);
        let text = render(140, 30, &ui, &mut view);
        assert!(text.contains("LIVE"), "{text}");
        assert!(text.contains("Discord.exe:4242"), "{text}");
        assert!(text.contains("file99"), "{text}");
        assert!(text.contains("0xc0000034"), "failure label");
        assert!(text.contains("top processes") && text.contains("top paths"));
    }

    #[test]
    fn a_narrow_terminal_hides_the_side_panel_and_does_not_panic() {
        let mut view = ViewState::new(ViewConfig::default());
        view.push(event(1, None));
        let ui = Ui::new(true);
        let text = render(80, 12, &ui, &mut view);
        assert!(!text.contains("top processes"));
        // Degenerate sizes must not panic either.
        render(20, 4, &ui, &mut view);
    }

    #[test]
    fn paused_and_help_are_visible() {
        let mut view = ViewState::new(ViewConfig::default());
        view.pause();
        let mut ui = Ui::new(false);
        assert!(render(100, 20, &ui, &mut view).contains("PAUSED"));
        ui.help = true;
        assert!(render(100, 24, &ui, &mut view).contains("any key closes"));
    }

    #[test]
    fn counts_are_compact() {
        assert_eq!(fmt_count(0), "0");
        assert_eq!(fmt_count(1234), "1,234");
        assert_eq!(fmt_count(12_345), "12.3k");
        assert_eq!(fmt_count(4_500_000), "4.5M");
    }
}
