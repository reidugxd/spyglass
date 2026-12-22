//! Names of keys and files opened BEFORE the trace (needs an elevated terminal, so `#[ignore]`):
//!
//! ```text
//! cargo test -p tracer-capture --test live_rundown -- --ignored --nocapture --test-threads=1
//! ```
//!
//! A child PowerShell holds a key under `HKCU\Software\SpyglassTest` and a file in %TEMP% open,
//! waits for the trace, then uses both. Everything it creates is removed again.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracer_capture::{Capture, CaptureConfig, Hooks, OpKind};
use tracer_engine::filter::ProcFilter;
use tracer_engine::model::{Event, Op};
use tracer_engine::pipeline::{Output, Sink};

struct Collect(Arc<Mutex<Vec<Event>>>);

impl Sink for Collect {
    fn emit(&mut self, out: Output) {
        if let Output::Event(e) = out {
            self.0.lock().unwrap().push(e);
        }
    }
    fn idle(&mut self) {}
}

#[test]
#[ignore = "needs an elevated terminal"]
fn keys_and_files_opened_before_the_trace_are_named() {
    let dir = std::env::temp_dir().join(format!("spyglass-rundown-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (file, ready, go) = (dir.join("held.log"), dir.join("ready"), dir.join("go"));
    let script = format!(
        "$k=[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\\SpyglassTest\\Rundown');\
         $f=[IO.File]::Open('{}','Create','Write','ReadWrite');\
         New-Item -ItemType File '{}' | Out-Null;\
         $n=0; while(-not (Test-Path '{}') -and $n -lt 300){{Start-Sleep -m 100; $n++}};\
         $s=$k.CreateSubKey('after'); $s.SetValue('v',1); $s.Close();\
         $f.WriteByte(1); $f.Flush(); $f.Close(); Start-Sleep 2;\
         $k.Close(); [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree('Software\\SpyglassTest\\Rundown')",
        file.display(),
        ready.display(),
        go.display()
    );
    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .spawn()
        .unwrap();
    for _ in 0..300 {
        if ready.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(ready.exists(), "the child never got ready");

    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let cfg = CaptureConfig {
        ops: vec![OpKind::Proc, OpKind::File, OpKind::Reg],
        procs: ProcFilter::new(&[child.id().to_string()]),
        rundown: true,
        ..CaptureConfig::default()
    };
    let mut capture = Capture::start(cfg, Hooks::default(), move || {
        (Box::new(Collect(sink)) as Box<dyn Sink>, ())
    })
    .expect("start (elevated?)");
    println!(
        "named at start: {} in {:?}, hung queries: {}",
        capture.timings.named_at_start, capture.timings.rundown_done, capture.timings.stuck_queries
    );
    std::fs::write(&go, b"").unwrap();
    child.wait().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    capture.stop().unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let events = events.lock().unwrap();
    let show = |op: Op| {
        events
            .iter()
            .filter(|e| e.op == op)
            .map(|e| (e.path.clone(), e.unresolved))
            .collect::<Vec<_>>()
    };
    let key = events.iter().any(|e| {
        e.path
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(r"HKCU\Software\SpyglassTest\Rundown\after"))
    });
    let wrote = events.iter().any(|e| {
        e.op == Op::Write
            && e.path
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(&file.to_string_lossy()))
    });
    assert!(
        key,
        "relative key open not named: {:?}",
        show(Op::CreateKey)
    );
    assert!(
        wrote,
        "write to the held file not named: {:?}",
        show(Op::Write)
    );
}

/// `stacks`: a file operation carries user-mode frames named as `module+offset`.
#[test]
#[ignore = "needs an elevated terminal"]
fn file_events_carry_named_stack_frames() {
    let file = std::env::temp_dir().join(format!("spyglass-stack-{}.txt", std::process::id()));
    // Started before the trace and selected by PID: the ProcessStart of a child of this test is
    // logged under our own PID, which the capture drops.
    let script = format!("ping -n 4 127.0.0.1 >nul & echo x> \"{}\"", file.display());
    let mut child = Command::new("cmd")
        .raw_arg(format!("/c {script}"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let cfg = CaptureConfig {
        ops: vec![OpKind::Proc, OpKind::File],
        procs: ProcFilter::new(&[child.id().to_string()]),
        stacks: true,
        ..CaptureConfig::default()
    };
    let mut capture = Capture::start(cfg, Hooks::default(), move || {
        (Box::new(Collect(sink)) as Box<dyn Sink>, ())
    })
    .expect("start (elevated?)");
    child.wait().unwrap();
    std::thread::sleep(Duration::from_secs(3));
    capture.stop().unwrap();
    let _ = std::fs::remove_file(&file);

    let events = events.lock().unwrap();
    let stacks: Vec<String> = events
        .iter()
        .filter_map(|e| e.detail.get("stack"))
        .map(ToString::to_string)
        .collect();
    println!("{} of {} events have a stack", stacks.len(), events.len());
    assert!(
        stacks
            .iter()
            .any(|s| s.to_ascii_lowercase().contains("cmd.exe+")),
        "no frame of the program itself: {:?}",
        stacks.first()
    );
}
