//! Live behavior-alert tests (need an elevated terminal, so `#[ignore]`):
//!
//! ```text
//! cargo test -p tracer-engine --test live_alerts -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Only harmless actions: a `Run` value named `SpyglassTest` (created and deleted at once, it points
//! at `cmd.exe /c exit`) and a renamed copy of `whoami.exe` in %TEMP% (runs and exits). Nothing under
//! Defender, no browser profile, no credential file is touched. Everything is cleaned up.

use etw_core::consumer::EventStream;
use etw_core::elevation::{current_user_sid, is_elevated};
use etw_core::provider::{KERNEL_PROCESS, KERNEL_REGISTRY, Provider, process_kw};
use etw_core::session::{SessionConfig, stop_session_by_name};
use etw_core::trace::LiveTrace;
use etw_core::winutil::{DosDevices, snapshot_processes};
use std::time::Duration;
use tracer_engine::alerts::{Alert, AlertEngine};
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::Event;
use tracer_engine::pipeline::{Output, Sink, Worker, WorkerConfig, run};
use tracer_engine::state::State;
use windows::Win32::System::Registry::*;
use windows::core::PCWSTR;

#[derive(Default)]
struct Collect(Vec<Event>);
impl Sink for Collect {
    fn emit(&mut self, o: Output) {
        if let Output::Event(e) = o {
            self.0.push(e);
        }
    }
    fn idle(&mut self) {}
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn alerts_for(tag: &str, workload: impl FnOnce()) -> Vec<Alert> {
    assert!(is_elevated().unwrap(), "run from an elevated terminal");
    let name = format!("Spyglass-M8-{tag}-{}", std::process::id());
    let cfg = SessionConfig::new(name.clone());
    let stream = EventStream {
        budget_bytes: 256 * 1024 * 1024,
        forward: vec![KERNEL_REGISTRY.guid, KERNEL_PROCESS.guid],
        exclude_pid: 0,
    };
    let providers = [
        Provider {
            keywords: process_kw::PROCESS,
            ..KERNEL_PROCESS
        },
        KERNEL_REGISTRY,
    ];
    let (mut trace, rx) = LiveTrace::start_streaming(&cfg, &providers, &stream).unwrap();
    let mut state = State::new(DosDevices::load()).with_user_sid(current_user_sid().unwrap());
    state.processes.seed(snapshot_processes().unwrap());
    let worker = std::thread::spawn(move || {
        let mut w = Worker::new(
            WorkerConfig {
                filter: ProcFilter::default(),
                ..WorkerConfig::default()
            },
            state,
        );
        let mut sink = Collect::default();
        run(&rx, &mut w, &mut sink);
        sink.0
    });
    workload();
    std::thread::sleep(Duration::from_millis(2500));
    trace.shutdown().unwrap();
    let events = worker.join().unwrap();
    assert!(stop_session_by_name(&name).unwrap().is_none());
    let mut engine = AlertEngine::default();
    events.iter().flat_map(|e| engine.observe(e)).collect()
}

#[test]
#[ignore = "needs an elevated terminal"]
fn a_run_value_is_a_persistence_alert_and_is_cleaned_up() {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let got = alerts_for("runkey", || {
        let mut base = HKEY::default();
        // SAFETY: plain registry calls with NUL-terminated wide strings that outlive them; the
        // handles are closed; the value is deleted again before the function returns.
        unsafe {
            assert_eq!(RegOpenCurrentUser(KEY_ALL_ACCESS.0, &mut base).0, 0);
            let mut key = HKEY::default();
            assert_eq!(
                RegOpenKeyExW(
                    base,
                    PCWSTR(wide(KEY).as_ptr()),
                    None,
                    KEY_SET_VALUE,
                    &mut key
                )
                .0,
                0
            );
            let data: Vec<u8> = "cmd.exe /c exit"
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            let name = wide("SpyglassTest");
            assert_eq!(
                RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&data)).0,
                0
            );
            assert_eq!(RegDeleteValueW(key, PCWSTR(name.as_ptr())).0, 0);
            let _ = RegCloseKey(key);
            let _ = RegCloseKey(base);
        }
    });
    let hit = got
        .iter()
        .find(|a| a.rule == "persistence-run-key")
        .unwrap_or_else(|| panic!("no run-key alert in {got:#?}"));
    assert_eq!(hit.attack.as_deref(), Some("T1547.001"));
    assert!(
        hit.evidence
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().contains(r"currentversion\run"))
    );
    // Cleaned up: the value must be gone.
    // SAFETY: read-only query of a value that should not exist.
    unsafe {
        let mut base = HKEY::default();
        assert_eq!(RegOpenCurrentUser(KEY_READ.0, &mut base).0, 0);
        let mut key = HKEY::default();
        assert_eq!(
            RegOpenKeyExW(base, PCWSTR(wide(KEY).as_ptr()), None, KEY_READ, &mut key).0,
            0
        );
        assert_ne!(
            RegQueryValueExW(
                key,
                PCWSTR(wide("SpyglassTest").as_ptr()),
                None,
                None,
                None,
                None
            )
            .0,
            0
        );
        let _ = RegCloseKey(key);
        let _ = RegCloseKey(base);
    }
}

#[test]
#[ignore = "needs an elevated terminal"]
fn a_system_name_running_from_temp_is_a_masquerade_alert() {
    let dir = std::env::temp_dir().join(format!("spyglass-masq-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = dir.join("svchost.exe");
    std::fs::copy(r"C:\Windows\System32\whoami.exe", &fake).unwrap();
    let got = alerts_for("masq", || {
        let _ = std::process::Command::new(&fake)
            .stdout(std::process::Stdio::null())
            .status();
    });
    let _ = std::fs::remove_dir_all(&dir);
    let hit = got
        .iter()
        .find(|a| a.rule == "masquerade-system-name")
        .unwrap_or_else(|| panic!("no masquerade alert in {got:#?}"));
    assert_eq!(hit.attack.as_deref(), Some("T1036.005"));
    assert!(
        hit.evidence
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().contains("spyglass-masq"))
    );
}
