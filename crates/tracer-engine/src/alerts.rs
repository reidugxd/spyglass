//! Behavior alerts (M8). A rule looks at normalized events (and a little remembered state) and may
//! raise an [`Alert`]. WORDING RULE: an alert says something is UNUSUAL and why it might matter; it
//! never says "malware" or "safe". Every rule that maps to MITRE ATT&CK carries its id.
//!
//! Three layers, all pure (no I/O, no threads; the view layer feeds every event):
//! 1. declarative rules (`rules.rs`, TOML data, user-editable),
//! 2. stateful detectors written as code (rates, sequences, first internet use),
//! 3. severity adjustment by the Authenticode signer of the acting program, and a per-user allowlist.

use crate::model::{Event, Kind, Op};
use crate::rules::{self, Context, Rule, contains_ci, file_name};
use std::collections::{HashMap, HashSet};

const SEC: i64 = 10_000_000;
/// The same (rule, program) pair alerts at most once per this long.
const REPEAT_QUIET: i64 = 60 * SEC;
const PROC_CAP: usize = 30_000;
const STATE_CAP: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
        }
    }

    pub fn parse(s: &str) -> Severity {
        match s.to_ascii_lowercase().as_str() {
            "info" => Severity::Info,
            "low" => Severity::Low,
            "high" => Severity::High,
            _ => Severity::Medium,
        }
    }

    fn up(self) -> Severity {
        match self {
            Severity::Info => Severity::Low,
            Severity::Low => Severity::Medium,
            _ => Severity::High,
        }
    }

    fn down(self) -> Severity {
        match self {
            Severity::High => Severity::Medium,
            Severity::Medium => Severity::Low,
            _ => Severity::Info,
        }
    }
}

/// Who signed a program's file. `Unknown` = not looked up (yet): severity stays as the rule says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Signer {
    #[default]
    Unknown,
    /// Microsoft or another vendor the caller trusts: lowers severity one level.
    Trusted,
    /// Validly signed by someone else: unchanged.
    Signed,
    /// No valid signature: raises severity one level.
    Unsigned,
}

pub type SignerFn = Box<dyn Fn(&str) -> Signer + Send>;

/// Severity after the signer adjustment.
pub fn adjust(sev: Severity, signer: Signer) -> Severity {
    match signer {
        Signer::Trusted => sev.down(),
        Signer::Unsigned => sev.up(),
        _ => sev,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub id: u64,
    /// FILETIME of the event that raised it.
    pub ts: i64,
    pub rule: String,
    /// MITRE ATT&CK technique id, when the rule maps to one.
    pub attack: Option<String>,
    pub severity: Severity,
    pub title: String,
    /// What happened and why it might matter, in plain words.
    pub why: String,
    pub pid: u32,
    pub process: Option<String>,
    /// Signer of the acting program when it was known at the time.
    pub signer: Signer,
    /// The path (file, key, image) that triggered it, for jumping to the evidence.
    pub evidence: Option<String>,
    /// The acting program's image path and the severity before the signer adjustment, kept so
    /// the severity can be corrected when the signer answer arrives later.
    pub image: Option<String>,
    pub base: Severity,
}

impl Alert {
    /// One JSON line for the CLI (`--alerts`): `{"kind":"alert", ...}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": "alert",
            "id": self.id,
            "ts": etw_core::time::filetime_to_rfc3339(self.ts),
            "rule": self.rule,
            "attack": self.attack,
            "severity": self.severity.as_str(),
            "title": self.title,
            "why": self.why,
            "pid": self.pid,
            "proc": self.process,
            "evidence": self.evidence,
        })
    }
}

pub const RULE_FIRST_INTERNET: &str = "first-internet-connection";
pub const RULE_RANSOMWARE: &str = "impact-ransomware-rate";
pub const RULE_MASS_DELETE: &str = "impact-mass-delete";
pub const RULE_DROPPED_EXE: &str = "execution-dropped-then-run";
pub const RULE_CRED_THEN_NET: &str = "credential-read-then-internet";
pub const RULE_UNSIGNED_TEMP_NET: &str = "network-unsigned-from-temp";
pub const RULE_ETW_STOPPED: &str = "self-protection-etw-session-stopped";

const USER_DIRS: [&str; 5] = [
    "\\documents\\",
    "\\desktop\\",
    "\\pictures\\",
    "\\downloads\\",
    "\\onedrive\\",
];
const DROP_DIRS: [&str; 3] = ["\\temp\\", "\\downloads\\", "\\appdata\\"];
const RATE_WINDOW: i64 = 10 * SEC;
const RANSOM_WRITES: u32 = 300;
const MASS_DELETES: u32 = 150;
const DROP_WINDOW: i64 = 60 * SEC;
const CRED_WINDOW: i64 = 60 * SEC;

#[derive(Default)]
struct ProcInfo {
    name: String,
    path: Option<String>,
    ppid: u32,
}

#[derive(Default)]
struct Rate {
    start: i64,
    writes: u32,
    deletes: u32,
    fired_w: bool,
    fired_d: bool,
    /// Hashes of the distinct files touched in this window: the same file written again and
    /// again (a download, a cache) is not many files.
    seen: HashSet<u64>,
}

pub struct AlertEngine {
    next_id: u64,
    /// Programs (lowercase image names) that have connected to the internet before.
    known_net: HashSet<String>,
    /// Programs added since the last [`AlertEngine::take_new_known`].
    new_known: Vec<String>,
    rules: Vec<Rule>,
    procs: HashMap<u32, ProcInfo>,
    /// (program lowercase, rule id lowercase) pairs the user chose to ignore.
    allow: HashSet<(String, String)>,
    signer: Option<SignerFn>,
    signer_cache: HashMap<String, Signer>,
    quiet: HashMap<(String, u32), i64>,
    rates: HashMap<u32, Rate>,
    dropped: HashMap<String, i64>,
    cred_reads: HashMap<u32, i64>,
    unsigned_done: HashSet<String>,
}

impl Default for AlertEngine {
    fn default() -> Self {
        Self::with_known(std::iter::empty())
    }
}

impl AlertEngine {
    pub fn with_known(known: impl IntoIterator<Item = String>) -> Self {
        AlertEngine {
            next_id: 0,
            known_net: known.into_iter().map(|s| s.to_ascii_lowercase()).collect(),
            new_known: Vec::new(),
            rules: rules::parse(rules::DEFAULT_RULES).unwrap_or_default(),
            procs: HashMap::new(),
            allow: HashSet::new(),
            signer: None,
            signer_cache: HashMap::new(),
            quiet: HashMap::new(),
            rates: HashMap::new(),
            dropped: HashMap::new(),
            cred_reads: HashMap::new(),
            unsigned_done: HashSet::new(),
        }
    }

    /// Adds user rules (same id replaces a built-in one).
    pub fn add_rules(&mut self, extra: Vec<Rule>) {
        self.rules = rules::merge(std::mem::take(&mut self.rules), extra);
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// The lookup must be cheap and must never block (answer `Unknown` while a check is pending).
    pub fn set_signer(&mut self, f: SignerFn) {
        self.signer = Some(f);
    }

    pub fn allow(&mut self, process: &str, rule: &str) {
        self.allow
            .insert((process.to_ascii_lowercase(), rule.to_ascii_lowercase()));
    }

    pub fn is_allowed(&self, process: &str, rule: &str) -> bool {
        self.allow
            .contains(&(process.to_ascii_lowercase(), rule.to_ascii_lowercase()))
    }

    /// Names learned since the last call (the caller persists them).
    pub fn take_new_known(&mut self) -> Vec<String> {
        std::mem::take(&mut self.new_known)
    }

    pub fn known_len(&self) -> usize {
        self.known_net.len()
    }

    pub fn forget_known(&mut self) {
        self.known_net.clear();
        self.new_known.clear();
    }

    /// Our own ETW session was stopped by someone else (the ETW-blinding attack, T1562.006).
    pub fn external_stop(&mut self, ts: i64) -> Alert {
        self.next_id += 1;
        Alert {
            id: self.next_id,
            ts,
            rule: RULE_ETW_STOPPED.into(),
            attack: Some("T1562.006".into()),
            severity: Severity::High,
            title: "Spyglass's recording session was stopped by another program".into(),
            why: "The Windows tracing session Spyglass records with was stopped from outside. Some tools (and some attackers) do this to stop being observed; it can also happen when another tracing tool takes over. Events after this point were not recorded.".into(),
            pid: 0,
            process: None,
            signer: Signer::Unknown,
            evidence: None,
            image: None,
            base: Severity::High,
        }
    }

    /// Applies signer answers that arrived after an alert was raised (the lookup never blocks, so
    /// the first alert of a program is raised with `Unknown`). Returns true when something changed.
    pub fn refresh_signers(&mut self, alerts: &mut [Alert]) -> bool {
        let mut changed = false;
        for a in alerts.iter_mut() {
            if a.signer != Signer::Unknown {
                continue;
            }
            let Some(img) = a.image.clone() else { continue };
            let s = self.signer_of(Some(&img));
            if s != Signer::Unknown {
                a.signer = s;
                a.severity = adjust(a.base, s);
                changed = true;
            }
        }
        changed
    }

    fn signer_of(&mut self, image: Option<&str>) -> Signer {
        let (Some(path), Some(f)) = (image, self.signer.as_ref()) else {
            return Signer::Unknown;
        };
        if let Some(s) = self.signer_cache.get(path) {
            return *s;
        }
        let s = f(path);
        if s != Signer::Unknown {
            if self.signer_cache.len() > STATE_CAP {
                self.signer_cache.clear();
            }
            self.signer_cache.insert(path.to_owned(), s);
        }
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn raise(
        &mut self,
        e: &Event,
        rule: &str,
        attack: Option<&str>,
        base: Severity,
        title: String,
        why: String,
        out: &mut Vec<Alert>,
    ) {
        let name = e.process.clone().unwrap_or_default();
        if self.is_allowed(&name, rule) {
            return;
        }
        let key = (rule.to_owned(), e.pid);
        if let Some(&t) = self.quiet.get(&key)
            && (e.ts - t).abs() < REPEAT_QUIET
        {
            return;
        }
        if self.quiet.len() > STATE_CAP {
            self.quiet.clear();
        }
        self.quiet.insert(key, e.ts);
        let image = self.procs.get(&e.pid).and_then(|p| p.path.clone());
        let signer = self.signer_of(image.as_deref());
        self.next_id += 1;
        out.push(Alert {
            id: self.next_id,
            ts: e.ts,
            rule: rule.to_owned(),
            attack: attack.map(str::to_owned),
            severity: adjust(base, signer),
            title,
            why,
            pid: e.pid,
            process: e.process.clone(),
            signer,
            evidence: e.path.clone(),
            image,
            base,
        });
    }

    fn track_process(&mut self, e: &Event) {
        if e.kind == Kind::Process {
            match e.op {
                Op::Start => {
                    if self.procs.len() > PROC_CAP {
                        self.procs.clear();
                    }
                    let ppid = e.detail.get("ppid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    self.procs.insert(
                        e.pid,
                        ProcInfo {
                            name: e
                                .path
                                .as_deref()
                                .map(file_name)
                                .or(e.process.as_deref())
                                .unwrap_or("")
                                .to_owned(),
                            path: e.path.clone(),
                            ppid,
                        },
                    );
                    return;
                }
                Op::Stop => {
                    self.procs.remove(&e.pid);
                    self.rates.remove(&e.pid);
                    self.cred_reads.remove(&e.pid);
                    return;
                }
                _ => {}
            }
        }
        if let Some(n) = e.process.as_deref()
            && !self.procs.contains_key(&e.pid)
        {
            if self.procs.len() > PROC_CAP {
                self.procs.clear();
            }
            self.procs.insert(
                e.pid,
                ProcInfo {
                    name: n.to_owned(),
                    ..ProcInfo::default()
                },
            );
        }
    }

    /// Looks at one event; returns the alerts it raises.
    pub fn observe(&mut self, e: &Event) -> Vec<Alert> {
        let mut out = Vec::new();
        self.track_process(e);
        self.run_rules(e, &mut out);
        self.run_detectors(e, &mut out);
        out
    }

    fn run_rules(&mut self, e: &Event, out: &mut Vec<Alert>) {
        let Some(path) = e.path.as_deref() else {
            return;
        };
        let mut hits: Vec<usize> = Vec::new();
        {
            let info = self.procs.get(&e.pid);
            let parent = info.and_then(|p| self.procs.get(&(p.ppid)).map(|pp| pp.name.as_str()));
            let ctx = Context {
                parent: if e.kind == Kind::Process && e.op == Op::Start {
                    parent
                } else {
                    None
                },
                process_path: info.and_then(|p| p.path.as_deref()),
            };
            for (i, r) in self.rules.iter().enumerate() {
                if r.applies_to(e) && r.matches(e, path, &ctx) {
                    hits.push(i);
                }
            }
        }
        for i in hits {
            let r = self.rules[i].clone();
            let (title, why) = (r.fill(&r.title, e), r.fill(&r.why, e));
            self.raise(
                e,
                &r.id,
                r.attack.as_deref(),
                Severity::parse(&r.severity),
                title,
                why,
                out,
            );
            if r.id.starts_with("credential-") && !r.id.contains("sam") {
                if self.cred_reads.len() > STATE_CAP {
                    self.cred_reads.clear();
                }
                self.cred_reads.insert(e.pid, e.ts);
            }
        }
    }

    fn run_detectors(&mut self, e: &Event, out: &mut Vec<Alert>) {
        let name = e.process.clone().unwrap_or_default();
        match (e.kind, e.op) {
            (Kind::File, Op::Write | Op::Rename | Op::Delete) if !rules::failed(e) => {
                let Some(path) = e.path.as_deref() else {
                    return;
                };
                if !USER_DIRS.iter().any(|d| contains_ci(path, d)) {
                    return;
                }
                let r = self.rates.entry(e.pid).or_default();
                if e.ts - r.start > RATE_WINDOW {
                    *r = Rate {
                        start: e.ts,
                        ..Rate::default()
                    };
                }
                let fresh = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    path.to_ascii_lowercase().hash(&mut h);
                    r.seen.len() < 5_000 && r.seen.insert(h.finish())
                };
                if fresh {
                    if e.op == Op::Delete {
                        r.deletes += 1;
                    } else {
                        r.writes += 1;
                    }
                }
                let (w, d, fw, fd) = (r.writes, r.deletes, r.fired_w, r.fired_d);
                if w >= RANSOM_WRITES && !fw {
                    r.fired_w = true;
                    self.raise(
                        e,
                        RULE_RANSOMWARE,
                        Some("T1486"),
                        Severity::High,
                        format!("{name} changed hundreds of your documents very quickly"),
                        format!("{name} wrote to or renamed {w} files in your document folders within 10 seconds. Backup, sync and archive tools do this; so does software that encrypts files. Worth a look if you did not start something like that."),
                        out,
                    );
                }
                if d >= MASS_DELETES && !fd {
                    if let Some(r) = self.rates.get_mut(&e.pid) {
                        r.fired_d = true;
                    }
                    self.raise(
                        e,
                        RULE_MASS_DELETE,
                        Some("T1485"),
                        Severity::Medium,
                        format!("{name} deleted many of your files very quickly"),
                        format!("{name} deleted {d} files in your document folders within 10 seconds. Cleanup tools and uninstallers do this; it is unusual otherwise."),
                        out,
                    );
                }
            }
            (Kind::File, Op::Create) if !rules::failed(e) => {
                if let Some(p) = e.path.as_deref() {
                    let l = p.to_ascii_lowercase();
                    if (l.ends_with(".exe") || l.ends_with(".dll") || l.ends_with(".scr"))
                        && DROP_DIRS.iter().any(|d| l.contains(d))
                    {
                        if self.dropped.len() > STATE_CAP {
                            self.dropped.clear();
                        }
                        self.dropped.insert(l, e.ts);
                    }
                }
            }
            (Kind::Process, Op::Start) | (Kind::Image, Op::Load) => {
                if let Some(p) = e.path.as_deref()
                    && !self.dropped.is_empty()
                    && let Some(&t) = self.dropped.get(&p.to_ascii_lowercase())
                    && e.ts >= t
                    && e.ts - t <= DROP_WINDOW
                {
                    let what = if e.kind == Kind::Process {
                        "ran"
                    } else {
                        "loaded"
                    };
                    self.raise(
                        e,
                        RULE_DROPPED_EXE,
                        Some("T1204"),
                        Severity::Medium,
                        format!("A program {what} a file that was created moments earlier"),
                        format!("{p} was created less than a minute before it was {what}. Installers and self-updaters do this; it is also how downloaded programs start."),
                        out,
                    );
                }
            }
            (Kind::Network, _) => self.network_detectors(e, &name, out),
            _ => {}
        }
    }

    fn network_detectors(&mut self, e: &Event, name: &str, out: &mut Vec<Alert>) {
        let remote = !e.detail.contains_key("local_network")
            && !e.detail.contains_key("failed")
            && e.detail.contains_key("remote_ip");
        if e.op == Op::Connect
            && !e.detail.contains_key("failed")
            && !e.detail.contains_key("local_network")
            && !name.is_empty()
            && self.known_net.insert(name.to_ascii_lowercase())
        {
            self.new_known.push(name.to_ascii_lowercase());
            let to = e.path.as_deref().unwrap_or("the internet");
            self.raise(
                e,
                RULE_FIRST_INTERNET,
                None,
                Severity::Low,
                format!("{name} connected to the internet for the first time"),
                format!(
                    "Spyglass had not seen {name} use the internet before. It connected to {to}. Most programs do this legitimately (updates, sign-in); it is worth a look only if you did not expect {name} to be online."
                ),
                out,
            );
        }
        if !remote {
            return;
        }
        if let Some(&t) = self.cred_reads.get(&e.pid)
            && e.ts >= t
            && e.ts - t <= CRED_WINDOW
        {
            self.cred_reads.remove(&e.pid);
            let to = e.path.as_deref().unwrap_or("the internet");
            self.raise(
                e,
                RULE_CRED_THEN_NET,
                Some("T1555.003"),
                Severity::High,
                format!("{name} read a browser's saved logins and then connected to the internet"),
                format!("Within a minute of reading a browser's saved-login or cookie file, {name} connected to {to}. Sync and backup tools can do this; it is also the pattern of software that sends saved logins away."),
                out,
            );
        }
        let image = self.procs.get(&e.pid).and_then(|p| p.path.clone());
        if let Some(img) = image
            && DROP_DIRS.iter().any(|d| contains_ci(&img, d))
            && !self.unsigned_done.contains(&img.to_ascii_lowercase())
            && self.signer_of(Some(&img)) == Signer::Unsigned
        {
            if self.unsigned_done.len() > STATE_CAP {
                self.unsigned_done.clear();
            }
            self.unsigned_done.insert(img.to_ascii_lowercase());
            let to = e.path.as_deref().unwrap_or("the internet");
            self.raise(
                e,
                RULE_UNSIGNED_TEMP_NET,
                Some("T1071"),
                Severity::Medium,
                "An unsigned program from a temporary or downloads folder is using the internet".to_owned(),
                format!("{img} has no valid digital signature, runs from a folder meant for temporary or downloaded files, and connected to {to}. Many small tools are unsigned; it is worth a look if you do not recognise it."),
                out,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn connect(proc_name: &str, local: bool, failed: bool) -> Event {
        let mut detail = Map::new();
        if local {
            detail.insert("local_network".into(), json!(true));
        }
        if failed {
            detail.insert("failed".into(), json!(true));
        }
        Event {
            ts: 1,
            pid: 5,
            tid: 0,
            process: Some(proc_name.to_owned()),
            kind: Kind::Network,
            op: Op::Connect,
            path: Some("example.com:443".into()),
            detail,
            unresolved: false,
        }
    }

    #[test]
    fn the_first_internet_connection_alerts_once_per_program() {
        let mut a = AlertEngine::default();
        let first = a.observe(&connect("Zoom.exe", false, false));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].rule, RULE_FIRST_INTERNET);
        assert!(first[0].why.contains("example.com:443"));
        assert!(
            a.observe(&connect("zoom.EXE", false, false)).is_empty(),
            "case-insensitive"
        );
        assert_eq!(a.take_new_known(), ["zoom.exe"]);
        assert!(a.take_new_known().is_empty());
    }

    #[test]
    fn local_network_and_failed_connections_do_not_count() {
        let mut a = AlertEngine::default();
        assert!(a.observe(&connect("a.exe", true, false)).is_empty());
        assert!(a.observe(&connect("a.exe", false, true)).is_empty());
        assert_eq!(a.known_len(), 0);
    }

    #[test]
    fn a_remembered_program_never_alerts_and_forgetting_resets_it() {
        let mut a = AlertEngine::with_known(["Steam.exe".to_owned()]);
        assert!(a.observe(&connect("steam.exe", false, false)).is_empty());
        a.forget_known();
        assert_eq!(a.observe(&connect("steam.exe", false, false)).len(), 1);
    }

    #[test]
    fn alert_wording_never_says_malware_or_safe() {
        let mut a = AlertEngine::default();
        let al = a.observe(&connect("x.exe", false, false)).remove(0);
        let text = format!("{} {}", al.title, al.why).to_lowercase();
        assert!(!text.contains("malware") && !text.contains("safe") && !text.contains("virus"));
    }

    // ---- step 3: rules, detectors, signer, allowlist ------------------------------------

    fn ev(
        kind: Kind,
        op: Op,
        pid: u32,
        proc_name: &str,
        path: &str,
        kv: &[(&str, serde_json::Value)],
    ) -> Event {
        let mut detail = Map::new();
        for (k, v) in kv {
            detail.insert((*k).to_owned(), v.clone());
        }
        Event {
            ts: 1_000 * SEC,
            pid,
            tid: 0,
            process: Some(proc_name.to_owned()),
            kind,
            op,
            path: Some(path.to_owned()),
            detail,
            unresolved: false,
        }
    }

    fn rules_hit(a: &mut AlertEngine, e: &Event) -> Vec<String> {
        a.observe(e).into_iter().map(|x| x.rule).collect()
    }

    #[test]
    fn every_declarative_rule_has_a_positive_and_a_negative_case() {
        let setv = |p: &str, v: &str, proc_name: &str| {
            ev(
                Kind::Registry,
                Op::SetValue,
                7,
                proc_name,
                p,
                &[("value", json!(v))],
            )
        };
        // (event that must raise the rule, event that must not)
        let cases: Vec<(&str, Event, Event)> = vec![
            (
                "persistence-run-key",
                setv(
                    "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
                    "SpyglassTest",
                    "a.exe",
                ),
                setv(
                    "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer",
                    "x",
                    "a.exe",
                ),
            ),
            (
                "persistence-startup-folder",
                ev(
                    Kind::File,
                    Op::Create,
                    7,
                    "a.exe",
                    "C:\\Users\\x\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\a.lnk",
                    &[],
                ),
                ev(
                    Kind::File,
                    Op::Create,
                    7,
                    "a.exe",
                    "C:\\Users\\x\\Documents\\a.lnk",
                    &[],
                ),
            ),
            (
                "persistence-winlogon",
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon",
                    "Shell",
                    "a.exe",
                ),
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon",
                    "LastUserName",
                    "a.exe",
                ),
            ),
            (
                "persistence-ifeo-debugger",
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\notepad.exe",
                    "Debugger",
                    "a.exe",
                ),
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\notepad.exe",
                    "GlobalFlag",
                    "a.exe",
                ),
            ),
            (
                "persistence-silent-process-exit",
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\SilentProcessExit\\x.exe",
                    "MonitorProcess",
                    "a.exe",
                ),
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Other\\x.exe",
                    "MonitorProcess",
                    "a.exe",
                ),
            ),
            (
                "persistence-service-imagepath",
                setv(
                    "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Foo",
                    "ImagePath",
                    "a.exe",
                ),
                setv(
                    "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Foo",
                    "Description",
                    "a.exe",
                ),
            ),
            (
                "persistence-scheduled-task",
                ev(
                    Kind::File,
                    Op::Create,
                    7,
                    "a.exe",
                    "C:\\Windows\\System32\\Tasks\\Foo",
                    &[],
                ),
                ev(
                    Kind::File,
                    Op::Create,
                    7,
                    "a.exe",
                    "C:\\Windows\\System32\\drivers\\Foo",
                    &[],
                ),
            ),
            (
                "persistence-appinit-dlls",
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Windows",
                    "AppInit_DLLs",
                    "a.exe",
                ),
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Windows",
                    "Load",
                    "a.exe",
                ),
            ),
            (
                "persistence-com-hijack",
                setv(
                    "HKCU\\Software\\Classes\\CLSID\\{1234}\\InprocServer32",
                    "(Default)",
                    "a.exe",
                ),
                setv(
                    "HKLM\\Software\\Classes\\CLSID\\{1234}\\InprocServer32",
                    "(Default)",
                    "a.exe",
                ),
            ),
            (
                "credential-browser-store",
                ev(
                    Kind::File,
                    Op::Read,
                    7,
                    "stealer.exe",
                    "C:\\Fake\\Chrome\\User Data\\Default\\Login Data",
                    &[],
                ),
                ev(
                    Kind::File,
                    Op::Read,
                    7,
                    "chrome.exe",
                    "C:\\Fake\\Chrome\\User Data\\Default\\Login Data",
                    &[],
                ),
            ),
            (
                "credential-firefox-store",
                ev(
                    Kind::File,
                    Op::Read,
                    7,
                    "stealer.exe",
                    "C:\\Fake\\Mozilla\\Firefox\\Profiles\\x.default\\logins.json",
                    &[],
                ),
                ev(
                    Kind::File,
                    Op::Read,
                    7,
                    "firefox.exe",
                    "C:\\Fake\\Mozilla\\Firefox\\Profiles\\x.default\\logins.json",
                    &[],
                ),
            ),
            (
                "credential-sam-hive",
                ev(
                    Kind::File,
                    Op::Open,
                    7,
                    "a.exe",
                    "C:\\Windows\\System32\\config\\SAM",
                    &[("status", json!("0xC0000022"))],
                ),
                ev(
                    Kind::File,
                    Op::Open,
                    7,
                    "a.exe",
                    "C:\\Windows\\System32\\config\\systemprofile\\x",
                    &[],
                ),
            ),
            (
                "masquerade-system-name",
                ev(
                    Kind::Process,
                    Op::Start,
                    7,
                    "svchost.exe",
                    "C:\\Users\\x\\AppData\\Local\\Temp\\svchost.exe",
                    &[],
                ),
                ev(
                    Kind::Process,
                    Op::Start,
                    7,
                    "svchost.exe",
                    "C:\\Windows\\System32\\svchost.exe",
                    &[],
                ),
            ),
            (
                "defense-defender-exclusion",
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Exclusions\\Paths",
                    "C:\\x",
                    "a.exe",
                ),
                setv(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Exclusions\\Paths",
                    "C:\\x",
                    "MsMpEng.exe",
                ),
            ),
            (
                "evasion-dll-from-user-folder",
                {
                    let mut e = ev(
                        Kind::Image,
                        Op::Load,
                        8,
                        "app.exe",
                        "C:\\Users\\x\\AppData\\Local\\Temp\\evil.dll",
                        &[],
                    );
                    e.pid = 8;
                    e
                },
                ev(
                    Kind::Image,
                    Op::Load,
                    8,
                    "app.exe",
                    "C:\\Windows\\System32\\ok.dll",
                    &[],
                ),
            ),
        ];
        for (id, pos, neg) in cases {
            let mut a = AlertEngine::default();
            // Give the DLL and the chain rule the process context they need.
            a.observe(&ev(
                Kind::Process,
                Op::Start,
                8,
                "app.exe",
                "C:\\Program Files\\App\\app.exe",
                &[("ppid", json!(1))],
            ));
            assert!(
                rules_hit(&mut a, &pos).contains(&id.to_owned()),
                "{id} must fire"
            );
            let mut b = AlertEngine::default();
            b.observe(&ev(
                Kind::Process,
                Op::Start,
                8,
                "app.exe",
                "C:\\Program Files\\App\\app.exe",
                &[("ppid", json!(1))],
            ));
            assert!(
                !rules_hit(&mut b, &neg).contains(&id.to_owned()),
                "{id} must not fire on its negative"
            );
        }
    }

    #[test]
    fn the_shell_chain_needs_the_right_parent() {
        let mut a = AlertEngine::default();
        a.observe(&ev(
            Kind::Process,
            Op::Start,
            10,
            "WINWORD.EXE",
            "C:\\Program Files\\Office\\WINWORD.EXE",
            &[("ppid", json!(1))],
        ));
        let child = ev(
            Kind::Process,
            Op::Start,
            11,
            "cmd.exe",
            "C:\\Windows\\System32\\cmd.exe",
            &[("ppid", json!(10))],
        );
        assert!(
            rules_hit(&mut a, &child).contains(&"chain-office-or-browser-spawns-shell".to_owned())
        );
        let mut b = AlertEngine::default();
        b.observe(&ev(
            Kind::Process,
            Op::Start,
            10,
            "explorer.exe",
            "C:\\Windows\\explorer.exe",
            &[("ppid", json!(1))],
        ));
        assert!(
            !rules_hit(&mut b, &child).contains(&"chain-office-or-browser-spawns-shell".to_owned())
        );
    }

    #[test]
    fn failed_operations_do_not_match_unless_the_rule_asks() {
        let mut a = AlertEngine::default();
        let mut e = ev(
            Kind::Registry,
            Op::SetValue,
            7,
            "a.exe",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[("value", json!("x")), ("status", json!("0xC0000022"))],
        );
        assert!(
            rules_hit(&mut a, &e).is_empty(),
            "a failed Run write changed nothing"
        );
        e.detail.insert("status".into(), json!("0x0"));
        assert!(rules_hit(&mut a, &e).contains(&"persistence-run-key".to_owned()));
    }

    #[test]
    fn ransomware_rate_fires_once_at_the_threshold_and_not_below() {
        let mut a = AlertEngine::default();
        let mut raised = 0;
        for i in 0..(RANSOM_WRITES - 1) {
            let mut e = ev(
                Kind::File,
                Op::Write,
                9,
                "enc.exe",
                &format!("C:\\Users\\x\\Documents\\f{i}.txt"),
                &[],
            );
            e.ts += i64::from(i) * 1000;
            raised += a.observe(&e).len();
        }
        assert_eq!(raised, 0, "below the threshold");
        let e = ev(
            Kind::File,
            Op::Write,
            9,
            "enc.exe",
            "C:\\Users\\x\\Documents\\last.txt",
            &[],
        );
        let al = a.observe(&e);
        assert_eq!(al.len(), 1);
        assert_eq!(al[0].rule, RULE_RANSOMWARE);
        assert_eq!(al[0].severity, Severity::High);
        assert!(a.observe(&e).is_empty(), "once per window");
        // Spread over more than the window: never fires.
        let mut b = AlertEngine::default();
        for i in 0..1000u32 {
            let mut e = ev(
                Kind::File,
                Op::Write,
                9,
                "slow.exe",
                "C:\\Users\\x\\Documents\\f.txt",
                &[],
            );
            e.ts += i64::from(i) * 5 * SEC;
            assert!(b.observe(&e).is_empty());
        }
        // Writes outside user folders do not count.
        let mut c = AlertEngine::default();
        for _ in 0..1000 {
            assert!(
                c.observe(&ev(
                    Kind::File,
                    Op::Write,
                    9,
                    "build.exe",
                    "C:\\build\\obj\\x.o",
                    &[]
                ))
                .is_empty()
            );
        }
    }

    #[test]
    fn writing_the_same_file_again_and_again_is_not_a_ransomware_rate() {
        let mut a = AlertEngine::default();
        for _ in 0..5_000 {
            let al = a.observe(&ev(
                Kind::File,
                Op::Write,
                9,
                "chrome.exe",
                "C:\\Users\\x\\Downloads\\big.iso.crdownload",
                &[],
            ));
            assert!(al.is_empty());
        }
    }

    #[test]
    fn mass_delete_fires_at_its_threshold() {
        let mut a = AlertEngine::default();
        let mut got = Vec::new();
        for i in 0..MASS_DELETES {
            got.extend(a.observe(&ev(
                Kind::File,
                Op::Delete,
                9,
                "clean.exe",
                &format!("C:\\Users\\x\\Downloads\\f{i}"),
                &[],
            )));
        }
        assert!(got.iter().any(|x| x.rule == RULE_MASS_DELETE));
    }

    #[test]
    fn a_dropped_file_that_runs_soon_after_alerts() {
        let mut a = AlertEngine::default();
        let p = "C:\\Users\\x\\AppData\\Local\\Temp\\dropper.exe";
        a.observe(&ev(Kind::File, Op::Create, 5, "inst.exe", p, &[]));
        let mut start = ev(
            Kind::Process,
            Op::Start,
            6,
            "dropper.exe",
            p,
            &[("ppid", json!(5))],
        );
        start.ts += 5 * SEC;
        assert!(rules_hit(&mut a, &start).contains(&RULE_DROPPED_EXE.to_owned()));
        // Too late: nothing.
        let mut b = AlertEngine::default();
        b.observe(&ev(Kind::File, Op::Create, 5, "inst.exe", p, &[]));
        let mut late = ev(
            Kind::Process,
            Op::Start,
            6,
            "dropper.exe",
            p,
            &[("ppid", json!(5))],
        );
        late.ts += 120 * SEC;
        assert!(!rules_hit(&mut b, &late).contains(&RULE_DROPPED_EXE.to_owned()));
    }

    fn net(pid: u32, proc_name: &str) -> Event {
        ev(
            Kind::Network,
            Op::Send,
            pid,
            proc_name,
            "example.com:443",
            &[("remote_ip", json!("203.0.113.9"))],
        )
    }

    #[test]
    fn reading_a_credential_store_then_connecting_is_high() {
        let mut a = AlertEngine::with_known(["stealer.exe".to_owned()]);
        a.observe(&ev(
            Kind::File,
            Op::Read,
            7,
            "stealer.exe",
            "C:\\Fake\\Chrome\\User Data\\Default\\Login Data",
            &[],
        ));
        let mut c = net(7, "stealer.exe");
        c.ts += 10 * SEC;
        let got = a.observe(&c);
        assert!(
            got.iter()
                .any(|x| x.rule == RULE_CRED_THEN_NET && x.severity == Severity::High)
        );
        // A connection by another program, or long after, does not.
        let mut b = AlertEngine::with_known(["x.exe".to_owned(), "y.exe".to_owned()]);
        b.observe(&ev(
            Kind::File,
            Op::Read,
            7,
            "x.exe",
            "C:\\Fake\\Chrome\\User Data\\Default\\Login Data",
            &[],
        ));
        assert!(
            !b.observe(&net(8, "y.exe"))
                .iter()
                .any(|x| x.rule == RULE_CRED_THEN_NET)
        );
        let mut late = net(7, "x.exe");
        late.ts += 300 * SEC;
        assert!(
            !b.observe(&late)
                .iter()
                .any(|x| x.rule == RULE_CRED_THEN_NET)
        );
    }

    #[test]
    fn an_unsigned_program_from_temp_connecting_out_is_medium_and_a_signed_one_is_not() {
        let img = "C:\\Users\\x\\AppData\\Local\\Temp\\t.exe";
        let run = |signer: Signer| {
            let mut a = AlertEngine::with_known(["t.exe".to_owned()]);
            a.set_signer(Box::new(move |_| signer));
            a.observe(&ev(
                Kind::Process,
                Op::Start,
                4,
                "t.exe",
                img,
                &[("ppid", json!(1))],
            ));
            a.observe(&net(4, "t.exe"))
        };
        let got = run(Signer::Unsigned);
        let al = got
            .iter()
            .find(|x| x.rule == RULE_UNSIGNED_TEMP_NET)
            .expect("fires");
        assert_eq!(
            al.severity,
            Severity::High,
            "medium raised one level for an unsigned program"
        );
        assert!(run(Signer::Trusted).is_empty());
        assert!(
            run(Signer::Unknown).is_empty(),
            "not looked up yet: no guess"
        );
    }

    #[test]
    fn a_late_signer_answer_corrects_an_alert_that_was_raised_without_it() {
        use std::sync::{Arc, Mutex};
        let answer = Arc::new(Mutex::new(Signer::Unknown));
        let a2 = Arc::clone(&answer);
        let mut a = AlertEngine::default();
        a.set_signer(Box::new(move |_| *a2.lock().unwrap()));
        a.observe(&ev(
            Kind::Process,
            Op::Start,
            8,
            "inst.exe",
            "C:\\Program Files\\X\\inst.exe",
            &[("ppid", json!(1))],
        ));
        let mut got = a.observe(&ev(
            Kind::Registry,
            Op::SetValue,
            8,
            "inst.exe",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[("value", json!("x"))],
        ));
        assert_eq!(got[0].severity, Severity::Medium);
        assert!(!a.refresh_signers(&mut got), "still unknown");
        *answer.lock().unwrap() = Signer::Trusted;
        assert!(a.refresh_signers(&mut got));
        assert_eq!(
            (got[0].severity, got[0].signer),
            (Severity::Low, Signer::Trusted)
        );
        assert!(!a.refresh_signers(&mut got), "settled");
    }

    #[test]
    fn events_that_arrive_slightly_out_of_order_do_not_reset_the_rate_window() {
        let mut a = AlertEngine::default();
        let mut fired = false;
        for i in 0..RANSOM_WRITES {
            let mut e = ev(
                Kind::File,
                Op::Write,
                9,
                "enc.exe",
                &format!("C:\\Users\\x\\Documents\\f{i}.txt"),
                &[],
            );
            // Every other event is a little older than the one before it (per-CPU buffers).
            e.ts += if i % 2 == 0 { 1_000 } else { -1_000 } + i64::from(i) * 100;
            fired |= !a.observe(&e).is_empty();
        }
        assert!(fired, "interleaved timestamps must not defeat the detector");
    }

    #[test]
    fn the_signer_moves_severity_one_level_and_clamps() {
        assert_eq!(adjust(Severity::Medium, Signer::Trusted), Severity::Low);
        assert_eq!(adjust(Severity::Info, Signer::Trusted), Severity::Info);
        assert_eq!(adjust(Severity::Medium, Signer::Unsigned), Severity::High);
        assert_eq!(adjust(Severity::High, Signer::Unsigned), Severity::High);
        assert_eq!(adjust(Severity::Medium, Signer::Signed), Severity::Medium);
        assert_eq!(adjust(Severity::Medium, Signer::Unknown), Severity::Medium);
    }

    #[test]
    fn the_allowlist_silences_one_program_for_one_rule_only() {
        let e = ev(
            Kind::Registry,
            Op::SetValue,
            7,
            "Steam.exe",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[("value", json!("Steam"))],
        );
        let mut a = AlertEngine::default();
        a.allow("steam.EXE", "persistence-run-key");
        assert!(rules_hit(&mut a, &e).is_empty());
        let mut other = e.clone();
        other.process = Some("other.exe".into());
        other.pid = 8;
        assert!(rules_hit(&mut a, &other).contains(&"persistence-run-key".to_owned()));
    }

    #[test]
    fn a_repeat_inside_the_quiet_period_is_suppressed() {
        let e = ev(
            Kind::Registry,
            Op::SetValue,
            7,
            "a.exe",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[("value", json!("a"))],
        );
        let mut a = AlertEngine::default();
        assert_eq!(a.observe(&e).len(), 1);
        assert!(a.observe(&e).is_empty());
        let mut later = e.clone();
        later.ts += 120 * SEC;
        assert_eq!(a.observe(&later).len(), 1);
    }

    #[test]
    fn our_own_session_being_stopped_is_a_high_alert_with_plain_words() {
        let mut a = AlertEngine::default();
        let al = a.external_stop(5);
        assert_eq!(
            (al.rule.as_str(), al.severity),
            (RULE_ETW_STOPPED, Severity::High)
        );
        let t = format!("{} {}", al.title, al.why).to_lowercase();
        assert!(!t.contains("malware") && !t.contains("virus"));
        assert!(al.to_json()["kind"] == "alert");
    }

    #[test]
    fn user_rules_load_and_apply() {
        let mut a = AlertEngine::default();
        let n = a.rule_count();
        a.add_rules(rules::parse("[[rule]]\nid='mine'\nseverity='low'\nkind='file'\nops=['Delete']\npath_any=['\\secret\\']\ntitle='{process} deleted {path}'\nwhy='because'\n").unwrap());
        assert_eq!(a.rule_count(), n + 1);
        let got = a.observe(&ev(
            Kind::File,
            Op::Delete,
            3,
            "x.exe",
            "C:\\secret\\a",
            &[],
        ));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].title, "x.exe deleted C:\\secret\\a");
    }

    /// Cost of the rules per event. Run: cargo test -p tracer-engine --release -- --ignored --nocapture rule_cost
    #[test]
    #[ignore]
    fn rule_cost_per_event() {
        let mut a = AlertEngine::default();
        let evs: Vec<Event> = (0..200_000u32)
            .map(|i| match i % 4 {
                0 => ev(
                    Kind::File,
                    Op::Read,
                    100 + i % 50,
                    "app.exe",
                    &format!("C:\\Users\\someone\\AppData\\Roaming\\app\\Cache\\f_{i}.dat"),
                    &[],
                ),
                1 => ev(
                    Kind::Registry,
                    Op::SetValue,
                    100 + i % 50,
                    "app.exe",
                    &format!(
                        "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Sub{}",
                        i % 100
                    ),
                    &[("value", json!("v"))],
                ),
                2 => ev(
                    Kind::Image,
                    Op::Load,
                    100 + i % 50,
                    "app.exe",
                    "C:\\Windows\\System32\\kernel32.dll",
                    &[],
                ),
                _ => ev(
                    Kind::File,
                    Op::Write,
                    100 + i % 50,
                    "app.exe",
                    &format!("C:\\Users\\someone\\Documents\\d{}.txt", i % 20),
                    &[],
                ),
            })
            .collect();
        let t = std::time::Instant::now();
        let mut n = 0;
        for e in &evs {
            n += a.observe(e).len();
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / evs.len() as f64;
        println!(
            "rule cost: {us:.3} us/event ({n} alerts, {} rules)",
            a.rule_count()
        );
    }
}
