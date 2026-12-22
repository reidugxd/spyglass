//! Output sinks: JSONL (one event per line, header line first) or an aligned, colored line.
//!
//! JSON is always complete. Pretty mode hides successful `OpenKey` events unless `--all` is
//! given: they are the bulk of registry traffic and rarely interesting on screen.

use anstyle::{AnsiColor, Style as Ansi};
use etw_core::console;
use etw_core::time::filetime_to_local_hms;
use std::io::{self, BufWriter, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tracer_engine::alerts::{Alert, AlertEngine};
use tracer_engine::model::{Event, Kind, Op, SCHEMA_VERSION};
use tracer_engine::pipeline::{Output, Sink};
use tracer_view::filter::ViewFilter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Pretty,
}

/// How pretty lines are rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    /// Emit ANSI escapes (the writer, an `anstream::AutoStream`, strips them when not wanted).
    pub color: bool,
    /// Terminal width in characters; paths are shortened in the middle to fit. `None` = no limit.
    pub width: Option<usize>,
    /// Show events that are hidden by default (successful `OpenKey`).
    pub all: bool,
}

pub struct StdoutSink<W: Write> {
    out: BufWriter<W>,
    format: Format,
    style: Style,
    broken: bool,
    hidden: Arc<AtomicU64>,
    /// Set when writing failed for a reason other than a closed pipe (disk full, ...).
    failed: Arc<AtomicBool>,
    /// `--alerts`: the rule engine, and whether only alerts are printed (`--alerts-only`).
    alerts: Option<(AlertEngine, bool)>,
    filter: Option<ViewFilter>,
}

impl StdoutSink<anstream::AutoStream<io::Stdout>> {
    /// Standard output; colors follow the terminal (`NO_COLOR`, pipes and old consoles degrade).
    pub fn stdout(format: Format, style: Style, raw: bool) -> Self {
        Self::new(anstream::AutoStream::auto(io::stdout()), format, style, raw)
    }
}

impl<W: Write> StdoutSink<W> {
    pub fn new(w: W, format: Format, style: Style, raw: bool) -> Self {
        let mut s = Self {
            out: BufWriter::with_capacity(64 * 1024, w),
            format,
            style,
            broken: false,
            hidden: Arc::new(AtomicU64::new(0)),
            failed: Arc::new(AtomicBool::new(false)),
            alerts: None,
            filter: None,
        };
        if format == Format::Json && !raw {
            let header = format!(
                "{{\"schema_version\":{SCHEMA_VERSION},\"tool\":\"spyglass\",\"version\":\"{}\"}}\n",
                env!("CARGO_PKG_VERSION")
            );
            s.write_bytes(header.as_bytes());
        }
        s
    }

    /// `Some(only)` turns on behavior alerts (`only` = print nothing but the alerts).
    /// `--filter`: only matching events are written (already checked at startup).
    pub fn with_filter(mut self, expr: Option<&str>) -> Self {
        self.filter = expr.map(|x| {
            // The CLI's own defaults: `--all` alone decides about successful key opens.
            let mut f = ViewFilter::default();
            f.show_ok_open_key = true;
            f.set_query(x);
            f
        });
        self
    }

    pub fn with_alerts(mut self, mode: Option<bool>) -> Self {
        self.alerts = mode.map(|only| (AlertEngine::default(), only));
        self
    }

    /// Number of events hidden from the pretty view (shared so the caller can read it afterwards).
    pub fn hidden_counter(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.hidden)
    }

    /// Set when a write failed for a reason other than a closed pipe (the run must then fail).
    pub fn failed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.failed)
    }

    /// A closed pipe (`spyglass | head`, jq exited) is a normal way to stop; any other error
    /// (disk full, ...) means data was lost and is reported once.
    fn on_write_error(&mut self, e: &io::Error) {
        self.broken = true;
        if e.kind() != io::ErrorKind::BrokenPipe && !self.failed.swap(true, Ordering::Relaxed) {
            eprintln!("spyglass: error: writing the output failed: {e}");
        }
        console::request_shutdown();
    }

    fn write_bytes(&mut self, b: &[u8]) {
        if self.broken {
            return;
        }
        if let Err(e) = self.out.write_all(b) {
            self.on_write_error(&e);
        }
    }
}

// ---------------------------------------------------------------- pretty rendering

const SUCCESS: &str = "0x00000000";

/// `true` when the event carries no status or a successful one.
pub fn succeeded(e: &Event) -> bool {
    e.detail
        .get("status")
        .and_then(|s| s.as_str())
        .is_none_or(|s| s == SUCCESS)
}

/// Successful `OpenKey`: hidden in pretty mode unless `--all`.
pub fn hidden_by_default(e: &Event) -> bool {
    e.kind == Kind::Registry && e.op == Op::OpenKey && succeeded(e)
}

/// Failure marker shown after the path, e.g. `OBJECT_NAME_NOT_FOUND` or `0xc0000123`.
fn failure_label(e: &Event) -> Option<String> {
    let status = e.detail.get("status")?;
    match status.as_str() {
        None => Some("no status".to_owned()), // null: a create that never got its OperationEnd
        Some(SUCCESS) => None,
        Some(code) => Some(
            e.detail
                .get("status_name")
                .and_then(|n| n.as_str())
                .unwrap_or(code)
                .to_owned(),
        ),
    }
}

fn kind_color(k: Kind) -> AnsiColor {
    match k {
        Kind::Process => AnsiColor::Magenta,
        Kind::Image => AnsiColor::Blue,
        Kind::File => AnsiColor::Green,
        Kind::Registry => AnsiColor::Yellow,
        Kind::Network => AnsiColor::Cyan,
    }
}

/// Shortens `s` to at most `max` characters by replacing the middle with an ellipsis, keeping
/// the start (drive/root) and the end (file name).
pub fn ellipsize_middle(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_owned();
    }
    if max <= 1 {
        return "…".chars().take(max).collect();
    }
    let keep = max - 1;
    let tail = keep / 2;
    let head = keep - tail;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// One aligned line (no trailing newline). With `style.color` it contains ANSI escapes.
pub fn pretty_line(e: &Event, style: &Style) -> String {
    let time = &filetime_to_local_hms(e.ts); // HH:MM:SS.mmm, local time (JSON stays UTC)
    let proc = ellipsize_middle(e.process.as_deref().unwrap_or("?"), 22);
    let kind = e.kind.as_str();
    let op = e.op.as_str();
    let fail = failure_label(e);
    let path_text = match (&e.path, e.unresolved) {
        (Some(p), _) => p.clone(),
        (None, true) => e
            .detail
            .get("relative_name")
            .and_then(|r| r.as_str())
            .map_or_else(
                || "(unresolved)".to_owned(),
                |r| format!("(unresolved) …\\{r}"),
            ),
        (None, false) => String::new(),
    };

    let fixed = time.len() + 1 + 7 + 1 + 22 + 1 + 8 + 1 + 11 + 1;
    let fail_len = fail.as_ref().map_or(0, |f| f.chars().count() + 1);
    let path_shown = match style.width {
        Some(w) => ellipsize_middle(&path_text, w.saturating_sub(fixed + fail_len + 1).max(8)),
        None => path_text,
    };

    if !style.color {
        let mut line = format!(
            "{time} {:>7} {proc:<22} {kind:<8} {op:<11} {path_shown}",
            e.pid
        );
        if let Some(f) = fail {
            line.push(' ');
            line.push_str(&f);
        }
        return line;
    }
    let dim = Ansi::new().dimmed();
    let k = kind_color(e.kind).on_default();
    let failed = fail.is_some();
    let red = AnsiColor::Red.on_default().bold();
    let op_style = if failed { red } else { Ansi::new().bold() };
    let path_style = if e.unresolved && e.path.is_none() {
        dim
    } else {
        Ansi::new()
    };
    let mut line = format!(
        "{dim}{time}{dim:#} {:>7} {proc:<22} {k}{kind:<8}{k:#} {op_style}{op:<11}{op_style:#} {path_style}{path_shown}{path_style:#}",
        e.pid
    );
    if let Some(f) = fail {
        line.push_str(&format!(" {red}{f}{red:#}"));
    }
    line
}

fn pretty_alert(a: &Alert) -> String {
    let id = a
        .attack
        .as_deref()
        .map(|t| format!(" [{t}]"))
        .unwrap_or_default();
    format!(
        "! {} {}{id}: {}",
        a.severity.as_str().to_uppercase(),
        a.title,
        a.why
    )
}

impl<W: Write> Sink for StdoutSink<W> {
    fn emit(&mut self, out: Output) {
        let mut only = false;
        if let Output::Event(e) = &out
            && let Some((engine, o)) = self.alerts.as_mut()
        {
            only = *o;
            let raised = engine.observe(e);
            for a in raised {
                let mut line = match self.format {
                    Format::Json => a.to_json().to_string(),
                    Format::Pretty => pretty_alert(&a),
                };
                line.push('\n');
                self.write_bytes(line.as_bytes());
            }
        }
        if only {
            return;
        }
        if let (Output::Event(e), Some(f)) = (&out, &self.filter)
            && !f.matches(e)
        {
            return;
        }
        let mut line = match (out, self.format) {
            (Output::Raw(r), _) => r.to_string(),
            (Output::Event(e), Format::Json) => match serde_json::to_string(&e) {
                Ok(s) => s,
                Err(err) => {
                    // Never emit a blank line into a JSONL stream.
                    tracing::warn!(error = %err, "dropping an event that failed to serialize");
                    return;
                }
            },
            (Output::Event(e), Format::Pretty) => {
                if !self.style.all && hidden_by_default(&e) {
                    self.hidden.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                pretty_line(&e, &self.style)
            }
        };
        line.push('\n');
        self.write_bytes(line.as_bytes());
    }

    fn idle(&mut self) {
        if !self.broken
            && let Err(e) = self.out.flush()
        {
            self.on_write_error(&e);
        }
    }
}

#[cfg(test)]
mod tests;
