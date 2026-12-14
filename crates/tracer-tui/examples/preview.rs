//! Renders one synthetic frame to plain text (no terminal needed): `cargo run -p tracer-tui --example preview [WIDTH HEIGHT]`.
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use serde_json::{Map, json};
use tracer_engine::model::{Event, Kind, Op};
use tracer_tui::{input::Ui, ui};
use tracer_view::{Status, ViewConfig, ViewState};

fn main() {
    let mut a = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse::<u16>().ok());
    let (w, h) = (a.next().unwrap_or(150), a.next().unwrap_or(32));
    let mut view = ViewState::new(ViewConfig::default());
    let procs = ["Discord.exe", "chrome.exe", "explorer.exe", "MsMpEng.exe"];
    let ops = [
        (Kind::File, Op::Open),
        (Kind::File, Op::Write),
        (Kind::Registry, Op::SetValue),
        (Kind::Image, Op::Load),
        (Kind::File, Op::Read),
    ];
    for i in 0..400usize {
        let (kind, op) = ops[i % ops.len()];
        let mut detail = Map::new();
        if i % 9 == 0 {
            detail.insert("status".into(), json!("0xc0000034"));
            detail.insert("status_name".into(), json!("OBJECT_NAME_NOT_FOUND"));
        }
        view.push(Event {
            ts: 116_444_736_000_000_000 + 13 * 3_600 * 10_000_000 + i as i64 * 31_000,
            pid: 1000 + (i % 4) as u32 * 111,
            tid: 1,
            process: Some(procs[i % 4].into()),
            kind,
            op,
            path: Some(format!(
                r"C:\Users\someone\AppData\Roaming\discord\Cache\Cache_Data\f_{:06x}",
                i * 7
            )),
            detail,
            unresolved: i % 17 == 0 && kind == Kind::Registry,
        });
        if i % 40 == 39 {
            view.tick();
        }
    }
    let ui_state = Ui::new(true);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    let snap = view.snapshot(ui::table_rows(Rect::new(0, 0, w, h), true));
    let status = Status {
        session: "Spyglass-Trace".into(),
        queue_bytes: 3 << 20,
        queue_budget: 64 << 20,
        ram_mb: 21.0,
        ..Status::default()
    };
    term.draw(|f| ui::draw(f, &snap, &status, &ui_state))
        .unwrap();
    let buf = term.backend().buffer().clone();
    for row in buf.content().chunks(usize::from(w)) {
        println!(
            "{}",
            row.iter()
                .map(|c| c.symbol())
                .collect::<String>()
                .trim_end()
        );
    }
}
