//! Loaded modules per process, to turn stack addresses into `module.dll+0x1234`.
//!
//! Kept from the image load events; a process that was already running is read once from the system
//! when its first frame needs it. No symbol files and no downloads: module and offset only.

use crate::model::Event;
use crate::normalize::process::{EVT_IMAGE_LOAD, EVT_PROCESS_STOP, basename};
use etw_core::record::OwnedEvent;
use etw_core::tdh::Decoded;
use etw_core::winutil::snapshot_modules;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// Processes remembered; past that everything is forgotten and read again on demand.
const MAX_PROCESSES: usize = 512;
/// A frame outside every known module may be a new load whose event is still on its way: read the
/// process again, but not for every such frame.
const REREAD: Duration = Duration::from_secs(5);
/// Kernel addresses are left out: only the program's own frames are of use here.
const KERNEL_SPACE: u64 = 0xFFFF_0000_0000_0000;

#[derive(Debug, Default)]
struct Loaded {
    /// base -> (size, file name)
    by_base: BTreeMap<u64, (u64, String)>,
    read_at: Option<Instant>,
}

impl Loaded {
    fn describe(&self, address: u64) -> Option<String> {
        let (base, (size, name)) = self.by_base.range(..=address).next_back()?;
        (address - base < *size).then(|| format!("{name}+{:#x}", address - base))
    }
}

#[derive(Debug, Default)]
pub struct Modules {
    /// Set when the capture records stacks; otherwise nothing is tracked.
    pub enabled: bool,
    processes: HashMap<u32, Loaded>,
}

impl Modules {
    fn process(&mut self, pid: u32) -> &mut Loaded {
        if self.processes.len() >= MAX_PROCESSES && !self.processes.contains_key(&pid) {
            self.processes.clear();
        }
        self.processes.entry(pid).or_default()
    }

    pub fn add(&mut self, pid: u32, base: u64, size: u64, name: &str) {
        self.process(pid)
            .by_base
            .insert(base, (size, name.to_owned()));
    }

    /// Follows image loads and process exits. Unloads are ignored: a later load at the same address
    /// replaces the entry, and frames of the old module stay nameable.
    pub fn observe(&mut self, ev: &OwnedEvent, d: &Decoded) {
        if !self.enabled {
            return;
        }
        let Some(pid) = d.u64("ProcessID").and_then(|v| u32::try_from(v).ok()) else {
            return;
        };
        match ev.id() {
            EVT_IMAGE_LOAD => {
                if let (Some(base), Some(size), Some(image)) =
                    (d.u64("ImageBase"), d.u64("ImageSize"), d.str("ImageName"))
                {
                    self.add(pid, base, size, basename(image));
                }
            }
            EVT_PROCESS_STOP => {
                self.processes.remove(&pid);
            }
            _ => {}
        }
    }

    /// Replaces the raw addresses in `detail.stack` with names; does nothing without a stack.
    pub fn name_stack(&mut self, e: &mut Event) {
        let Some(Value::Array(raw)) = e.detail.get("stack") else {
            return;
        };
        let frames: Vec<u64> = raw
            .iter()
            .filter_map(Value::as_u64)
            .filter(|a| *a < KERNEL_SPACE)
            .collect();
        // Only kernel frames (reads and writes: ETW sends their user stack separately): say
        // nothing rather than an empty stack.
        if frames.is_empty() {
            e.detail.remove("stack");
            return;
        }
        let pid = e.pid;
        let known = |m: &Self, a: u64| m.processes.get(&pid).and_then(|l| l.describe(a));
        if frames.iter().any(|a| known(self, *a).is_none()) {
            self.read(pid);
        }
        let named: Vec<String> = frames
            .iter()
            .map(|&a| known(self, a).unwrap_or_else(|| format!("{a:#x}")))
            .collect();
        e.detail.insert("stack".into(), json!(named));
    }

    fn read(&mut self, pid: u32) {
        let recent = self
            .processes
            .get(&pid)
            .and_then(|l| l.read_at)
            .is_some_and(|t| t.elapsed() < REREAD);
        if recent {
            return;
        }
        for (base, size, name) in snapshot_modules(pid) {
            self.add(pid, base, size, &name);
        }
        self.process(pid).read_at = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Op};

    #[test]
    fn frames_become_module_and_offset_and_kernel_frames_are_dropped() {
        let mut m = Modules::default();
        // A PID that does not exist, so nothing is read from the system.
        let pid = u32::MAX - 3;
        m.add(pid, 0x1000, 0x100, "a.dll");
        let mut e = Event {
            ts: 0,
            pid,
            tid: 1,
            process: None,
            kind: Kind::File,
            op: Op::Read,
            path: None,
            detail: Default::default(),
            unresolved: false,
        };
        e.detail.insert(
            "stack".into(),
            json!([0x1010u64, 0x2000u64, 0xFFFF_F800_0000_0000u64]),
        );
        m.name_stack(&mut e);
        assert_eq!(e.detail["stack"], json!(["a.dll+0x10", "0x2000"]));
        e.detail
            .insert("stack".into(), json!([0xFFFF_F800_0000_0000u64]));
        m.name_stack(&mut e);
        assert!(!e.detail.contains_key("stack"));
    }
}
