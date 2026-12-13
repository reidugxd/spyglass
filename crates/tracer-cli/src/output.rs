//! Output sinks: JSONL (one event per line, header line first) or a plain aligned line.

use etw_core::console;
use etw_core::time::filetime_to_rfc3339;
use std::io::{self, BufWriter, Write};
use tracer_engine::model::{Event, SCHEMA_VERSION};
use tracer_engine::pipeline::{Output, Sink};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Pretty,
}

pub struct StdoutSink<W: Write> {
    out: BufWriter<W>,
    format: Format,
    broken: bool,
}

impl StdoutSink<io::Stdout> {
    pub fn stdout(format: Format, raw: bool) -> Self {
        Self::new(io::stdout(), format, raw)
    }
}

impl<W: Write> StdoutSink<W> {
    pub fn new(w: W, format: Format, raw: bool) -> Self {
        let mut s = Self {
            out: BufWriter::with_capacity(64 * 1024, w),
            format,
            broken: false,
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

    fn write_bytes(&mut self, b: &[u8]) {
        if self.broken {
            return;
        }
        if self.out.write_all(b).is_err() {
            // Typically a closed pipe (`spyglass | head`): stop tracing instead of spinning.
            self.broken = true;
            console::request_shutdown();
        }
    }
}

pub fn pretty_line(e: &Event) -> String {
    let ts = filetime_to_rfc3339(e.ts);
    let time = ts.get(11..23).unwrap_or(&ts); // HH:MM:SS.mmm
    format!(
        "{time} {:>7} {:<22} {:<8} {:<6} {}",
        e.pid,
        e.process.as_deref().unwrap_or("?"),
        e.kind.as_str(),
        e.op.as_str(),
        e.path.as_deref().unwrap_or("")
    )
}

impl<W: Write> Sink for StdoutSink<W> {
    fn emit(&mut self, out: Output) {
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
            (Output::Event(e), Format::Pretty) => pretty_line(&e),
        };
        line.push('\n');
        self.write_bytes(line.as_bytes());
    }

    fn idle(&mut self) {
        if !self.broken && self.out.flush().is_err() {
            self.broken = true;
            console::request_shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value};
    use tracer_engine::model::{Kind, Op};

    fn ev() -> Event {
        Event {
            ts: 116_444_736_000_000_000 + 3_723_456_000, // 00:06:12.3456
            pid: 42,
            tid: 1,
            process: Some("notepad.exe".into()),
            kind: Kind::Process,
            op: Op::Start,
            path: Some(r"C:\Windows\notepad.exe".into()),
            detail: Map::new(),
            unresolved: false,
        }
    }

    #[test]
    fn json_output_has_a_header_then_one_valid_object_per_line() {
        let mut buf = Vec::new();
        {
            let mut s = StdoutSink::new(&mut buf, Format::Json, false);
            s.emit(Output::Event(ev()));
            s.emit(Output::Event(ev()));
            s.idle();
        }
        let text = String::from_utf8(buf).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        let header: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(header["schema_version"], 1);
        for l in &lines[1..] {
            let v: Value = serde_json::from_str(l).unwrap();
            assert_eq!(v["proc"], "notepad.exe");
            assert_eq!(v["kind"], "process");
        }
    }

    #[test]
    fn pretty_line_is_aligned_and_has_the_time_of_day() {
        let l = pretty_line(&ev());
        assert!(l.starts_with("00:06:12.345 "), "{l}");
        assert!(
            l.contains("notepad.exe")
                && l.contains("process")
                && l.ends_with(r"C:\Windows\notepad.exe")
        );
    }

    #[test]
    fn missing_proc_and_path_do_not_panic() {
        let mut e = ev();
        e.process = None;
        e.path = None;
        assert!(pretty_line(&e).contains(" ? "));
    }

    #[test]
    fn a_broken_pipe_requests_shutdown_instead_of_panicking() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        let mut s = StdoutSink::new(Closed, Format::Pretty, false);
        s.emit(Output::Event(ev()));
        s.idle();
        assert!(s.broken);
        assert!(console::shutdown_requested());
    }
}
