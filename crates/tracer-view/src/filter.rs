//! Live view filters. A [`ViewFilter`] is cheap to evaluate per event (no allocation) and is the
//! only thing the renderers edit: toggles from hotkeys plus a one-line query.
//!
//! Query syntax (space separated, all terms must match, except that several `p:` terms are
//! alternatives): `p:NAME` process name substring or exact PID, `path:TEXT` (or a bare word) path substring,
//! `k:file|reg|proc|image|net` kind, `op:Write` operation, `!fail` failures only. `a|b` inside a value means
//! either (`op:write|delete`), a leading `-` excludes (`-path:temp`), double quotes group words.
//! Matching is ASCII case-insensitive.

use crate::packed::EventView;
use crate::style::is_ok_open_key;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use tracer_engine::model::Kind;

/// Hashes an interned string's address (already unique) with one multiplication.
#[derive(Default)]
pub struct PtrHasher(u64);

impl Hasher for PtrHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 << 8 | u64::from(*b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    fn write_u32(&mut self, n: u32) {
        let h = u64::from(n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 29);
    }
    fn write_usize(&mut self, n: usize) {
        // Allocations are 16-byte aligned: drop the always-zero low bits, then mix.
        let h = ((n as u64) >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 29);
    }
}

pub type PtrMap<V> = HashMap<usize, V, BuildHasherDefault<PtrHasher>>;
pub type PidMap<V> = HashMap<u32, V, BuildHasherDefault<PtrHasher>>;

/// Per-evaluation cache of string matches, keyed by the address of an interned string. The caller
/// must keep every string it asks about alive while the memo is in use (a filter rebuild holds the
/// chunks, which hold the `Arc<str>`s) and must not reuse a memo across filters.
#[derive(Default)]
pub struct Memo {
    procs: PtrMap<u64>,
    paths: PtrMap<bool>,
}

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
    /// `procs[i]` parsed as a PID, when it is one.
    proc_pids: Vec<Option<u32>>,
    paths: Vec<String>,
    ops: Vec<String>,
    query_kinds: Option<KindSet>,
    query_failures: bool,
    /// Kinds toggled with the 1-4 keys.
    pub kinds: KindSet,
    pub failures_only: bool,
    /// Successful registry `OpenKey` is hidden by default (as in pretty mode).
    pub show_ok_open_key: bool,
    /// Paging I/O (the memory manager's reads and writes of pages) is shown. On by default so the
    /// terminal view is unchanged; the window turns it off.
    pub show_paging: bool,
    /// Hide every row whose path could not be resolved (a file or key opened before the trace).
    pub hide_unresolved: bool,
    /// Include / exclude / highlight rules and the time range (the chips of the window).
    pub rules: crate::rules::RuleSet,
    /// The `-term` parts of the query, each as a filter of its own: a row matching one is hidden.
    not: Vec<ViewFilter>,
}

impl Default for ViewFilter {
    fn default() -> Self {
        ViewFilter {
            text: String::new(),
            procs: Vec::new(),
            proc_pids: Vec::new(),
            paths: Vec::new(),
            ops: Vec::new(),
            query_kinds: None,
            query_failures: false,
            kinds: KindSet::ALL,
            failures_only: false,
            show_ok_open_key: false,
            show_paging: true,
            hide_unresolved: false,
            rules: Default::default(),
            not: Vec::new(),
        }
    }
}

fn kind_from_word(w: &str) -> Option<Kind> {
    match w {
        "proc" | "process" => Some(Kind::Process),
        "image" | "img" | "dll" => Some(Kind::Image),
        "file" => Some(Kind::File),
        "reg" | "registry" => Some(Kind::Registry),
        "net" | "network" => Some(Kind::Network),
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

/// Splits a query into terms at whitespace; double quotes group words, so `p:"My App.exe"` and
/// `"Program Files"` stay one term. The quote characters themselves are dropped.
fn terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any && !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The `a|b` alternatives of a value (empty ones are dropped: `a|` must not match everything).
fn alternatives(v: &str) -> impl Iterator<Item = &str> {
    v.split('|').filter(|a| !a.is_empty())
}

const OP_WORDS: &str = "start stop load unload create open read write delete rename link createkey \
                        openkey deletekey setvalue deletevalue connect accept send recv";

/// Rejects what `set_query` would silently ignore or read as a path: the command line must not run a
/// capture with a filter that means something else than what was typed.
pub fn check_query(text: &str) -> Result<(), String> {
    if text.matches('"').count() % 2 == 1 {
        return Err("unbalanced quote".to_owned());
    }
    for term in terms(text) {
        let lower = term.to_ascii_lowercase();
        let t = lower.strip_prefix('-').unwrap_or(&lower);
        if t.is_empty() {
            return Err("a lone '-' excludes nothing".to_owned());
        }
        if alternatives(t).next().is_none() {
            return Err("'|' goes inside a value, without spaces: op:write|delete".to_owned());
        }
        let Some((key, value)) = t.split_once(':') else {
            continue;
        };
        // `C:\x` and `p:\games` are paths on a drive, not terms.
        if key.len() < 2 && key != "p" && key != "k" || value.starts_with(['\\', '/']) {
            continue;
        }
        if !matches!(key, "p" | "path" | "op" | "k") {
            // `host.example.com:443` is what a network path looks like, not a mistyped term.
            if !key.bytes().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            return Err(format!(
                "unknown term '{key}:' (use p:, path:, op: or k:; to search for this text, path:{t})"
            ));
        }
        if alternatives(value).next().is_none() {
            return Err(format!("'{key}:' needs a value"));
        }
        for v in alternatives(value) {
            if key == "k" && kind_from_word(v).is_none() {
                return Err(format!("unknown kind '{v}' (file, reg, proc, image, net)"));
            }
            if key == "op" && !OP_WORDS.split_whitespace().any(|o| o == v) {
                return Err(format!("unknown operation '{v}'"));
            }
        }
    }
    Ok(())
}

/// Writes `name` as a `p:` term, quoted when it contains whitespace.
pub fn proc_term(name: &str) -> String {
    if name.contains(char::is_whitespace) {
        format!("p:\"{name}\"")
    } else {
        format!("p:{name}")
    }
}

impl ViewFilter {
    /// Replaces the query text and re-parses it. Unknown `k:` words are ignored.
    pub fn set_query(&mut self, text: &str) {
        self.text = text.to_owned();
        self.procs.clear();
        self.proc_pids.clear();
        self.paths.clear();
        self.ops.clear();
        self.query_kinds = None;
        self.query_failures = false;
        self.not.clear();
        for term in terms(text) {
            let lower = term.to_ascii_lowercase();
            if let Some(excluded) = lower.strip_prefix('-') {
                if !excluded.is_empty() {
                    let mut f = ViewFilter {
                        show_ok_open_key: true,
                        ..ViewFilter::default()
                    };
                    f.set_query(&format!("\"{excluded}\""));
                    // `-p:` half typed, or `-k:bogus`, narrows nothing: it would hide every row.
                    let empty = f.procs.is_empty()
                        && f.paths.is_empty()
                        && f.ops.is_empty()
                        && f.query_kinds.is_none()
                        && !f.query_failures;
                    if !empty {
                        self.not.push(f);
                    }
                }
            } else if lower == "!fail" || lower == "!failed" {
                self.query_failures = true;
            } else if let Some(v) = lower
                .strip_prefix("p:")
                .filter(|v| !v.starts_with(['\\', '/']))
            {
                // `p:\games` is a path on drive P:, not a process term.
                for v in alternatives(v) {
                    self.proc_pids.push(v.parse::<u32>().ok());
                    self.procs.push(v.to_owned());
                }
            } else if let Some(v) = lower.strip_prefix("op:") {
                if !v.is_empty() {
                    self.ops.push(v.to_owned());
                }
            } else if let Some(v) = lower.strip_prefix("k:") {
                for k in alternatives(v).filter_map(kind_from_word) {
                    let set = self.query_kinds.get_or_insert(KindSet(0));
                    *set = KindSet(set.0 | KindSet::bit(k));
                }
            } else if let Some(v) = lower.strip_prefix("path:") {
                if !v.is_empty() {
                    self.paths.push(v.to_owned());
                }
            } else if alternatives(&lower).next().is_some() {
                self.paths.push(lower);
            }
        }
    }

    /// Convenience for one-off checks and tests (no memo).
    pub fn matches<E: EventView>(&self, e: &E) -> bool {
        self.matches_with(e, None)
    }

    /// Bit i set when the process name contains the i-th process term.
    fn name_mask(&self, name: Option<&str>) -> u64 {
        let Some(n) = name else { return 0 };
        self.procs.iter().enumerate().fold(
            0,
            |m, (i, p)| if contains_ci(n, p) { m | 1 << i } else { m },
        )
    }

    fn all_in_path(&self, path: Option<&str>) -> bool {
        match path {
            Some(x) => self
                .paths
                .iter()
                .all(|p| alternatives(p).any(|a| contains_ci(x, a))),
            None => false,
        }
    }

    /// The matching rule. `memo`, when given, caches string tests per interned string, so a rebuild over a million
    /// events tests each distinct path once, not once per event.
    pub fn matches_with<E: EventView>(&self, e: &E, mut memo: Option<&mut Memo>) -> bool {
        if !self.kinds.contains(e.kind()) {
            return false;
        }
        if let Some(q) = self.query_kinds
            && !q.contains(e.kind())
        {
            return false;
        }
        if (self.failures_only || self.query_failures) && !e.failed() {
            return false;
        }
        if !self.show_ok_open_key && is_ok_open_key(e) {
            return false;
        }
        if !self.show_paging && e.paging() {
            return false;
        }
        if self.hide_unresolved && e.unresolved() {
            return false;
        }
        if !self.rules.is_empty() && !self.rules.passes(e) {
            return false;
        }
        // Without the memo: it belongs to this filter's own path terms.
        if self.not.iter().any(|f| f.matches(e)) {
            return false;
        }
        if !self.procs.is_empty() {
            let mask = match (e.process_key(), memo.as_deref_mut()) {
                (Some(k), Some(m)) if self.procs.len() <= 64 => *m
                    .procs
                    .entry(k)
                    .or_insert_with(|| self.name_mask(e.process())),
                _ => self.name_mask(e.process()),
            };
            // Several `p:` terms are alternatives (the targets of the window): any one may match.
            if mask == 0 && !self.proc_pids.contains(&Some(e.pid())) {
                return false;
            }
        }
        for o in &self.ops {
            if !alternatives(o).any(|a| e.op().as_str().eq_ignore_ascii_case(a)) {
                return false;
            }
        }
        if !self.paths.is_empty() {
            match e.old_path() {
                // Renames and links: each term may match either path.
                Some(old) => {
                    for p in &self.paths {
                        if !alternatives(p).any(|a| {
                            e.path().is_some_and(|x| contains_ci(x, a)) || contains_ci(old, a)
                        }) {
                            return false;
                        }
                    }
                }
                None => {
                    let ok = match (e.path_key(), memo) {
                        (Some(k), Some(m)) => *m
                            .paths
                            .entry(k)
                            .or_insert_with(|| self.all_in_path(e.path())),
                        _ => self.all_in_path(e.path()),
                    };
                    if !ok {
                        return false;
                    }
                }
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
    fn a_minus_excludes_and_a_pipe_means_either() {
        let mut e = ev(Kind::File, Op::Write, r"C:\Temp\a.log", None);
        e.process = Some("chrome.exe".into());
        let q = |text: &str| {
            let mut f = ViewFilter::default();
            f.set_query(text);
            f.matches(&e)
        };
        assert!(q("op:read|write k:reg|file p:chrome|edge"));
        assert!(q(r"path:docs|temp -p:edge -op:delete"));
        assert!(!q("-path:temp"));
        assert!(!q("op:write -p:chrome"));
        assert!(!q("op:read|delete"));
        assert!(!q("path:docs|"));
    }

    #[test]
    fn network_rows_obey_kind_terms_and_empty_exclusions_hide_nothing() {
        let e = ev(Kind::Network, Op::Send, "host.example.com:443", None);
        let q = |text: &str| {
            let mut f = ViewFilter::default();
            f.set_query(text);
            f.matches(&e)
        };
        assert!(!q("k:file"));
        assert!(q("-k:file k:net"));
        assert!(q("-p: -k:bogus -op: -path:"));
        assert_eq!(check_query("host.example.com:443"), Ok(()));
    }

    #[test]
    fn the_command_line_check_rejects_what_would_be_silently_ignored() {
        for good in [
            "",
            "op:write -k:reg !fail",
            r"C:\Temp p:\games",
            "\"Program Files\"",
        ] {
            assert_eq!(check_query(good), Ok(()), "{good}");
        }
        for bad in [
            "proc:x",
            "op:wrote",
            "k:disk",
            "path:",
            "\"open",
            "-",
            "op:write | delete",
        ] {
            assert!(check_query(bad).is_err(), "{bad}");
        }
    }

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
    fn quoted_terms_keep_spaces_and_targets_with_spaces_round_trip() {
        assert_eq!(
            terms(r#"p:"My App.exe" "Program Files" x"#),
            vec!["p:My App.exe", "Program Files", "x"]
        );
        let mut f = ViewFilter::default();
        f.set_query(&format!(
            "{} {}",
            proc_term("My App.exe"),
            proc_term("a.exe")
        ));
        assert_eq!(f.procs, vec!["my app.exe", "a.exe"]);
        assert!(f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)), "a.exe");
        assert_eq!(proc_term("x.exe"), "p:x.exe");
    }

    #[test]
    fn several_process_terms_are_alternatives() {
        let mut f = ViewFilter::default();
        f.set_query("p:a.exe p:b.exe");
        assert!(f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)), "a.exe");
        f.set_query("p:b.exe p:1");
        assert!(
            f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)),
            "pid 1 is the other alternative"
        );
        f.set_query("p:b.exe p:2 k:reg");
        assert!(
            !f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)),
            "no alternative matches"
        );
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
    fn paging_io_is_hidden_when_asked() {
        let mut paging = ev(Kind::File, Op::Write, "C:\\a", None);
        paging
            .detail
            .insert("paging".into(), serde_json::json!(true));
        let plain = ev(Kind::File, Op::Write, "C:\\a", None);
        let mut f = ViewFilter::default();
        assert!(f.matches(&paging), "shown by default");
        f.show_paging = false;
        assert!(!f.matches(&paging) && f.matches(&plain));
    }

    #[test]
    fn unresolved_rows_can_be_hidden() {
        let mut u = ev(Kind::File, Op::Write, "C:\\a", None);
        u.unresolved = true;
        u.path = None;
        let known = ev(Kind::File, Op::Write, "C:\\a", None);
        let mut f = ViewFilter::default();
        assert!(f.matches(&u) && f.matches(&known), "shown by default");
        f.hide_unresolved = true;
        assert!(!f.matches(&u) && f.matches(&known));
    }

    #[test]
    fn kind_toggles_apply() {
        let mut f = ViewFilter::default();
        f.kinds.toggle(Kind::File);
        assert!(!f.matches(&ev(Kind::File, Op::Read, "C:\\a", None)));
        assert!(f.matches(&ev(Kind::Process, Op::Start, "C:\\a", None)));
    }
}
