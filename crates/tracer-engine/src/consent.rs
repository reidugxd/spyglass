//! Camera / microphone / location watcher (M8 step 2).
//!
//! Windows itself records which app last used each of these devices under
//! `...\CapabilityAccessManager\ConsentStore\{webcam,microphone,location}\<app>`: the values
//! `LastUsedTimeStart` / `LastUsedTimeStop` are rewritten when the app starts / stops using the device.
//! We watch those registry writes live and read the same keys READ-ONLY at startup for "recent use".
//! This is Windows' own record, not something Spyglass measures. Value DATA is not available on this
//! Windows build, so a live event only says "started" or "stopped" (by which value was written).

use crate::model::{Event, Kind, Op};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Device {
    Camera,
    Microphone,
    Location,
}

impl Device {
    pub const ALL: [Device; 3] = [Device::Camera, Device::Microphone, Device::Location];

    /// The ConsentStore subkey name.
    pub fn key(self) -> &'static str {
        match self {
            Device::Camera => "webcam",
            Device::Microphone => "microphone",
            Device::Location => "location",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Device::Camera => "the camera",
            Device::Microphone => "the microphone",
            Device::Location => "your location",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Device::Camera => "Camera",
            Device::Microphone => "Microphone",
            Device::Location => "Location",
        }
    }

    fn from_key(s: &str) -> Option<Device> {
        Device::ALL
            .into_iter()
            .find(|d| d.key().eq_ignore_ascii_case(s))
    }
}

/// One start or stop of device use.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsentUse {
    pub device: Device,
    /// The ConsentStore subkey as Windows names it (`#` still in place for non-packaged apps).
    pub subkey: String,
    /// A readable app name ("Zoom.exe", "Microsoft.WindowsCamera").
    pub app: String,
    pub started: bool,
    /// FILETIME.
    pub ts: i64,
}

impl ConsentUse {
    pub fn sentence(&self) -> String {
        format!(
            "{} {} using {}",
            self.app,
            if self.started { "started" } else { "stopped" },
            self.device.noun()
        )
    }
}

const MARK: &str = "\\capabilityaccessmanager\\consentstore\\";

/// A readable name out of a ConsentStore subkey. Non-packaged apps carry their full path with `#`
/// for `\` (`C:#Program Files#Zoom#bin#Zoom.exe`); packaged ones are `Publisher.App_hash`.
pub fn app_name(subkey: &str) -> String {
    if subkey.contains('#') {
        subkey.rsplit('#').next().unwrap_or(subkey).to_owned()
    } else {
        subkey.split('_').next().unwrap_or(subkey).to_owned()
    }
}

/// Splits `...\ConsentStore\<device>\[NonPackaged\]<app>` into the device and the app subkey.
fn split(path: &str) -> Option<(Device, String)> {
    let lower = path.to_ascii_lowercase();
    let at = lower.find(MARK)? + MARK.len();
    let rest = &path[at..];
    let mut parts = rest.splitn(2, '\\');
    let device = Device::from_key(parts.next()?)?;
    let tail = parts.next()?;
    let tail = match tail.split_once('\\') {
        Some((first, after)) if first.eq_ignore_ascii_case("NonPackaged") => after,
        _ => tail,
    };
    let app = tail.trim_end_matches('\\');
    (!app.is_empty() && !app.eq_ignore_ascii_case("NonPackaged")).then(|| (device, app.to_owned()))
}

/// Recognises a `SetValue` of `LastUsedTimeStart` / `LastUsedTimeStop` in the ConsentStore.
pub fn parse(e: &Event) -> Option<ConsentUse> {
    if e.kind != Kind::Registry || e.op != Op::SetValue {
        return None;
    }
    if e.detail.get("status").is_some_and(|s| {
        // A failed write changes nothing.
        s.as_str().is_some_and(|s| {
            u32::from_str_radix(s.trim_start_matches("0x"), 16).is_ok_and(|c| c >= 0xC000_0000)
        })
    }) {
        return None;
    }
    let value = e.detail.get("value")?.as_str()?;
    let started = if value.eq_ignore_ascii_case("LastUsedTimeStart") {
        true
    } else if value.eq_ignore_ascii_case("LastUsedTimeStop") {
        false
    } else {
        return None;
    };
    let (device, subkey) = split(e.path.as_deref()?)?;
    Some(ConsentUse {
        device,
        app: app_name(&subkey),
        subkey,
        started,
        ts: e.ts,
    })
}

/// What Windows last recorded for one app and device (start-up history).
#[derive(Debug, Clone, PartialEq)]
pub struct Recent {
    pub device: Device,
    pub app: String,
    pub subkey: String,
    /// FILETIME of the last start / stop (0 = never recorded).
    pub start: u64,
    pub stop: u64,
}

impl Recent {
    /// Windows recorded a Start and no later Stop. That is NOT "in use now": apps that crashed or
    /// were killed leave exactly this behind, and Windows never cleans it up. Only a live
    /// `LastUsedTimeStart` write seen during this session counts as in use.
    pub fn no_stop_recorded(&self) -> bool {
        self.start > 0 && self.start > self.stop
    }
}

const STORE: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";

/// Builds the history from two read-only lookups (so tests need no registry).
pub fn history_with(
    subkeys: impl Fn(&str) -> Vec<String>,
    qword: impl Fn(&str, &str) -> Option<u64>,
) -> Vec<Recent> {
    let mut out = Vec::new();
    for device in Device::ALL {
        let base = format!("{STORE}\\{}", device.key());
        let mut apps: Vec<String> = subkeys(&base)
            .into_iter()
            .filter(|n| !n.eq_ignore_ascii_case("NonPackaged"))
            .map(|n| format!("{base}\\{n}"))
            .collect();
        apps.extend(
            subkeys(&format!("{base}\\NonPackaged"))
                .into_iter()
                .map(|n| format!("{base}\\NonPackaged\\{n}")),
        );
        for key in apps {
            let start = qword(&key, "LastUsedTimeStart").unwrap_or(0);
            let stop = qword(&key, "LastUsedTimeStop").unwrap_or(0);
            if start == 0 && stop == 0 {
                continue;
            }
            let subkey = key.rsplit('\\').next().unwrap_or(&key).to_owned();
            out.push(Recent {
                device,
                app: app_name(&subkey),
                subkey,
                start,
                stop,
            });
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.start.max(r.stop)));
    out
}

/// Reads the current user's history from the registry (READ-ONLY).
pub fn read_history() -> Vec<Recent> {
    use etw_core::regread::{Hive, qword, subkeys};
    history_with(
        |p| subkeys(Hive::CurrentUser, p),
        |p, n| qword(Hive::CurrentUser, p, n),
    )
}

/// Who is using what right now, built from the start-up history and the live writes.
#[derive(Debug, Default)]
pub struct ConsentTracker {
    active: HashMap<(Device, String), ConsentUse>,
    recent: Vec<Recent>,
}

impl ConsentTracker {
    /// The start-up history is "recent use" only; it never makes anything "in use".
    pub fn set_history(&mut self, recent: Vec<Recent>) {
        self.recent = recent;
    }

    pub fn recent(&self) -> &[Recent] {
        &self.recent
    }

    /// Feeds one event; returns the start/stop it represents, if any.
    pub fn observe(&mut self, e: &Event) -> Option<ConsentUse> {
        let u = parse(e)?;
        let key = (u.device, u.subkey.to_ascii_lowercase());
        if u.started {
            self.active.insert(key, u.clone());
        } else {
            self.active.remove(&key);
        }
        Some(u)
    }

    /// Devices in use now, with the apps using them, in a stable order.
    pub fn active(&self) -> Vec<&ConsentUse> {
        let mut v: Vec<&ConsentUse> = self.active.values().collect();
        v.sort_by(|a, b| (a.device, &a.app).cmp(&(b.device, &b.app)));
        v
    }

    pub fn clear_live(&mut self) {
        self.active.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn set(path: &str, value: &str, status: Option<&str>) -> Event {
        let mut detail = Map::new();
        detail.insert("value".into(), json!(value));
        if let Some(s) = status {
            detail.insert("status".into(), json!(s));
        }
        Event {
            ts: 7,
            pid: 9,
            tid: 0,
            process: Some("svchost.exe".into()),
            kind: Kind::Registry,
            op: Op::SetValue,
            path: Some(path.into()),
            detail,
            unresolved: false,
        }
    }

    const ROOT: &str =
        "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";

    #[test]
    fn names_come_from_the_subkey() {
        assert_eq!(app_name("C:#Program Files#Zoom#bin#Zoom.exe"), "Zoom.exe");
        assert_eq!(
            app_name("Microsoft.WindowsCamera_8wekyb3d8bbwe"),
            "Microsoft.WindowsCamera"
        );
    }

    #[test]
    fn a_nonpackaged_start_and_stop_are_recognised() {
        let p = format!("{ROOT}\\webcam\\NonPackaged\\C:#Apps#Zoom.exe");
        let s = parse(&set(&p, "LastUsedTimeStart", None)).unwrap();
        assert_eq!(s.device, Device::Camera);
        assert_eq!(s.app, "Zoom.exe");
        assert!(s.started);
        assert_eq!(s.sentence(), "Zoom.exe started using the camera");
        let t = parse(&set(&p, "LastUsedTimeStop", Some("0x0"))).unwrap();
        assert!(!t.started);
    }

    #[test]
    fn packaged_apps_and_other_devices() {
        let p = format!("{ROOT}\\microphone\\Contoso.Chat_abc123");
        let u = parse(&set(&p, "LastUsedTimeStart", None)).unwrap();
        assert_eq!(
            (u.device, u.app.as_str()),
            (Device::Microphone, "Contoso.Chat")
        );
        let l = format!("{ROOT}\\location\\NonPackaged\\C:#x#Maps.exe");
        assert_eq!(
            parse(&set(&l, "LastUsedTimeStop", None)).unwrap().device,
            Device::Location
        );
    }

    #[test]
    fn negatives() {
        let p = format!("{ROOT}\\webcam\\NonPackaged\\C:#Apps#Zoom.exe");
        assert!(parse(&set(&p, "Value", None)).is_none(), "other value");
        assert!(
            parse(&set(&p, "LastUsedTimeStart", Some("0xC0000022"))).is_none(),
            "failed write"
        );
        assert!(
            parse(&set(&format!("{ROOT}\\webcam"), "LastUsedTimeStart", None)).is_none(),
            "no app"
        );
        assert!(
            parse(&set(
                &format!("{ROOT}\\bluetooth\\X"),
                "LastUsedTimeStart",
                None
            ))
            .is_none(),
            "other capability"
        );
        assert!(
            parse(&set(
                "HKCU\\Software\\Other\\webcam\\X",
                "LastUsedTimeStart",
                None
            ))
            .is_none()
        );
        let mut e = set(&p, "LastUsedTimeStart", None);
        e.op = Op::OpenKey;
        assert!(parse(&e).is_none(), "not a SetValue");
    }

    #[test]
    fn the_tracker_follows_start_and_stop() {
        let mut t = ConsentTracker::default();
        let p = format!("{ROOT}\\webcam\\NonPackaged\\C:#Apps#Zoom.exe");
        assert!(t.observe(&set(&p, "LastUsedTimeStart", None)).is_some());
        assert_eq!(t.active().len(), 1);
        t.observe(&set(&p, "LastUsedTimeStop", None));
        assert!(t.active().is_empty());
    }

    #[test]
    fn history_is_built_from_lookups_and_flags_entries_without_a_stop() {
        let subs = |p: &str| -> Vec<String> {
            if p.ends_with("\\webcam") {
                vec!["NonPackaged".into(), "Pkg.Cam_x".into()]
            } else if p.ends_with("\\webcam\\NonPackaged") {
                vec!["C:#a#Zoom.exe".into()]
            } else {
                vec![]
            }
        };
        let q = |p: &str, n: &str| -> Option<u64> {
            match (p.rsplit('\\').next().unwrap(), n) {
                ("Pkg.Cam_x", "LastUsedTimeStart") => Some(100),
                ("Pkg.Cam_x", "LastUsedTimeStop") => Some(200),
                ("C:#a#Zoom.exe", "LastUsedTimeStart") => Some(300),
                ("C:#a#Zoom.exe", "LastUsedTimeStop") => Some(0),
                _ => None,
            }
        };
        let h = history_with(subs, q);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].app, "Zoom.exe");
        assert!(h[0].no_stop_recorded());
        assert!(!h[1].no_stop_recorded());
        let mut t = ConsentTracker::default();
        t.set_history(h);
        assert!(t.active().is_empty(), "history alone is never \"in use\"");
        assert_eq!(t.recent().len(), 2);
    }

    fn history_with_stale_entries(n: u64) -> Vec<Recent> {
        (0..n)
            .map(|i| Recent {
                device: Device::Camera,
                app: format!("App{i}.exe"),
                subkey: format!("C:#x#App{i}.exe"),
                start: 1_000 + i,
                stop: 0,
            })
            .collect()
    }

    #[test]
    fn no_live_use_means_nothing_is_in_use_even_with_many_stale_history_entries() {
        let mut t = ConsentTracker::default();
        t.set_history(history_with_stale_entries(15));
        assert!(t.active().is_empty());
        assert_eq!(t.recent().len(), 15);
    }

    #[test]
    fn one_live_start_is_in_use_and_stale_entries_stay_out() {
        let mut t = ConsentTracker::default();
        t.set_history(history_with_stale_entries(15));
        let p = format!("{ROOT}\\webcam\\NonPackaged\\C:#Apps#Zoom.exe");
        t.observe(&set(&p, "LastUsedTimeStart", None));
        let a = t.active();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].app, "Zoom.exe");
    }

    #[test]
    fn a_stale_entry_is_flagged_but_never_live() {
        let r = &history_with_stale_entries(1)[0];
        assert!(r.no_stop_recorded());
        let done = Recent {
            stop: 5_000,
            ..r.clone()
        };
        assert!(!done.no_stop_recorded());
    }

    #[test]
    fn start_then_stop_ends_the_use_and_a_restart_begins_it_again() {
        let mut t = ConsentTracker::default();
        let p = format!("{ROOT}\\webcam\\NonPackaged\\C:#Apps#Zoom.exe");
        t.observe(&set(&p, "LastUsedTimeStart", None));
        t.observe(&set(&p, "LastUsedTimeStop", None));
        assert!(t.active().is_empty());
        t.observe(&set(&p, "LastUsedTimeStart", None));
        assert_eq!(t.active().len(), 1);
    }
}
