//! Process table. PIDs are reused, so entries are keyed by `(pid, creation time)`; events
//! that only carry a PID resolve to the most recent incarnation of that PID.

use super::capped::{ContainerStat, hash_bytes};
use etw_core::winutil::ProcessEntry;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long an exited process stays resolvable for late events.
pub const GRACE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    /// Win32 path (`C:\...`), if known.
    pub path: Option<String>,
    /// FILETIME ticks; 0 when unknown (seeded process that could not be opened).
    pub create_time: u64,
    pub exited_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    pid: u32,
    create_time: u64,
}

#[derive(Debug, Default)]
pub struct ProcessTable {
    entries: HashMap<Key, ProcInfo>,
    current: HashMap<u32, Key>,
}

impl ProcessTable {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Length, capacity and estimated bytes (including the name/path strings) of the two maps.
    pub fn stats(&self, out: &mut Vec<ContainerStat>) {
        let strings: usize = self
            .entries
            .values()
            .map(|p| p.name.capacity() + p.path.as_ref().map_or(0, String::capacity))
            .sum();
        out.push(ContainerStat {
            name: "processes",
            len: self.entries.len(),
            cap: self.entries.capacity(),
            est_bytes: hash_bytes(self.entries.capacity(), size_of::<(Key, ProcInfo)>()) + strings,
        });
        out.push(ContainerStat {
            name: "processes.current",
            len: self.current.len(),
            cap: self.current.capacity(),
            est_bytes: hash_bytes(self.current.capacity(), size_of::<(u32, Key)>()),
        });
    }

    /// Seeds the table from a Toolhelp snapshot. Never overwrites a live entry that a Start
    /// event already created.
    pub fn seed(&mut self, snapshot: Vec<ProcessEntry>) {
        for p in snapshot {
            let key = Key {
                pid: p.pid,
                create_time: p.create_time,
            };
            if self.current.get(&p.pid).is_some_and(|k| {
                self.entries
                    .get(k)
                    .is_some_and(|e| e.exited_at.is_none() && k.create_time != 0)
            }) {
                continue;
            }
            self.entries.insert(
                key,
                ProcInfo {
                    pid: p.pid,
                    ppid: p.ppid,
                    name: p.name,
                    path: p.path,
                    create_time: p.create_time,
                    exited_at: None,
                },
            );
            self.current.insert(p.pid, key);
        }
    }

    /// A process started (or was reported by rundown): it becomes the current incarnation.
    pub fn on_start(&mut self, info: ProcInfo) {
        let key = Key {
            pid: info.pid,
            create_time: info.create_time,
        };
        // A previous incarnation of this PID that never got a Stop is considered gone.
        if let Some(old) = self.current.get(&info.pid).copied()
            && old != key
            && let Some(e) = self.entries.get_mut(&old)
            && e.exited_at.is_none()
        {
            e.exited_at = info.exited_at.or(Some(Instant::now()));
        }
        self.entries.insert(key, info);
        self.current.insert(key.pid, key);
    }

    /// A process stopped; it stays resolvable until [`purge`](Self::purge) removes it.
    pub fn on_stop(&mut self, pid: u32, create_time: u64, now: Instant) {
        let key = Key { pid, create_time };
        let found = if self.entries.contains_key(&key) {
            Some(key)
        } else {
            self.current.get(&pid).copied()
        };
        if let Some(e) = found.and_then(|k| self.entries.get_mut(&k)) {
            e.exited_at = Some(now);
        }
    }

    /// The current incarnation of every known pid.
    pub fn iter(&self) -> impl Iterator<Item = &ProcInfo> {
        self.current.values().filter_map(|k| self.entries.get(k))
    }

    /// Most recent incarnation of `pid`.
    pub fn lookup(&self, pid: u32) -> Option<&ProcInfo> {
        self.current.get(&pid).and_then(|k| self.entries.get(k))
    }

    /// Drops processes that exited more than `grace` ago.
    pub fn purge(&mut self, now: Instant, grace: Duration) {
        let expired: Vec<Key> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                e.exited_at
                    .is_some_and(|t| now.saturating_duration_since(t) > grace)
            })
            .map(|(k, _)| *k)
            .collect();
        for k in expired {
            self.entries.remove(&k);
            if self.current.get(&k.pid) == Some(&k) {
                self.current.remove(&k.pid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(pid: u32, ct: u64, name: &str) -> ProcInfo {
        ProcInfo {
            pid,
            ppid: 1,
            name: name.into(),
            path: Some(format!(r"C:\{name}")),
            create_time: ct,
            exited_at: None,
        }
    }

    fn entry(pid: u32, ct: u64, name: &str) -> ProcessEntry {
        ProcessEntry {
            pid,
            ppid: 1,
            name: name.into(),
            path: None,
            create_time: ct,
        }
    }

    #[test]
    fn start_then_lookup() {
        let mut t = ProcessTable::default();
        t.on_start(info(10, 100, "a.exe"));
        assert_eq!(t.lookup(10).unwrap().name, "a.exe");
        assert!(t.lookup(11).is_none());
    }

    #[test]
    fn seed_populates_and_is_lookupable() {
        let mut t = ProcessTable::default();
        t.seed(vec![entry(4, 1, "System"), entry(8, 2, "x.exe")]);
        assert_eq!(t.len(), 2);
        assert_eq!(t.lookup(8).unwrap().name, "x.exe");
    }

    #[test]
    fn seed_does_not_clobber_a_live_start_event() {
        let mut t = ProcessTable::default();
        t.on_start(info(10, 100, "new.exe"));
        t.seed(vec![entry(10, 100, "stale.exe")]);
        assert_eq!(t.lookup(10).unwrap().name, "new.exe");
    }

    #[test]
    fn stop_keeps_entry_until_grace_expires() {
        let mut t = ProcessTable::default();
        let t0 = Instant::now();
        t.on_start(info(10, 100, "a.exe"));
        t.on_stop(10, 100, t0);
        t.purge(t0 + Duration::from_secs(5), GRACE);
        assert!(t.lookup(10).is_some(), "late events must still resolve");
        t.purge(t0 + Duration::from_secs(11), GRACE);
        assert!(t.lookup(10).is_none());
        assert!(t.is_empty());
    }

    #[test]
    fn pid_reuse_resolves_to_the_new_process() {
        let mut t = ProcessTable::default();
        let t0 = Instant::now();
        t.on_start(info(10, 100, "old.exe"));
        t.on_stop(10, 100, t0);
        t.on_start(info(10, 200, "new.exe"));
        assert_eq!(t.lookup(10).unwrap().name, "new.exe");
        // Purging the old incarnation must not evict the new one.
        t.purge(t0 + Duration::from_secs(60), GRACE);
        assert_eq!(t.lookup(10).unwrap().name, "new.exe");
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn pid_reuse_without_a_stop_event_still_replaces() {
        let mut t = ProcessTable::default();
        t.on_start(info(10, 100, "old.exe"));
        t.on_start(info(10, 200, "new.exe"));
        assert_eq!(t.lookup(10).unwrap().name, "new.exe");
    }

    #[test]
    fn stop_for_unknown_pid_is_harmless() {
        let mut t = ProcessTable::default();
        t.on_stop(99, 1, Instant::now());
        assert!(t.is_empty());
    }

    #[test]
    fn stop_with_unknown_create_time_falls_back_to_the_current_incarnation() {
        let mut t = ProcessTable::default();
        let t0 = Instant::now();
        t.on_start(info(10, 100, "a.exe"));
        t.on_stop(10, 0, t0);
        t.purge(t0 + Duration::from_secs(11), GRACE);
        assert!(t.lookup(10).is_none());
    }
}
