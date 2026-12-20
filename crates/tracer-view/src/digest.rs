//! Two small summaries of the event stream for everyday users (M8 step 4):
//! * [`Feed`]: the activity feed, newest first, repeats collapsed ("Discord wrote 40 files in ...").
//! * [`Digest`] / [`Report`]: what one watched app did during a "Check an app" session, in counts and
//!   top folders, with "Worth a look" items that carry a reason. Never a safe/unsafe verdict.
//!
//! Both are updated once per event with a few cheap checks; nothing here touches the UI.

use std::collections::{HashMap, VecDeque};
use tracer_engine::alerts::Alert;
use tracer_engine::model::{Event, Kind, Op};

const FEED_CAP: usize = 400;
/// How many of the newest feed entries are searched for one to collapse into.
const FEED_LOOKBACK: usize = 6;
const LIST_CAP: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct FeedItem {
    pub ts: i64,
    pub process: String,
    pub kind: Kind,
    pub op: Op,
    /// The folder (files), key (registry), program (process) or host (network).
    pub target: String,
    pub count: u32,
    pub failed: bool,
}

#[derive(Default)]
pub struct Feed {
    /// Oldest first; the newest entry is at the back.
    items: VecDeque<FeedItem>,
}

pub fn parent_dir(path: &str) -> &str {
    path.rsplit_once('\\').map_or(path, |(d, _)| d)
}

impl Feed {
    pub fn observe(&mut self, e: &Event) {
        let interesting = matches!(
            (e.kind, e.op),
            (Kind::File, Op::Create | Op::Write | Op::Delete | Op::Rename)
                | (
                    Kind::Registry,
                    Op::SetValue | Op::CreateKey | Op::DeleteKey | Op::DeleteValue
                )
                | (Kind::Process, Op::Start)
                | (Kind::Network, Op::Connect)
        );
        if !interesting {
            return;
        }
        let Some(path) = e.path.as_deref() else {
            return;
        };
        let failed = e.detail.contains_key("failed")
            || e.detail
                .get("status")
                .and_then(|s| s.as_str())
                .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                .is_some_and(|c| c >= 0xC000_0000);
        if failed && e.kind != Kind::Network {
            return;
        }
        let proc_name = e.process.as_deref().unwrap_or("?");
        let target = match e.kind {
            Kind::File => parent_dir(path),
            _ => path,
        };
        let n = self.items.len();
        for i in (n.saturating_sub(FEED_LOOKBACK)..n).rev() {
            let it = &mut self.items[i];
            if it.kind == e.kind
                && it.op == e.op
                && it.failed == failed
                && it.process == proc_name
                && it.target == target
            {
                it.count += 1;
                it.ts = it.ts.max(e.ts);
                return;
            }
        }
        if self.items.len() >= FEED_CAP {
            self.items.pop_front();
        }
        self.items.push_back(FeedItem {
            ts: e.ts,
            process: proc_name.to_owned(),
            kind: e.kind,
            op: e.op,
            target: target.to_owned(),
            count: 1,
            failed,
        });
    }

    /// Newest first.
    pub fn items(&self) -> Vec<FeedItem> {
        self.items.iter().rev().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// One "Worth a look" entry: what, and why it might matter.
#[derive(Debug, Clone, PartialEq)]
pub struct Worth {
    pub title: String,
    pub why: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostLine {
    pub host: String,
    pub country: Option<String>,
    pub up: u64,
    pub down: u64,
}

/// What a watched app did, in counts. Built by [`Digest::report`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub started: i64,
    pub last: i64,
    pub files_read: u64,
    pub files_written: u64,
    pub files_deleted: u64,
    pub top_write_folders: Vec<(String, u64)>,
    pub top_read_folders: Vec<(String, u64)>,
    pub settings_changed: u64,
    pub top_settings: Vec<(String, u64)>,
    pub programs_started: Vec<String>,
    pub libraries_loaded: u64,
    pub libraries_unusual: Vec<String>,
    pub internet: Vec<HostLine>,
    pub device_use: Vec<String>,
    pub alerts: Vec<Alert>,
    pub worth: Vec<Worth>,
}

#[derive(Default)]
pub struct Digest {
    active: bool,
    /// Programs to count (lowercase names, or numeric pids as text); empty = everything.
    names: Vec<String>,
    pids: std::collections::HashSet<u32>,
    started: i64,
    last: i64,
    files_read: u64,
    files_written: u64,
    files_deleted: u64,
    write_folders: HashMap<String, u64>,
    read_folders: HashMap<String, u64>,
    settings: HashMap<String, u64>,
    programs: Vec<String>,
    libs: u64,
    unusual: Vec<String>,
    net: HashMap<String, HostLine>,
    device_use: Vec<String>,
}

fn contains_ci(h: &str, n: &str) -> bool {
    tracer_engine::rules::contains_ci(h, n)
}

fn push_cap(v: &mut Vec<String>, s: &str) {
    if v.len() < LIST_CAP && !v.iter().any(|x| x.eq_ignore_ascii_case(s)) {
        v.push(s.to_owned());
    }
}

fn top(m: &HashMap<String, u64>, n: usize) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = m.iter().map(|(k, c)| (k.clone(), *c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(n);
    v
}

impl Digest {
    /// Starts counting (resets everything). `ts` is a FILETIME; alerts at or after it are the app's.
    pub fn start(&mut self, ts: i64, targets: &[String]) {
        *self = Digest {
            names: targets.iter().map(|t| t.to_ascii_lowercase()).collect(),
            pids: targets.iter().filter_map(|t| t.parse().ok()).collect(),
            active: true,
            started: ts,
            last: ts,
            ..Digest::default()
        };
    }

    pub fn stop(&mut self) {
        self.active = false;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn started(&self) -> i64 {
        self.started
    }

    pub fn observe(&mut self, e: &Event) {
        if !self.active {
            return;
        }
        if !self.names.is_empty() {
            // Only the chosen programs and the programs they start.
            let by_name = e
                .process
                .as_deref()
                .is_some_and(|p| self.names.iter().any(|n| n.eq_ignore_ascii_case(p)));
            if by_name {
                self.pids.insert(e.pid);
            }
            if e.kind == Kind::Process && e.op == Op::Start {
                let parent = e.detail.get("ppid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                if self.pids.contains(&parent) {
                    self.pids.insert(e.pid);
                }
            }
            if !by_name && !self.pids.contains(&e.pid) {
                return;
            }
        }
        self.last = self.last.max(e.ts);
        let path = e.path.as_deref().unwrap_or("");
        let failed = e
            .detail
            .get("status")
            .and_then(|s| s.as_str())
            .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
            .is_some_and(|c| c >= 0xC000_0000);
        match (e.kind, e.op) {
            (Kind::File, Op::Read) if !failed => {
                self.files_read += 1;
                bump(&mut self.read_folders, parent_dir(path));
            }
            (Kind::File, Op::Write | Op::Create) if !failed => {
                self.files_written += 1;
                bump(&mut self.write_folders, parent_dir(path));
            }
            (Kind::File, Op::Delete) if !failed => self.files_deleted += 1,
            (Kind::Registry, Op::SetValue | Op::CreateKey | Op::DeleteKey | Op::DeleteValue)
                if !failed =>
            {
                bump(&mut self.settings, path)
            }
            (Kind::Process, Op::Start) => push_cap(&mut self.programs, path),
            (Kind::Image, Op::Load) => {
                self.libs += 1;
                if contains_ci(path, "\\temp\\")
                    || contains_ci(path, "\\downloads\\")
                    || contains_ci(path, "\\users\\public\\")
                {
                    push_cap(&mut self.unusual, path);
                }
            }
            (Kind::Network, _) if !e.detail.contains_key("local_network") => {
                let ip = e
                    .detail
                    .get("remote_ip")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if ip.is_empty() {
                    return;
                }
                let host = e
                    .detail
                    .get("domain")
                    .and_then(|v| v.as_str())
                    .unwrap_or(ip);
                if self.net.len() >= LIST_CAP * 4 && !self.net.contains_key(host) {
                    return;
                }
                let line = self.net.entry(host.to_owned()).or_insert_with(|| HostLine {
                    host: host.to_owned(),
                    country: e
                        .detail
                        .get("country")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    ..HostLine::default()
                });
                let bytes = e.detail.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0);
                match e.op {
                    Op::Send => line.up += bytes,
                    Op::Recv => line.down += bytes,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn note_device_use(&mut self, sentence: &str) {
        if self.active {
            push_cap(&mut self.device_use, sentence);
        }
    }

    /// The report so far. `alerts` are all current alerts; only those since the start count.
    pub fn report(&self, alerts: &[Alert]) -> Report {
        let alerts: Vec<Alert> = alerts
            .iter()
            .filter(|a| a.ts >= self.started)
            .cloned()
            .collect();
        let mut internet: Vec<HostLine> = self.net.values().cloned().collect();
        internet.sort_by(|a, b| {
            (b.up + b.down)
                .cmp(&(a.up + a.down))
                .then_with(|| a.host.cmp(&b.host))
        });
        internet.truncate(10);
        let mut r = Report {
            started: self.started,
            last: self.last,
            files_read: self.files_read,
            files_written: self.files_written,
            files_deleted: self.files_deleted,
            top_write_folders: top(&self.write_folders, 5),
            top_read_folders: top(&self.read_folders, 5),
            settings_changed: self.settings.values().sum(),
            top_settings: top(&self.settings, 5),
            programs_started: self.programs.clone(),
            libraries_loaded: self.libs,
            libraries_unusual: self.unusual.clone(),
            internet,
            device_use: self.device_use.clone(),
            alerts,
            worth: Vec::new(),
        };
        r.worth = worth_a_look(&r);
        r
    }
}

fn bump(m: &mut HashMap<String, u64>, key: &str) {
    if let Some(c) = m.get_mut(key) {
        *c += 1;
    } else if m.len() < 2000 {
        m.insert(key.to_owned(), 1);
    }
}

fn worth_a_look(r: &Report) -> Vec<Worth> {
    let mut w = Vec::new();
    for a in &r.alerts {
        if a.rule.starts_with("persistence-") {
            w.push(Worth {
                title: "It changed what starts with Windows".into(),
                why: a.why.clone(),
            });
        } else if a.severity >= tracer_engine::alerts::Severity::Medium {
            w.push(Worth {
                title: a.title.clone(),
                why: a.why.clone(),
            });
        }
    }
    if !r.libraries_unusual.is_empty() {
        w.push(Worth {
            title: format!(
                "It loaded {} program librar{} from a temporary or downloads folder",
                r.libraries_unusual.len(),
                if r.libraries_unusual.len() == 1 { "y" } else { "ies" }
            ),
            why: format!(
                "For example {}. Installers do this; normally a program's libraries live in its own folder.",
                r.libraries_unusual[0]
            ),
        });
    }
    for p in &r.programs_started {
        if contains_ci(p, "\\temp\\") || contains_ci(p, "\\downloads\\") {
            w.push(Worth {
                title: "It started a program from a temporary or downloads folder".into(),
                why: format!("{p} ran from a folder meant for temporary or downloaded files."),
            });
            break;
        }
    }
    for d in &r.device_use {
        w.push(Worth {
            title: d.clone(),
            why: "From Windows' own record of camera, microphone and location use.".into(),
        });
    }
    w
}

impl Report {
    /// The summary as one JSON object (the first line of the exported JSONL).
    pub fn to_json(&self) -> serde_json::Value {
        let pairs = |v: &[(String, u64)]| {
            v.iter()
                .map(|(k, c)| serde_json::json!({"name": k, "count": c}))
                .collect::<Vec<_>>()
        };
        serde_json::json!({
            "kind": "report",
            "files_read": self.files_read,
            "files_written": self.files_written,
            "files_deleted": self.files_deleted,
            "top_write_folders": pairs(&self.top_write_folders),
            "settings_changed": self.settings_changed,
            "top_settings": pairs(&self.top_settings),
            "programs_started": self.programs_started,
            "libraries_loaded": self.libraries_loaded,
            "libraries_unusual": self.libraries_unusual,
            "internet": self.internet.iter().map(|h| serde_json::json!({
                "host": h.host, "country": h.country, "bytes_up": h.up, "bytes_down": h.down})).collect::<Vec<_>>(),
            "device_use": self.device_use,
            "worth_a_look": self.worth.iter().map(|w| serde_json::json!({"title": w.title, "why": w.why})).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn ev(kind: Kind, op: Op, proc_name: &str, path: &str) -> Event {
        Event {
            ts: 100,
            pid: 1,
            tid: 0,
            process: Some(proc_name.into()),
            kind,
            op,
            path: Some(path.into()),
            detail: Map::new(),
            unresolved: false,
        }
    }

    #[test]
    fn the_feed_collapses_repeats_even_when_interleaved_and_skips_noise() {
        let mut f = Feed::default();
        for i in 0..5 {
            f.observe(&ev(
                Kind::File,
                Op::Write,
                "a.exe",
                &format!("C:\\d\\f{i}.txt"),
            ));
            f.observe(&ev(
                Kind::File,
                Op::Delete,
                "a.exe",
                &format!("C:\\t\\g{i}.txt"),
            ));
            f.observe(&ev(Kind::File, Op::Read, "a.exe", "C:\\d\\r.txt")); // noise
        }
        let items = f.items();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.count == 5));
        // Newest first.
        f.observe(&ev(Kind::Process, Op::Start, "a.exe", "C:\\x\\b.exe"));
        assert_eq!(f.items()[0].op, Op::Start);
    }

    #[test]
    fn failed_file_operations_are_not_in_the_feed() {
        let mut f = Feed::default();
        let mut e = ev(Kind::File, Op::Create, "a.exe", "C:\\d\\x");
        e.detail.insert("status".into(), json!("0xC0000022"));
        f.observe(&e);
        assert!(f.is_empty());
    }

    #[test]
    fn the_feed_is_bounded() {
        let mut f = Feed::default();
        for i in 0..2000 {
            f.observe(&ev(
                Kind::File,
                Op::Write,
                "a.exe",
                &format!("C:\\dir{i}\\f"),
            ));
        }
        assert_eq!(f.len(), FEED_CAP);
    }

    #[test]
    fn a_digest_counts_only_while_active_and_summarizes() {
        let mut d = Digest::default();
        d.observe(&ev(Kind::File, Op::Write, "a.exe", "C:\\ignored\\x"));
        d.start(50, &[]);
        for i in 0..3 {
            d.observe(&ev(
                Kind::File,
                Op::Write,
                "a.exe",
                &format!("C:\\data\\f{i}"),
            ));
        }
        d.observe(&ev(Kind::File, Op::Read, "a.exe", "C:\\data\\r"));
        d.observe(&ev(Kind::File, Op::Delete, "a.exe", "C:\\data\\g"));
        d.observe(&ev(
            Kind::Registry,
            Op::SetValue,
            "a.exe",
            "HKCU\\Software\\App",
        ));
        d.observe(&ev(
            Kind::Process,
            Op::Start,
            "a.exe",
            "C:\\Users\\x\\Downloads\\helper.exe",
        ));
        d.observe(&ev(
            Kind::Image,
            Op::Load,
            "a.exe",
            "C:\\Users\\x\\AppData\\Local\\Temp\\z.dll",
        ));
        let mut n = ev(Kind::Network, Op::Send, "a.exe", "example.com:443");
        n.detail.insert("remote_ip".into(), json!("203.0.113.9"));
        n.detail.insert("domain".into(), json!("example.com"));
        n.detail.insert("country".into(), json!("NL"));
        n.detail.insert("bytes".into(), json!(2048));
        d.observe(&n);
        d.note_device_use("a.exe started using the camera");
        let r = d.report(&[]);
        assert_eq!((r.files_written, r.files_read, r.files_deleted), (3, 1, 1));
        assert_eq!(r.top_write_folders[0], ("C:\\data".to_owned(), 3));
        assert_eq!(r.settings_changed, 1);
        assert_eq!(r.internet[0].up, 2048);
        // Worth a look: unusual library, program from Downloads, camera use.
        assert_eq!(r.worth.len(), 3);
        assert!(r.worth.iter().all(|w| !w.why.is_empty()));
        d.stop();
        d.observe(&ev(Kind::File, Op::Write, "a.exe", "C:\\data\\late"));
        assert_eq!(d.report(&[]).files_written, 3, "stopped");
        assert_eq!(r.to_json()["kind"], "report");
    }

    #[test]
    fn a_digest_with_targets_counts_only_them_and_their_children() {
        let mut d = Digest::default();
        d.start(0, &["notepad.exe".to_owned()]);
        d.observe(&ev(Kind::File, Op::Write, "notepad.exe", "C:\\a\\x"));
        let mut other = ev(Kind::File, Op::Write, "other.exe", "C:\\b\\y");
        other.pid = 2;
        d.observe(&other);
        let mut child = ev(Kind::Process, Op::Start, "notepad.exe", "C:\\c\\child.exe");
        child.pid = 77;
        child.process = Some("child.exe".into());
        child.detail.insert("ppid".into(), json!(1));
        d.observe(&child);
        let mut w = ev(Kind::File, Op::Write, "child.exe", "C:\\c\\z");
        w.pid = 77;
        d.observe(&w);
        let r = d.report(&[]);
        assert_eq!(r.files_written, 2, "notepad and its child, not other.exe");
    }

    #[test]
    fn a_report_names_no_verdict() {
        let mut d = Digest::default();
        d.start(0, &[]);
        d.observe(&ev(Kind::Image, Op::Load, "a.exe", "C:\\Temp\\z.dll"));
        let r = d.report(&[]);
        let text = r
            .worth
            .iter()
            .map(|w| format!("{} {}", w.title, w.why))
            .collect::<String>()
            .to_lowercase();
        for bad in ["malware", "virus", "safe", "dangerous", "trusted"] {
            assert!(!text.contains(bad), "{bad}");
        }
    }
}
