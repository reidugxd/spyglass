//! Behavior alerts (M8). A rule looks at normalized events (and a little remembered state) and may
//! raise an [`Alert`]. WORDING RULE: an alert says something is UNUSUAL and why it might matter; it
//! never says "malware" or "safe". Every rule that maps to MITRE ATT&CK carries its id.
//!
//! This is the pure core (no I/O, no threads): the view layer feeds it every event and shows what it
//! raises. Step 1 has one rule (a program's first internet connection); step 3 adds the rest.

use crate::model::{Event, Kind, Op};
use std::collections::HashSet;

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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub id: u64,
    /// FILETIME of the event that raised it.
    pub ts: i64,
    pub rule: &'static str,
    /// MITRE ATT&CK technique id, when the rule maps to one.
    pub attack: Option<&'static str>,
    pub severity: Severity,
    pub title: String,
    /// What happened and why it might matter, in plain words.
    pub why: String,
    pub pid: u32,
    pub process: Option<String>,
}

pub const RULE_FIRST_INTERNET: &str = "first-internet-connection";

#[derive(Default)]
pub struct AlertEngine {
    next_id: u64,
    /// Programs (lowercase image names) that have connected to the internet before.
    known_net: HashSet<String>,
    /// Programs added since the last [`AlertEngine::take_new_known`].
    new_known: Vec<String>,
}

impl AlertEngine {
    pub fn with_known(known: impl IntoIterator<Item = String>) -> Self {
        AlertEngine {
            known_net: known.into_iter().map(|s| s.to_ascii_lowercase()).collect(),
            ..AlertEngine::default()
        }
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

    fn alert(
        &mut self,
        e: &Event,
        rule: &'static str,
        severity: Severity,
        title: String,
        why: String,
    ) -> Alert {
        self.next_id += 1;
        Alert {
            id: self.next_id,
            ts: e.ts,
            rule,
            attack: None,
            severity,
            title,
            why,
            pid: e.pid,
            process: e.process.clone(),
        }
    }

    /// Looks at one event; returns the alerts it raises.
    pub fn observe(&mut self, e: &Event) -> Vec<Alert> {
        let mut out = Vec::new();
        if e.kind == Kind::Network
            && e.op == Op::Connect
            && !e.detail.contains_key("failed")
            && !e.detail.contains_key("local_network")
            && let Some(name) = e.process.as_deref()
            && self.known_net.insert(name.to_ascii_lowercase())
        {
            self.new_known.push(name.to_ascii_lowercase());
            let to = e.path.as_deref().unwrap_or("the internet");
            out.push(self.alert(
                e,
                RULE_FIRST_INTERNET,
                Severity::Low,
                format!("{name} connected to the internet for the first time"),
                format!(
                    "Spyglass had not seen {name} use the internet before. It connected to {to}. Most programs do this legitimately (updates, sign-in); it is worth a look only if you did not expect {name} to be online."
                ),
            ));
        }
        out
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
}
