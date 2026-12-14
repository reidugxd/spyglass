//! Synthetic events (`--synthetic <EPS>`, `--preload <N>`): a deterministic generator with the
//! shape of a real trace (a few chatty processes, heavy path reuse, about 7 % failures), so the
//! window can be tried and measured without admin rights or ETW.

use serde_json::{Map, Value, json};
use tracer_engine::model::{Event, Kind, Op};

const PROCS: [(&str, u32); 14] = [
    ("chrome.exe", 11_204),
    ("explorer.exe", 4_812),
    ("svchost.exe", 1_036),
    ("Discord.exe", 9_876),
    ("MsMpEng.exe", 3_440),
    ("Code.exe", 15_320),
    ("notepad.exe", 7_208),
    ("SearchIndexer.exe", 5_912),
    ("rustc.exe", 20_448),
    ("cargo.exe", 20_112),
    ("dwm.exe", 1_208),
    ("OneDrive.exe", 8_124),
    ("steam.exe", 13_652),
    ("System", 4),
];
const DIRS: [&str; 8] = [
    r"C:\Users\someone\AppData\Roaming\discord\Cache",
    r"C:\Users\someone\AppData\Local\Google\Chrome\User Data\Default",
    r"C:\Windows\System32",
    r"C:\Windows\WinSxS",
    r"C:\Program Files\Microsoft VS Code\resources\app",
    r"C:\Users\someone\source\repos\spyglass\target\release\deps",
    r"C:\ProgramData\Microsoft\Windows Defender\Scans",
    r"C:\Users\someone\AppData\Local\Temp",
];
const KEYS: [&str; 6] = [
    r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer",
    r"HKLM\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters",
    r"HKCU\Software\Classes\CLSID",
    r"HKLM\SOFTWARE\Policies\Microsoft\Windows",
    r"HKCU\Software\Valve\Steam",
];

/// Indices into the process table used by the demo.
pub const DISCORD: usize = 3;
pub const STEAM: usize = 12;

pub struct Gen {
    state: u64,
}

impl Gen {
    pub fn new(seed: u64) -> Self {
        Gen { state: seed | 1 }
    }

    fn next(&mut self) -> u64 {
        // xorshift64*
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..n` skewed towards 0 (a few hot paths, a long tail).
    fn skewed(&mut self, n: u64) -> u64 {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((u * u * u) * n as f64) as u64
    }

    /// An event at `ts` (FILETIME) by process number `p` of the table.
    pub fn event_at(&mut self, ts: i64, p: usize) -> Event {
        self.event_for(ts, p)
    }

    /// An event at `ts` by a process chosen with the same skew as [`Gen::event`].
    pub fn next_event_at(&mut self, ts: i64) -> Event {
        let p = self.skewed(PROCS.len() as u64) as usize;
        self.event_for(ts, p)
    }

    /// A process other than the two demo targets.
    pub fn other_process(&mut self) -> usize {
        loop {
            let p = (self.next() % PROCS.len() as u64) as usize;
            if p != DISCORD && p != STEAM {
                return p;
            }
        }
    }

    fn event_for(&mut self, ts: i64, p: usize) -> Event {
        let (proc, pid) = PROCS[p % PROCS.len()];
        let r = self.next() % 100;
        let (kind, op, path) = if r < 44 {
            let op = [
                Op::Open,
                Op::Read,
                Op::Read,
                Op::Write,
                Op::Create,
                Op::Delete,
            ][(self.next() % 6) as usize];
            let dir = DIRS[self.skewed(DIRS.len() as u64) as usize];
            let f = self.skewed(20_000);
            (Kind::File, op, format!(r"{dir}\f_{f:05x}.dat"))
        } else if r < 88 {
            let op = [
                Op::OpenKey,
                Op::OpenKey,
                Op::OpenKey,
                Op::SetValue,
                Op::CreateKey,
            ][(self.next() % 5) as usize];
            let key = KEYS[self.skewed(KEYS.len() as u64) as usize];
            let sub = self.skewed(900);
            (Kind::Registry, op, format!(r"{key}\Sub{sub}"))
        } else if r < 98 {
            let dll = self.skewed(600);
            (
                Kind::Image,
                Op::Load,
                format!(r"C:\Windows\System32\mod{dll:03}.dll"),
            )
        } else {
            (
                Kind::Process,
                Op::Start,
                format!(r"C:\Program Files\App{}\app.exe", self.next() % 50),
            )
        };
        let mut detail = Map::new();
        match kind {
            Kind::File | Kind::Registry => {
                let s = self.next() % 100;
                let (code, name) = match s {
                    0..=4 => ("0xc0000034", "OBJECT_NAME_NOT_FOUND"),
                    5..=6 => ("0xc0000022", "ACCESS_DENIED"),
                    _ => ("0x00000000", "SUCCESS"),
                };
                detail.insert("status".into(), json!(code));
                detail.insert("status_name".into(), json!(name));
                if matches!(op, Op::Read | Op::Write) {
                    detail.insert("offset".into(), Value::from(self.next() % 1_048_576));
                    detail.insert("size".into(), Value::from(4096u64));
                }
                if op == Op::SetValue {
                    detail.insert("value".into(), json!("Setting"));
                    detail.insert("value_type".into(), json!("REG_DWORD"));
                }
            }
            Kind::Process => {
                detail.insert("ppid".into(), Value::from(4_812u64));
            }
            _ => {}
        }
        let unresolved = self.next().is_multiple_of(50);
        Event {
            ts,
            pid,
            tid: pid + 4,
            process: Some(proc.to_owned()),
            kind,
            op,
            path: (!unresolved).then_some(path),
            detail,
            unresolved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generator_is_deterministic_and_realistic() {
        let (mut a, mut b) = (Gen::new(7), Gen::new(7));
        let (ea, eb): (Vec<_>, Vec<_>) = (0..2000)
            .map(|i| (a.next_event_at(i), b.next_event_at(i)))
            .unzip();
        assert_eq!(ea, eb);
        let fails = ea
            .iter()
            .filter(|e| e.detail.get("status").is_some_and(|s| s != "0x00000000"))
            .count();
        assert!((60..260).contains(&fails), "{fails} failures in 2000");
        let distinct: std::collections::HashSet<_> =
            ea.iter().filter_map(|e| e.path.as_deref()).collect();
        assert!(
            distinct.len() < 1600,
            "paths are reused: {}",
            distinct.len()
        );
    }
}
