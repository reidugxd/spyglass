//! Styling decisions as data: renderers map a [`Tint`] to their own colour type.

use tracer_engine::model::{Event, Kind, Op};

const SUCCESS: &str = "0x00000000";

/// A named colour. The terminal maps it to ANSI colours, the GUI to RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Magenta,
    Blue,
    Green,
    Yellow,
    Cyan,
    Red,
    Gray,
}

/// How a row is emphasised, independent of its kind colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Normal,
    /// The operation reported a failing status (or a create that never completed).
    Failure,
    /// The path could not be resolved (dimmed: the data is honest, not guessed).
    Unresolved,
}

pub fn kind_tint(k: Kind) -> Tint {
    match k {
        Kind::Process => Tint::Magenta,
        Kind::Image => Tint::Blue,
        Kind::File => Tint::Green,
        Kind::Registry => Tint::Yellow,
        Kind::Network => Tint::Cyan,
    }
}

/// Short fixed-width-friendly kind label.
pub fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Process => "proc",
        Kind::Image => "image",
        Kind::File => "file",
        Kind::Registry => "reg",
        Kind::Network => "net",
    }
}

/// `true` when the event carries no status or a successful one.
pub fn succeeded(e: &Event) -> bool {
    failure_label(e).is_none()
}

/// Failure text for the result column (`OBJECT_NAME_NOT_FOUND`, `0xc0000123`, `no status`).
pub fn failure_label(e: &Event) -> Option<String> {
    let status = e.detail.get("status")?;
    match status.as_str() {
        None => Some("no status".to_owned()),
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

/// Successful registry `OpenKey`: the noisiest event, hidden unless asked for.
pub fn is_ok_open_key(e: &Event) -> bool {
    e.kind == Kind::Registry && e.op == Op::OpenKey && succeeded(e)
}

pub fn severity(e: &Event) -> Severity {
    if failure_label(e).is_some() {
        Severity::Failure
    } else if e.unresolved {
        Severity::Unresolved
    } else {
        Severity::Normal
    }
}

/// Shortens `s` to at most `max` characters, replacing the middle with an ellipsis (keeps the
/// drive/root and the file name).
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

/// `HH:MM:SS.mmm` (UTC, like the JSON `ts`) from FILETIME ticks.
pub fn time_of_day(filetime: i64) -> String {
    const TICKS_PER_SEC: i64 = 10_000_000;
    const UNIX_EPOCH_SECS: i64 = 11_644_473_600;
    let unix = filetime.div_euclid(TICKS_PER_SEC) - UNIX_EPOCH_SECS;
    let ms = filetime.rem_euclid(TICKS_PER_SEC) / 10_000;
    let day = unix.rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        day / 3600,
        (day / 60) % 60,
        day % 60,
        ms
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Map, json};

    pub(crate) fn ev(kind: Kind, op: Op, path: &str, status: Option<&str>) -> Event {
        let mut detail = Map::new();
        if let Some(s) = status {
            detail.insert("status".into(), json!(s));
        }
        Event {
            ts: 116_444_736_000_000_000,
            pid: 1,
            tid: 1,
            process: Some("a.exe".into()),
            kind,
            op,
            path: Some(path.into()),
            detail,
            unresolved: false,
        }
    }

    #[test]
    fn failures_are_detected_from_the_status() {
        let ok = ev(Kind::File, Op::Open, "C:\\a", Some(SUCCESS));
        let bad = ev(Kind::File, Op::Open, "C:\\a", Some("0xc0000034"));
        assert!(succeeded(&ok) && failure_label(&ok).is_none());
        assert_eq!(severity(&bad), Severity::Failure);
        assert_eq!(failure_label(&bad).as_deref(), Some("0xc0000034"));
    }

    #[test]
    fn a_null_status_is_a_failure_for_every_consumer() {
        let mut e = ev(Kind::File, Op::Create, "C:\\a", None);
        e.detail.insert("status".into(), json!(null));
        assert!(!succeeded(&e));
        assert_eq!(severity(&e), Severity::Failure);
    }

    #[test]
    fn only_successful_open_key_is_noise() {
        assert!(is_ok_open_key(&ev(
            Kind::Registry,
            Op::OpenKey,
            "HKLM\\x",
            Some(SUCCESS)
        )));
        assert!(!is_ok_open_key(&ev(
            Kind::Registry,
            Op::OpenKey,
            "HKLM\\x",
            Some("0xc0000034")
        )));
        assert!(!is_ok_open_key(&ev(Kind::File, Op::Open, "C:\\a", None)));
    }

    #[test]
    fn ellipsis_keeps_both_ends() {
        assert_eq!(ellipsize_middle("abcdefghij", 6), "abc…ij");
        assert_eq!(ellipsize_middle("abc", 6), "abc");
    }

    #[test]
    fn time_of_day_is_utc_with_milliseconds() {
        // 1970-01-01T01:02:03.456Z
        let ft = 116_444_736_000_000_000 + (3600 + 120 + 3) * 10_000_000 + 456 * 10_000;
        assert_eq!(time_of_day(ft), "01:02:03.456");
    }
}
