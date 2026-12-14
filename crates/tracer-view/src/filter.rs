//! Live view filters. A [`ViewFilter`] is cheap to evaluate per event (no allocation) and is the
//! only thing the renderers edit: toggles from hotkeys plus a one-line query.
//!
//! Query syntax (space separated, all terms must match): `p:NAME` process name substring or exact
//! PID, `path:TEXT` (or a bare word) path substring, `k:file|reg|proc|image` kind, `op:Write`
//! operation, `!fail` failures only. Matching is ASCII case-insensitive.

use crate::style::{is_ok_open_key, succeeded};
use tracer_engine::model::{Event, Kind};

/// Which kinds are shown. `Network` is not produced yet and is always allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindSet(u8);

impl KindSet {
    pub const ALL: KindSet = KindSet(0b1_1111);

    fn bit(k: Kind) -> u8 {
        match k {
            Kind::Process => 1,
            Kind::Image => 2,
            Kind::File => 4,
            Kind::Registry => 8,
            Kind::Network => 16,
        }
    }
    pub fn contains(self, k: Kind) -> bool {
        self.0 & Self::bit(k) != 0
    }
    pub fn toggle(&mut self, k: Kind) {
        self.0 ^= Self::bit(k);
    }
    pub fn only(kinds: &[Kind]) -> Self {
        KindSet(kinds.iter().fold(0, |m, k| m | Self::bit(*k)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewFilter {
    /// The text typed in the filter box (kept so the box can be re-edited).
    pub text: String,
    procs: Vec<String>,
    paths: Vec<String>,
    ops: Vec<String>,
    query_kinds: Option<KindSet>,
    query_failures: bool,
    /// Kinds toggled with the 1-4 keys.
    pub kinds: KindSet,
    pub failures_only: bool,
    /// Successful registry `OpenKey` is hidden by default (as in pretty mode).
    pub show_ok_open_key: bool,
}

impl Default for ViewFilter {
    fn default() -> Self {
        ViewFilter {
            text: String::new(),
            procs: Vec::new(),
            paths: Vec::new(),
            ops: Vec::new(),
            query_kinds: None,
            query_failures: false,
            kinds: KindSet::ALL,
            failures_only: false,
            show_ok_open_key: false,
        }
    }
}

fn kind_from_word(w: &str) -> Option<Kind> {
    match w {
        "proc" | "process" => Some(Kind::Process),
        "image" | "img" | "dll" => Some(Kind::Image),
        "file" => Some(Kind::File),
        "reg" | "registry" => Some(Kind::Registry),
        _ => None,
    }
}

/// ASCII case-insensitive substring test without allocating. `needle` is already lowercase.
fn contains_ci(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return true;
    }
    n.len() <= h.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

impl ViewFilter {
    /// Replaces the query text and re-parses it. Unknown `k:` words are ignored.
    pub fn set_query(&mut self, text: &str) {
        self.text = text.to_owned();
        self.procs.clear();
        self.paths.clear();
        self.ops.clear();
        self.query_kinds = None;
        self.query_failures = false;
        for term in text.split_whitespace() {
            let lower = term.to_ascii_lowercase();
            if lower == "!fail" || lower == "!failed" {
                self.query_failures = true;
            } else if let Some(v) = lower
                .strip_prefix("p:")
                .filter(|v| !v.starts_with(['\\', '/']))
            {
                // `p:\games` is a path on drive P:, not a process term.
                if !v.is_empty() {
                    self.procs.push(v.to_owned());
                }
            } else if let Some(v) = lower.strip_prefix("op:") {
                if !v.is_empty() {
                    self.ops.push(v.to_owned());
                }
            } else if let Some(v) = lower.strip_prefix("k:") {
                if let Some(k) = kind_from_word(v) {
                    let set = self.query_kinds.get_or_insert(KindSet(0));
                    *set = KindSet(set.0 | KindSet::bit(k));
                }
            } else if let Some(v) = lower.strip_prefix("path:") {
                if !v.is_empty() {
                    self.paths.push(v.to_owned());
                }
            } else {
                self.paths.push(lower);
            }
        }
    }

    pub fn matches(&self, e: &Event) -> bool {
        if !self.kinds.contains(e.kind) {
            return false;
        }
        if let Some(q) = self.query_kinds
            && !q.contains(e.kind)
        {
            return false;
        }
        if (self.failures_only || self.query_failures) && succeeded(e) {
            return false;
        }
        if !self.show_ok_open_key && is_ok_open_key(e) {
            return false;
        }
        for p in &self.procs {
            let by_pid = p.parse::<u32>().is_ok_and(|pid| pid == e.pid);
            let by_name = e.process.as_deref().is_some_and(|n| contains_ci(n, p));
            if !(by_pid || by_name) {
                return false;
            }
        }
        for o in &self.ops {
            if !e.op.as_str().eq_ignore_ascii_case(o) {
                return false;
            }
        }
        for p in &self.paths {
            let in_path = e.path.as_deref().is_some_and(|x| contains_ci(x, p));
            let in_old = e
                .detail
                .get("old_path")
                .and_then(|v| v.as_str())
                .is_some_and(|x| contains_ci(x, p));
            if !(in_path || in_old) {
                return false;
            }
        }
        true
    }

    /// `true` when nothing narrows the view (apart from the default OpenKey hiding).
    pub fn is_default(&self) -> bool {
        *self == ViewFilter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tests::ev;
    use tracer_engine::model::Op;

    #[test]
    fn bare_words_match_the_path_case_insensitively() {
        let mut f = ViewFilter::default();
        f.set_query("appdata");
        assert!(f.matches(&ev(Kind::File, Op::Open, "C:\\Users\\x\\AppData\\a", None)));
        assert!(!f.matches(&ev(Kind::File, Op::Open, "C:\\Windows\\a", None)));
    }

    #[test]
    fn terms_are_anded_and_pid_or_name_selects_a_process() {
        let mut f = ViewFilter::default();
        f.set_query("p:A.EXE op:write k:file");
        assert!(f.matches(&ev(Kind::File, Op::Write, "C:\\a", None)));
        assert!(!f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)));
        assert!(!f.matches(&ev(Kind::Registry, Op::Write, "HKLM\\a", None)));
        f.set_query("p:1");
        assert!(f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)), "pid 1");
        f.set_query("p:2");
        assert!(!f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)));
    }

    #[test]
    fn failures_only_and_the_fail_term_agree() {
        let bad = ev(Kind::File, Op::Open, "C:\\a", Some("0xc0000034"));
        let ok = ev(Kind::File, Op::Open, "C:\\a", Some("0x00000000"));
        let f = ViewFilter {
            failures_only: true,
            ..ViewFilter::default()
        };
        assert!(f.matches(&bad) && !f.matches(&ok));
        let mut g = ViewFilter::default();
        g.set_query("!fail");
        assert!(g.matches(&bad) && !g.matches(&ok));
    }

    #[test]
    fn a_drive_letter_path_is_not_a_process_term() {
        let mut f = ViewFilter::default();
        f.set_query("P:\\games");
        assert!(f.matches(&ev(Kind::File, Op::Open, "P:\\Games\\x", None)));
        assert!(!f.matches(&ev(Kind::File, Op::Open, "C:\\a", None)));
    }

    #[test]
    fn ok_open_key_is_hidden_until_enabled() {
        let k = ev(Kind::Registry, Op::OpenKey, "HKLM\\a", Some("0x00000000"));
        let mut f = ViewFilter::default();
        assert!(!f.matches(&k));
        f.show_ok_open_key = true;
        assert!(f.matches(&k));
    }

    #[test]
    fn kind_toggles_apply() {
        let mut f = ViewFilter::default();
        f.kinds.toggle(Kind::File);
        assert!(!f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)));
        assert!(f.matches(&ev(Kind::Process, Op::Start, "C:\\a", None)));
    }
}
