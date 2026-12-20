//! What the view layer learns from the event stream beyond the table (M8): which remote hosts each
//! program talked to (the "Internet" view), megabytes written per program (4.4), and the alerts the
//! rules raise. Updated once per event with a few hash lookups; read by the front ends as small
//! snapshots.

use crate::digest::{Digest, Feed, FeedItem, Report};
use std::collections::HashMap;
use tracer_engine::alerts::{Alert, AlertEngine};
use tracer_engine::consent::{ConsentTracker, ConsentUse, Recent};
use tracer_engine::model::{Event, Kind, Op};

/// Alerts kept (oldest dropped first).
const ALERT_CAP: usize = 500;
/// Remote hosts kept per program (the busiest survive).
const REMOTE_CAP: usize = 500;

/// One remote host a program talked to.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Remote {
    /// The domain when the program's DNS lookups named it, else the IP.
    pub host: String,
    pub ip: String,
    pub country: Option<String>,
    pub org: Option<String>,
    pub bytes_up: u64,
    pub bytes_down: u64,
    pub first_seen: i64,
    pub last_seen: i64,
    pub connections: u32,
}

#[derive(Default)]
pub struct Insights {
    engine: AlertEngine,
    alerts: Vec<Alert>,
    alert_gen: u64,
    /// program (lowercase) -> display name, hosts
    net: HashMap<String, (String, HashMap<String, Remote>)>,
    written: HashMap<String, (String, u64)>,
    consent: ConsentTracker,
    /// Starts and stops seen live since the last [`Insights::take_consent_events`] (for toasts).
    consent_pending: Vec<ConsentUse>,
    consent_gen: u64,
    feed: Feed,
    digest: Digest,
}

impl Insights {
    pub fn with_known(known: impl IntoIterator<Item = String>) -> Self {
        Insights {
            engine: AlertEngine::with_known(known),
            ..Insights::default()
        }
    }

    pub fn observe(&mut self, e: &Event) {
        self.feed.observe(e);
        self.digest.observe(e);
        match (e.kind, e.op) {
            (Kind::Network, _) => self.observe_net(e),
            (Kind::Registry, Op::SetValue) => {
                if let Some(u) = self.consent.observe(e) {
                    if u.started {
                        self.digest.note_device_use(&u.sentence());
                    }
                    self.consent_pending.push(u);
                    self.consent_gen += 1;
                }
            }
            (Kind::File, Op::Write) => {
                if let (Some(p), Some(n)) = (
                    e.process.as_deref(),
                    e.detail.get("size").and_then(|v| v.as_u64()),
                ) {
                    let ent = self
                        .written
                        .entry(p.to_ascii_lowercase())
                        .or_insert_with(|| (p.to_owned(), 0));
                    ent.1 += n;
                }
            }
            _ => {}
        }
        let raised = self.engine.observe(e);
        self.push_alerts(raised);
    }

    fn push_alerts(&mut self, raised: Vec<Alert>) {
        if !raised.is_empty() {
            self.alerts.extend(raised);
            if self.alerts.len() > ALERT_CAP {
                let drop = self.alerts.len() - ALERT_CAP;
                self.alerts.drain(..drop);
            }
            self.alert_gen += 1;
        }
    }

    /// The activity feed, newest first (plain data: the front end words it).
    pub fn feed(&self) -> Vec<FeedItem> {
        self.feed.items()
    }

    /// "Check an app": start counting what happens from `ts` on (resets the previous report).
    pub fn digest_start(&mut self, ts: i64, targets: &[String]) {
        self.digest.start(ts, targets);
    }

    /// Applies late signer answers to alerts already raised; true when one changed.
    pub fn refresh_signers(&mut self) -> bool {
        let changed = self.engine.refresh_signers(&mut self.alerts);
        if changed {
            self.alert_gen += 1;
        }
        changed
    }

    pub fn digest_stop(&mut self) {
        self.digest.stop();
    }

    pub fn digest_active(&self) -> bool {
        self.digest.is_active()
    }

    pub fn digest_started(&self) -> i64 {
        self.digest.started()
    }

    pub fn report(&self) -> Report {
        self.digest.report(&self.alerts)
    }

    /// Our recording session was stopped by someone else: a high alert.
    pub fn external_stop(&mut self, ts: i64) {
        let a = self.engine.external_stop(ts);
        self.push_alerts(vec![a]);
    }

    /// User rules (`%APPDATA%\Spyglass\rules\*.toml`); a rule with a built-in's id replaces it.
    pub fn add_rules(&mut self, rules: Vec<tracer_engine::rules::Rule>) {
        self.engine.add_rules(rules);
    }

    pub fn allow(&mut self, process: &str, rule: &str) {
        self.engine.allow(process, rule);
    }

    pub fn set_signer(&mut self, f: tracer_engine::alerts::SignerFn) {
        self.engine.set_signer(f);
    }

    fn observe_net(&mut self, e: &Event) {
        let Some(proc_name) = e.process.as_deref() else {
            return;
        };
        let ip = e
            .detail
            .get("remote_ip")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if ip.is_empty() || e.detail.contains_key("local_network") {
            return;
        }
        let host = e
            .detail
            .get("domain")
            .and_then(|v| v.as_str())
            .unwrap_or(ip)
            .to_owned();
        let prog = self
            .net
            .entry(proc_name.to_ascii_lowercase())
            .or_insert_with(|| (proc_name.to_owned(), HashMap::new()));
        if prog.1.len() >= REMOTE_CAP && !prog.1.contains_key(&host) {
            return;
        }
        let r = prog.1.entry(host.clone()).or_insert_with(|| Remote {
            host,
            ip: ip.to_owned(),
            first_seen: e.ts,
            ..Remote::default()
        });
        r.last_seen = r.last_seen.max(e.ts);
        r.first_seen = r.first_seen.min(e.ts);
        if r.country.is_none() {
            r.country = e
                .detail
                .get("country")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        if r.org.is_none() {
            r.org = e
                .detail
                .get("org")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        let bytes = e.detail.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0);
        match e.op {
            Op::Send => r.bytes_up += bytes,
            Op::Recv => r.bytes_down += bytes,
            Op::Connect | Op::Accept => r.connections += 1,
            _ => {}
        }
    }

    /// Windows' own camera / microphone / location record, read at start-up (read-only).
    pub fn set_consent_history(&mut self, recent: Vec<Recent>) {
        self.consent.set_history(recent);
        self.consent_gen += 1;
    }

    /// Who is using a device right now, per Windows' record plus live writes.
    pub fn consent_active(&self) -> Vec<ConsentUse> {
        self.consent.active().into_iter().cloned().collect()
    }

    pub fn consent_recent(&self) -> &[Recent] {
        self.consent.recent()
    }

    pub fn consent_generation(&self) -> u64 {
        self.consent_gen
    }

    /// Live starts/stops not yet shown as a toast.
    pub fn take_consent_events(&mut self) -> Vec<ConsentUse> {
        std::mem::take(&mut self.consent_pending)
    }

    /// The Internet view: for each program, its remote hosts, busiest first.
    pub fn internet(&self) -> Vec<(String, Vec<Remote>)> {
        let mut v: Vec<(String, Vec<Remote>)> = self
            .net
            .values()
            .map(|(name, hosts)| {
                let mut h: Vec<Remote> = hosts.values().cloned().collect();
                h.sort_by(|a, b| {
                    (b.bytes_up + b.bytes_down)
                        .cmp(&(a.bytes_up + a.bytes_down))
                        .then_with(|| a.host.cmp(&b.host))
                });
                (name.clone(), h)
            })
            .collect();
        v.sort_by_key(|(n, h)| {
            (
                std::cmp::Reverse(h.iter().map(|r| r.bytes_up + r.bytes_down).sum::<u64>()),
                n.to_ascii_lowercase(),
            )
        });
        v
    }

    /// Bytes written per program, biggest first (4.4).
    pub fn written(&self) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = self.written.values().cloned().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    pub fn alerts(&self) -> &[Alert] {
        &self.alerts
    }

    /// Bumped whenever an alert is added (cheap change detection for the UI).
    pub fn alert_generation(&self) -> u64 {
        self.alert_gen
    }

    pub fn take_new_known(&mut self) -> Vec<String> {
        self.engine.take_new_known()
    }

    pub fn known_len(&self) -> usize {
        self.engine.known_len()
    }

    pub fn forget_known(&mut self) {
        self.engine.forget_known();
    }

    pub fn clear(&mut self) {
        self.alerts.clear();
        self.feed.clear();
        self.net.clear();
        self.written.clear();
        self.alert_gen += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn net(op: Op, host: &str, bytes: u64) -> Event {
        let mut d = Map::new();
        d.insert("remote_ip".into(), json!("1.2.3.4"));
        d.insert("domain".into(), json!(host));
        d.insert("country".into(), json!("US"));
        if bytes > 0 {
            d.insert("bytes".into(), json!(bytes));
        }
        Event {
            ts: 10,
            pid: 1,
            tid: 0,
            process: Some("Zoom.exe".into()),
            kind: Kind::Network,
            op,
            path: Some(format!("{host}:443")),
            detail: d,
            unresolved: false,
        }
    }

    #[test]
    fn the_internet_view_sums_bytes_per_host_and_counts_connections() {
        let mut i = Insights::default();
        i.observe(&net(Op::Connect, "zoom.us", 0));
        i.observe(&net(Op::Send, "zoom.us", 100));
        i.observe(&net(Op::Recv, "zoom.us", 900));
        i.observe(&net(Op::Recv, "cdn.zoom.us", 50));
        let v = i.internet();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, "Zoom.exe");
        assert_eq!(v[0].1[0].host, "zoom.us");
        assert_eq!(
            (
                v[0].1[0].bytes_up,
                v[0].1[0].bytes_down,
                v[0].1[0].connections
            ),
            (100, 900, 1)
        );
        assert_eq!(v[0].1[0].country.as_deref(), Some("US"));
        assert_eq!(i.alerts().len(), 1, "the first connection raised an alert");
    }

    #[test]
    fn written_bytes_sum_per_program() {
        let mut i = Insights::default();
        let mut w = Event {
            ts: 1,
            pid: 2,
            tid: 0,
            process: Some("A.exe".into()),
            kind: Kind::File,
            op: Op::Write,
            path: Some("C:\\x".into()),
            detail: Map::new(),
            unresolved: false,
        };
        w.detail.insert("size".into(), json!(4096));
        i.observe(&w);
        i.observe(&w);
        assert_eq!(i.written(), vec![("A.exe".to_owned(), 8192)]);
    }

    #[test]
    fn consent_writes_become_active_use_and_pending_events() {
        let mut ins = Insights::default();
        let mut detail = Map::new();
        detail.insert("value".into(), json!("LastUsedTimeStart"));
        let e = Event {
            ts: 5,
            pid: 1,
            tid: 0,
            process: Some("svchost.exe".into()),
            kind: Kind::Registry,
            op: Op::SetValue,
            path: Some(
                "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\webcam\\NonPackaged\\C:#a#Zoom.exe"
                    .into(),
            ),
            detail,
            unresolved: false,
        };
        ins.observe(&e);
        assert_eq!(ins.consent_active().len(), 1);
        let pending = ins.take_consent_events();
        assert_eq!(pending.len(), 1);
        assert!(ins.take_consent_events().is_empty());
        assert_eq!(pending[0].sentence(), "Zoom.exe started using the camera");
    }

    /// Cost of everything `Insights::observe` does per event (rules, feed, digest, consent, net).
    /// Run: cargo test -p tracer-view --release -- --ignored --nocapture observe_cost
    #[test]
    #[ignore]
    fn observe_cost_per_event() {
        let mut ins = Insights::default();
        ins.digest_start(0, &[]);
        let evs: Vec<Event> = (0..400_000u32)
            .map(|i| {
                let (kind, op, path) = match i % 5 {
                    0 => (
                        Kind::File,
                        Op::Read,
                        format!("C:\\Users\\x\\AppData\\Roaming\\app\\Cache\\f_{i}.dat"),
                    ),
                    1 => (
                        Kind::File,
                        Op::Write,
                        format!("C:\\Users\\x\\Documents\\d{}.txt", i % 30),
                    ),
                    2 => (
                        Kind::Registry,
                        Op::SetValue,
                        format!("HKCU\\Software\\App\\Sub{}", i % 50),
                    ),
                    3 => (
                        Kind::Image,
                        Op::Load,
                        "C:\\Windows\\System32\\kernel32.dll".to_owned(),
                    ),
                    _ => (
                        Kind::Registry,
                        Op::OpenKey,
                        format!("HKLM\\SOFTWARE\\X\\Y{}", i % 200),
                    ),
                };
                let mut detail = Map::new();
                detail.insert("value".into(), json!("v"));
                Event {
                    ts: i64::from(i),
                    pid: 100 + i % 40,
                    tid: 0,
                    process: Some("app.exe".into()),
                    kind,
                    op,
                    path: Some(path),
                    detail,
                    unresolved: false,
                }
            })
            .collect();
        let t = std::time::Instant::now();
        for e in &evs {
            ins.observe(e);
        }
        println!(
            "observe cost: {:.3} us/event",
            t.elapsed().as_secs_f64() * 1e6 / evs.len() as f64
        );
    }
}
