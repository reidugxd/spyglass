use super::*;
use serde_json::{Map, Value, json};

fn ev(kind: Kind, op: Op, path: Option<&str>) -> Event {
    Event {
        ts: 116_444_736_000_000_000 + 3_723_456_000, // 00:06:12.3456
        pid: 42,
        tid: 1,
        process: Some("notepad.exe".into()),
        kind,
        op,
        path: path.map(str::to_owned),
        detail: Map::new(),
        unresolved: false,
    }
}

fn with_status(mut e: Event, code: &str, name: Option<&str>) -> Event {
    e.detail.insert("status".into(), json!(code));
    if let Some(n) = name {
        e.detail.insert("status_name".into(), json!(n));
    }
    e
}

fn plain(s: &str) -> String {
    anstream::adapter::strip_str(s).to_string()
}

fn json_sink(buf: &mut Vec<u8>) -> StdoutSink<&mut Vec<u8>> {
    StdoutSink::new(buf, Format::Json, Style::default(), false)
}

#[test]
fn json_output_has_a_header_then_one_valid_object_per_line() {
    let mut buf = Vec::new();
    {
        let mut s = json_sink(&mut buf);
        s.emit(Output::Event(ev(
            Kind::Process,
            Op::Start,
            Some(r"C:\Windows\notepad.exe"),
        )));
        s.emit(Output::Event(ev(Kind::Process, Op::Stop, None)));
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
    }
}

#[test]
fn json_is_complete_even_for_successful_open_key() {
    let mut buf = Vec::new();
    {
        let mut s = json_sink(&mut buf);
        let e = with_status(
            ev(Kind::Registry, Op::OpenKey, Some(r"HKLM\SOFTWARE")),
            SUCCESS,
            Some("SUCCESS"),
        );
        s.emit(Output::Event(e));
        s.idle();
    }
    assert_eq!(
        String::from_utf8(buf).unwrap().lines().count(),
        2,
        "header + the OpenKey"
    );
}

#[test]
fn non_ascii_paths_are_written_as_utf8_in_json() {
    let mut buf = Vec::new();
    {
        let mut s = json_sink(&mut buf);
        s.emit(Output::Event(ev(
            Kind::File,
            Op::Open,
            Some(r"C:\Temp\încercare-ș.txt"),
        )));
        s.idle();
    }
    let text = String::from_utf8(buf).unwrap();
    assert!(text.contains("încercare-ș.txt"), "{text}");
    let v: Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(v["path"], r"C:\Temp\încercare-ș.txt");
}

// ---------------------------------------------------------------- pretty

#[test]
fn pretty_line_is_aligned_and_has_the_time_of_day() {
    let l = pretty_line(
        &ev(Kind::Process, Op::Start, Some(r"C:\Windows\notepad.exe")),
        &Style::default(),
    );
    assert!(l.contains(":12.345 ") && l.as_bytes()[2] == b':', "{l}");
    assert!(
        l.contains("notepad.exe")
            && l.contains("process")
            && l.contains("Start")
            && l.ends_with(r"C:\Windows\notepad.exe")
    );
}

#[test]
fn columns_line_up_across_events() {
    let a = pretty_line(&ev(Kind::File, Op::Open, Some("X")), &Style::default());
    let b = pretty_line(
        &ev(Kind::Registry, Op::DeleteValue, Some("X")),
        &Style::default(),
    );
    assert_eq!(
        a.find('X'),
        b.find('X'),
        "path column must start at the same offset\n{a}\n{b}"
    );
}

#[test]
fn failures_show_their_status_name_or_code() {
    let e = with_status(
        ev(Kind::File, Op::Open, Some(r"C:\nope")),
        "0xc0000034",
        Some("OBJECT_NAME_NOT_FOUND"),
    );
    assert!(pretty_line(&e, &Style::default()).ends_with(r"C:\nope OBJECT_NAME_NOT_FOUND"));
    let e = with_status(ev(Kind::File, Op::Open, Some(r"C:\x")), "0xc0001234", None);
    assert!(pretty_line(&e, &Style::default()).ends_with("0xc0001234"));
    let ok = with_status(
        ev(Kind::File, Op::Open, Some(r"C:\x")),
        SUCCESS,
        Some("SUCCESS"),
    );
    assert!(
        pretty_line(&ok, &Style::default()).ends_with(r"C:\x"),
        "success adds no marker"
    );
    let mut pending = ev(Kind::File, Op::Open, Some(r"C:\x"));
    pending.detail.insert("status".into(), Value::Null);
    assert!(pretty_line(&pending, &Style::default()).ends_with("no status"));
}

#[test]
fn unresolved_and_missing_fields_do_not_panic() {
    let mut e = ev(Kind::Registry, Op::SetValue, None);
    e.process = None;
    assert!(pretty_line(&e, &Style::default()).contains(" ? "));
    e.unresolved = true;
    e.detail
        .insert("relative_name".into(), json!(r"Software\X"));
    assert!(pretty_line(&e, &Style::default()).contains(r"(unresolved) …\Software\X"));
    e.detail.clear();
    assert!(pretty_line(&e, &Style::default()).contains("(unresolved)"));
}

#[test]
fn colors_are_ansi_and_strip_back_to_the_plain_line() {
    let e = with_status(
        ev(Kind::File, Op::Open, Some(r"C:\nope")),
        "0xc0000034",
        Some("OBJECT_NAME_NOT_FOUND"),
    );
    let colored = pretty_line(
        &e,
        &Style {
            color: true,
            ..Style::default()
        },
    );
    let flat = pretty_line(&e, &Style::default());
    assert!(colored.contains('\u{1b}'), "{colored:?}");
    assert_eq!(plain(&colored), flat, "color must not change the text");
    assert!(!flat.contains('\u{1b}'));
    // Each kind has its own color.
    let codes: std::collections::HashSet<String> =
        [Kind::Process, Kind::Image, Kind::File, Kind::Registry]
            .into_iter()
            .map(|k| {
                let l = pretty_line(
                    &ev(k, Op::Start, Some("p")),
                    &Style {
                        color: true,
                        ..Style::default()
                    },
                );
                l.split('\u{1b}')
                    .find(|p| p.contains(k.as_str()))
                    .unwrap_or("")
                    .to_owned()
            })
            .collect();
    assert_eq!(codes.len(), 4, "{codes:?}");
}

#[test]
fn long_paths_are_shortened_in_the_middle_to_the_width() {
    let long =
        r"C:\Users\someone\AppData\Local\Some\Deeply\Nested\Folder\With\A\Very\Long\Name\file.txt";
    let width = 100;
    let l = pretty_line(
        &ev(Kind::File, Op::Write, Some(long)),
        &Style {
            width: Some(width),
            ..Style::default()
        },
    );
    assert!(
        l.chars().count() <= width,
        "{} > {width}: {l}",
        l.chars().count()
    );
    assert!(
        l.contains('…') && l.contains(r"C:\Users") && l.ends_with("file.txt"),
        "{l}"
    );
    let wide = pretty_line(
        &ev(Kind::File, Op::Write, Some(long)),
        &Style {
            width: Some(400),
            ..Style::default()
        },
    );
    assert!(
        wide.ends_with(long) && !wide.contains('…'),
        "a wide terminal shows the whole path"
    );
}

#[test]
fn ellipsize_middle_is_char_safe() {
    assert_eq!(ellipsize_middle("abcdef", 6), "abcdef");
    assert_eq!(ellipsize_middle("abcdefgh", 5), "ab…gh");
    assert_eq!(ellipsize_middle("ab", 1), "…");
    assert_eq!(ellipsize_middle("abc", 0), "");
    let s = ellipsize_middle("日本語のパス名がとても長い", 7);
    assert_eq!(s.chars().count(), 7);
    assert!(s.contains('…'));
    assert_eq!(ellipsize_middle("🙂🙂🙂🙂🙂🙂", 4).chars().count(), 4);
}

#[test]
fn non_ascii_paths_survive_pretty_rendering() {
    let l = pretty_line(
        &ev(Kind::File, Op::Open, Some(r"C:\Temp\încercare-ș.txt")),
        &Style::default(),
    );
    assert!(l.ends_with(r"C:\Temp\încercare-ș.txt"), "{l}");
}

#[test]
fn successful_open_key_is_hidden_in_pretty_mode_unless_all() {
    let ok = with_status(
        ev(Kind::Registry, Op::OpenKey, Some(r"HKLM\SOFTWARE")),
        SUCCESS,
        Some("SUCCESS"),
    );
    let failed = with_status(
        ev(Kind::Registry, Op::OpenKey, Some(r"HKLM\Nope")),
        "0xc0000034",
        Some("OBJECT_NAME_NOT_FOUND"),
    );
    let other = with_status(
        ev(Kind::Registry, Op::SetValue, Some(r"HKLM\X")),
        SUCCESS,
        None,
    );
    let file_open = with_status(ev(Kind::File, Op::Open, Some(r"C:\x")), SUCCESS, None);
    assert!(hidden_by_default(&ok));
    assert!(
        !hidden_by_default(&failed) && !hidden_by_default(&other) && !hidden_by_default(&file_open)
    );

    let run = |all: bool| {
        let mut buf = Vec::new();
        let hidden;
        {
            let mut s = StdoutSink::new(
                &mut buf,
                Format::Pretty,
                Style {
                    all,
                    ..Style::default()
                },
                false,
            );
            for e in [&ok, &failed, &other, &file_open] {
                s.emit(Output::Event(e.clone()));
            }
            s.idle();
            hidden = s.hidden_counter().load(Ordering::Relaxed);
        }
        (String::from_utf8(buf).unwrap().lines().count(), hidden)
    };
    assert_eq!(
        run(false),
        (3, 1),
        "default: the successful OpenKey is hidden and counted"
    );
    assert_eq!(run(true), (4, 0), "--all shows everything");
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
    let mut s = StdoutSink::new(Closed, Format::Pretty, Style::default(), false);
    s.emit(Output::Event(ev(Kind::Process, Op::Start, Some("p"))));
    s.idle();
    assert!(s.broken);
    assert!(console::shutdown_requested());
}

#[test]
fn only_a_broken_pipe_is_a_clean_stop_other_write_errors_fail_the_run() {
    struct Fails(io::ErrorKind);
    impl Write for Fails {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(self.0.into())
        }
    }
    for (kind, expect_failed) in [
        (io::ErrorKind::BrokenPipe, false),
        (io::ErrorKind::StorageFull, true),
        (io::ErrorKind::PermissionDenied, true),
    ] {
        let mut s = StdoutSink::new(Fails(kind), Format::Json, Style::default(), false);
        let failed = s.failed_flag();
        s.emit(Output::Event(ev(Kind::Process, Op::Start, Some("p"))));
        s.idle();
        assert!(s.broken, "{kind:?}");
        assert_eq!(failed.load(Ordering::Relaxed), expect_failed, "{kind:?}");
    }
}

#[test]
fn a_long_process_name_is_shortened_and_keeps_the_columns_aligned() {
    let mut long = ev(Kind::File, Op::Open, Some("X"));
    long.process = Some("a-very-long-process-name-that-overflows-the-column.exe".into());
    let a = pretty_line(&long, &Style::default());
    let b = pretty_line(&ev(Kind::File, Op::Open, Some("X")), &Style::default());
    let col = |s: &str| s.chars().position(|c| c == 'X');
    assert_eq!(col(&a), col(&b), "{a}\n{b}");
    assert!(a.contains('…'));
}

fn run_key_write() -> Event {
    let mut e = ev(
        Kind::Registry,
        Op::SetValue,
        Some(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"),
    );
    e.detail.insert("value".into(), json!("SpyglassTest"));
    e
}

#[test]
fn alerts_are_json_lines_next_to_the_events_and_alerts_only_drops_the_events() {
    for (only, lines) in [(false, 3), (true, 2)] {
        let mut buf = Vec::new();
        {
            let mut s = json_sink(&mut buf).with_alerts(Some(only));
            s.emit(Output::Event(run_key_write()));
            s.idle();
        }
        let text = String::from_utf8(buf).unwrap();
        assert_eq!(text.lines().count(), lines, "{text}");
        let alert: Value = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|v| v["kind"] == "alert")
            .expect("an alert line");
        assert_eq!(alert["rule"], "persistence-run-key");
        assert_eq!(alert["attack"], "T1547.001");
    }
}

#[test]
fn without_the_flag_no_alert_lines_appear() {
    let mut buf = Vec::new();
    {
        let mut s = json_sink(&mut buf);
        s.emit(Output::Event(run_key_write()));
        s.idle();
    }
    assert!(!String::from_utf8(buf).unwrap().contains("\"alert\""));
}
