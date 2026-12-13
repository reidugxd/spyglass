//! Process filter (`--proc`), applied as early as the engine can: right after normalization,
//! before anything is formatted or written.

#[derive(Debug, Clone, Default)]
pub struct ProcFilter {
    names: Vec<String>,
    pids: Vec<u32>,
}

impl ProcFilter {
    /// Each spec is a PID (all digits) or a case-insensitive process name.
    pub fn new<S: AsRef<str>>(specs: &[S]) -> Self {
        let mut f = Self::default();
        for s in specs {
            let s = s.as_ref().trim();
            match s.parse::<u32>() {
                Ok(pid) => f.pids.push(pid),
                Err(_) if !s.is_empty() => f.names.push(s.to_lowercase()),
                Err(_) => {}
            }
        }
        f
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.pids.is_empty()
    }

    pub fn matches(&self, pid: u32, name: Option<&str>) -> bool {
        if self.is_empty() {
            return true;
        }
        self.pids.contains(&pid)
            || name.is_some_and(|n| {
                let n = n.to_lowercase();
                self.names.contains(&n)
            })
    }
}

// ---------------------------------------------------------------- scope (tracking, children)

use crate::model::Event;
use crate::state::process::{GRACE, ProcInfo, ProcessTable};
use std::collections::HashMap;
use std::time::Instant;

/// What `-p` / `--children` selects, as a set of live PIDs.
///
/// A process is tracked when it matches `-p` (by PID or name) or, with `--children`, when its
/// parent is tracked. The set is maintained from the Kernel-Process events and the startup
/// snapshot, and it is what lets the worker skip TDH decoding for everybody else ("process
/// filter before decoding", CLAUDE.md 5.8).
#[derive(Debug, Default)]
pub struct ProcessScope {
    filter: ProcFilter,
    children: bool,
    /// pid -> when it exited (kept for the grace period so late events still match).
    tracked: HashMap<u32, Option<Instant>>,
}

/// Verdict of the early (pre-decode) check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Early {
    /// Decode it.
    Keep,
    /// Known process that is not selected: skip decoding.
    Skip,
}

impl ProcessScope {
    pub fn new(filter: ProcFilter, children: bool) -> Self {
        Self {
            filter,
            children,
            tracked: HashMap::new(),
        }
    }

    /// No `-p` given: everything is selected.
    pub fn selects_all(&self) -> bool {
        self.filter.is_empty()
    }

    pub fn tracked_len(&self) -> usize {
        self.tracked.len()
    }

    /// Learns from the startup snapshot: selects matching processes, then (with `--children`)
    /// their descendants, iterating until no new process is added.
    pub fn seed(&mut self, table: &ProcessTable) {
        if self.selects_all() {
            return;
        }
        for p in table.iter() {
            if self.filter.matches(p.pid, Some(&p.name)) {
                self.tracked.insert(p.pid, None);
            }
        }
        if self.children {
            loop {
                let before = self.tracked.len();
                for p in table.iter() {
                    if p.ppid != p.pid
                        && self.tracked.contains_key(&p.ppid)
                        && table.lookup(p.ppid).is_none_or(|parent| {
                            // A parent PID can be reused after the real parent exited: a child
                            // cannot be older than its parent.
                            parent.create_time == 0
                                || p.create_time == 0
                                || parent.create_time <= p.create_time
                        })
                    {
                        self.tracked.entry(p.pid).or_insert(None);
                    }
                }
                if self.tracked.len() == before {
                    break;
                }
            }
        }
    }

    /// A process started (or was reported by rundown): decide whether it is selected.
    pub fn on_start(&mut self, p: &ProcInfo) {
        if self.selects_all() {
            return;
        }
        let selected = self.filter.matches(p.pid, Some(&p.name))
            || (self.children && self.tracked.contains_key(&p.ppid) && p.ppid != p.pid);
        if selected {
            self.tracked.insert(p.pid, None); // also revives a reused pid
        } else {
            self.tracked.remove(&p.pid);
        }
    }

    /// A process exited; it stays selected for the grace period.
    pub fn on_stop(&mut self, pid: u32, now: Instant) {
        if let Some(slot) = self.tracked.get_mut(&pid) {
            *slot = Some(now);
        }
    }

    pub fn purge(&mut self, now: Instant) {
        self.tracked
            .retain(|_, exited| exited.is_none_or(|t| now.saturating_duration_since(t) <= GRACE));
    }

    /// Is this event's process selected? (`name` is the process name if known.)
    pub fn selects(&self, pid: u32, name: Option<&str>) -> bool {
        self.selects_all() || self.tracked.contains_key(&pid) || self.filter.matches(pid, name)
    }

    /// Pre-decode check on the header PID. An unknown PID is kept: we cannot tell, and a process
    /// that started a moment ago is in the channel behind this event.
    pub fn early(&self, pid: u32, table: &ProcessTable) -> Early {
        if self.selects_all() || self.tracked.contains_key(&pid) {
            return Early::Keep;
        }
        match table.lookup(pid) {
            None => Early::Keep,
            Some(p) if self.filter.matches(pid, Some(&p.name)) => Early::Keep,
            Some(_) => Early::Skip,
        }
    }
}

// ---------------------------------------------------------------- --path

/// `--path <SUBSTR>`: case-insensitive substring of the event's path (or of `detail.old_path`).
#[derive(Debug, Clone, Default)]
pub struct PathFilter {
    needle: Option<String>,
}

impl PathFilter {
    pub fn new(substr: Option<&str>) -> Self {
        Self {
            needle: substr.filter(|s| !s.is_empty()).map(str::to_lowercase),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.needle.is_none()
    }

    pub fn matches(&self, e: &Event) -> bool {
        let Some(n) = &self.needle else {
            return true;
        };
        let hit = |s: &str| s.to_lowercase().contains(n.as_str());
        e.path.as_deref().is_some_and(hit)
            || e.detail
                .get("old_path")
                .and_then(|v| v.as_str())
                .is_some_and(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_filter_matches_everything() {
        assert!(ProcFilter::new::<&str>(&[]).matches(1, None));
    }

    #[test]
    fn name_match_is_case_insensitive_and_exact() {
        let f = ProcFilter::new(&["Notepad.EXE"]);
        assert!(f.matches(5, Some("notepad.exe")));
        assert!(f.matches(5, Some("NOTEPAD.exe")));
        assert!(!f.matches(5, Some("notepad.exe.bak")));
        assert!(!f.matches(5, None));
    }

    #[test]
    fn pid_specs_match_by_pid() {
        let f = ProcFilter::new(&["1234", "x.exe"]);
        assert!(f.matches(1234, None));
        assert!(f.matches(1, Some("x.exe")));
        assert!(!f.matches(1235, Some("y.exe")));
    }

    // ---- scope ----

    fn info(pid: u32, ppid: u32, name: &str) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            name: name.into(),
            path: None,
            create_time: u64::from(pid),
            exited_at: None,
        }
    }

    fn table(procs: &[(u32, u32, &str)]) -> ProcessTable {
        let mut t = ProcessTable::default();
        for &(pid, ppid, name) in procs {
            t.on_start(info(pid, ppid, name));
        }
        t
    }

    #[test]
    fn empty_filter_selects_and_keeps_everything() {
        let s = ProcessScope::new(ProcFilter::default(), true);
        assert!(s.selects_all() && s.selects(5, None));
        assert_eq!(s.early(5, &ProcessTable::default()), Early::Keep);
    }

    #[test]
    fn early_skips_known_other_processes_but_keeps_unknown_ones() {
        let t = table(&[(10, 1, "notepad.exe"), (20, 1, "chrome.exe")]);
        let mut s = ProcessScope::new(ProcFilter::new(&["notepad.exe"]), false);
        s.seed(&t);
        assert_eq!(s.early(10, &t), Early::Keep);
        assert_eq!(s.early(20, &t), Early::Skip);
        assert_eq!(
            s.early(999, &t),
            Early::Keep,
            "unknown pid: cannot tell, decode it"
        );
    }

    #[test]
    fn children_are_tracked_transitively_from_the_snapshot() {
        let t = table(&[
            (1, 0, "init"),
            (10, 1, "cmd.exe"),
            (11, 10, "ping.exe"),
            (12, 11, "grand.exe"),
            (20, 1, "other.exe"),
        ]);
        let mut s = ProcessScope::new(ProcFilter::new(&["cmd.exe"]), true);
        s.seed(&t);
        assert!(s.selects(10, None) && s.selects(11, None) && s.selects(12, None));
        assert!(!s.selects(20, None) && !s.selects(1, None));
        let mut off = ProcessScope::new(ProcFilter::new(&["cmd.exe"]), false);
        off.seed(&t);
        assert!(
            off.selects(10, None) && !off.selects(11, None),
            "no --children, no descendants"
        );
    }

    #[test]
    fn a_process_older_than_its_listed_parent_is_not_a_child() {
        // pid 10 (tracked, created at 100); pid 11 lists ppid 10 but was created BEFORE it:
        // the parent PID was reused after the real parent exited.
        let mut t = ProcessTable::default();
        t.on_start(ProcInfo {
            create_time: 100,
            ..info(10, 1, "cmd.exe")
        });
        t.on_start(ProcInfo {
            create_time: 50,
            ..info(11, 10, "service.exe")
        });
        t.on_start(ProcInfo {
            create_time: 150,
            ..info(12, 10, "real_child.exe")
        });
        let mut s = ProcessScope::new(ProcFilter::new(&["cmd.exe"]), true);
        s.seed(&t);
        assert!(s.selects(12, None), "created after its parent");
        assert!(!s.selects(11, None), "older than its 'parent': stale ppid");
    }

    #[test]
    fn a_new_child_is_tracked_when_it_starts() {
        let mut t = table(&[(10, 1, "cmd.exe")]);
        let mut s = ProcessScope::new(ProcFilter::new(&["cmd.exe"]), true);
        s.seed(&t);
        let child = info(30, 10, "ping.exe");
        t.on_start(child.clone());
        s.on_start(&child);
        assert!(s.selects(30, None));
        assert_eq!(s.early(30, &t), Early::Keep);
        let stranger = info(31, 99, "x.exe");
        t.on_start(stranger.clone());
        s.on_start(&stranger);
        assert!(!s.selects(31, None));
        assert_eq!(s.early(31, &t), Early::Skip);
    }

    #[test]
    fn exited_processes_stay_selected_for_the_grace_period_only() {
        let mut s = ProcessScope::new(ProcFilter::new(&["a.exe"]), false);
        let t0 = Instant::now();
        s.on_start(&info(5, 1, "a.exe"));
        s.on_stop(5, t0);
        s.purge(t0 + std::time::Duration::from_secs(5));
        assert!(
            s.selects(5, None),
            "late events of an exited process still match"
        );
        s.purge(t0 + std::time::Duration::from_secs(11));
        assert_eq!(s.tracked_len(), 0);
    }

    #[test]
    fn pid_reuse_by_another_program_is_not_tracked() {
        let mut s = ProcessScope::new(ProcFilter::new(&["a.exe"]), true);
        s.on_start(&info(5, 1, "a.exe"));
        assert!(s.selects(5, None));
        s.on_start(&info(5, 1, "b.exe")); // pid 5 reused by an unrelated process
        assert!(!s.selects(5, None));
    }

    #[test]
    fn a_pid_filter_tracks_that_pid_and_its_children() {
        let t = table(&[(10, 1, "cmd.exe"), (11, 10, "ping.exe")]);
        let mut s = ProcessScope::new(ProcFilter::new(&["10"]), true);
        s.seed(&t);
        assert!(s.selects(10, None) && s.selects(11, None));
    }

    #[test]
    fn self_parent_loops_do_not_hang_seeding() {
        let t = table(&[(0, 0, "idle"), (4, 4, "system")]);
        let mut s = ProcessScope::new(ProcFilter::new(&["system"]), true);
        s.seed(&t); // must terminate
        assert!(s.selects(4, None));
    }

    // ---- path filter ----

    fn ev_path(path: Option<&str>, old: Option<&str>) -> Event {
        use crate::model::{Kind, Op};
        let mut detail = serde_json::Map::new();
        if let Some(o) = old {
            detail.insert("old_path".into(), serde_json::json!(o));
        }
        Event {
            ts: 0,
            pid: 1,
            tid: 1,
            process: None,
            kind: Kind::File,
            op: Op::Rename,
            path: path.map(str::to_owned),
            detail,
            unresolved: false,
        }
    }

    #[test]
    fn path_filter_is_a_case_insensitive_substring_on_path_and_old_path() {
        let f = PathFilter::new(Some("Discord"));
        assert!(f.matches(&ev_path(
            Some(r"C:\Users\x\AppData\Roaming\discord\Local State"),
            None
        )));
        assert!(f.matches(&ev_path(Some(r"C:\new"), Some(r"C:\old\DISCORD.exe"))));
        assert!(!f.matches(&ev_path(Some(r"C:\Windows"), None)));
        assert!(
            !f.matches(&ev_path(None, None)),
            "an event without a path cannot match a path filter"
        );
        assert!(PathFilter::new(None).matches(&ev_path(None, None)));
        assert!(PathFilter::new(Some("")).is_empty());
        assert!(
            PathFilter::new(Some("é")).matches(&ev_path(Some("C:\\É.txt"), None)),
            "unicode case folding"
        );
    }

    #[test]
    fn blank_specs_are_ignored() {
        assert!(ProcFilter::new(&["  ", ""]).is_empty());
    }
}
