//! Synthetic decode ceiling (NOT a measurement of ETW or of a real workload): how many events per
//! second the decode thread can sustain on hand-built payloads, per provider, in a release build.
//!
//! ```text
//! cargo test --release -p tracer-engine --test decode_ceiling -- --ignored --nocapture
//! ```

use etw_core::provider::{KERNEL_FILE, KERNEL_REGISTRY};
use etw_core::record::OwnedEvent;
use etw_core::tdh::manifest_events;
use etw_core::winutil::DosDevices;
use std::time::Instant;
use tracer_engine::pipeline::{Output, Worker, WorkerConfig};
use tracer_engine::state::State;
use tracer_engine::state::process::ProcInfo;

const PID: u32 = 1000;

fn wstr(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn worker() -> Worker {
    let mut st = State::new(DosDevices::from_pairs(
        vec![(r"\Device\HarddiskVolume3".into(), "C:".into())],
        None,
    ))
    .with_user_sid("S-1-5-21-1-2-3-1001");
    st.processes.on_start(ProcInfo {
        pid: PID,
        ppid: 1,
        name: "bench.exe".into(),
        path: None,
        create_time: 1,
        exited_at: None,
    });
    Worker::new(WorkerConfig::default(), st)
}

fn file_create_and_end(i: u64) -> [OwnedEvent; 2] {
    let mut p = Vec::new();
    p.extend((0x10 + i).to_le_bytes());
    p.extend((0x1000 + i).to_le_bytes());
    p.extend(9u32.to_le_bytes());
    p.extend(0x0100_0000u32.to_le_bytes());
    p.extend(0x80u32.to_le_bytes());
    p.extend(3u32.to_le_bytes());
    p.extend(wstr(&format!(
        r"\Device\HarddiskVolume3\Users\x\dir\file{}.txt",
        i % 512
    )));
    let mut c = OwnedEvent::synthetic(KERNEL_FILE.guid, 12, 1, PID, 9, i as i64 * 10);
    c.header.EventDescriptor.Task = 12;
    c.user_data = p;
    let mut e = Vec::new();
    e.extend((0x10 + i).to_le_bytes());
    e.extend(1u64.to_le_bytes());
    e.extend(0u32.to_le_bytes());
    let mut end = OwnedEvent::synthetic(KERNEL_FILE.guid, 24, 0, PID, 9, i as i64 * 10 + 1);
    end.header.EventDescriptor.Task = 24;
    end.user_data = e;
    [c, end]
}

fn reg_open(i: u64, desc: &etw_core::tdh::PublicDescriptor) -> OwnedEvent {
    let mut p = Vec::new();
    p.extend(0xED50u64.to_le_bytes());
    p.extend((0x2000 + i).to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(wstr(""));
    p.extend(wstr(&format!(
        r"\REGISTRY\MACHINE\SOFTWARE\Microsoft\Windows\K{}",
        i % 512
    )));
    let mut e = OwnedEvent::synthetic(KERNEL_REGISTRY.guid, 2, 0, PID, 9, i as i64);
    e.header.EventDescriptor = desc.0;
    e.user_data = p;
    e
}

fn run(name: &str, events: &[OwnedEvent]) {
    let mut w = worker();
    let mut emitted = 0u64;
    let t = Instant::now();
    for e in events {
        w.handle(e, &mut |o| {
            if matches!(o, Output::Event(_)) {
                emitted += 1;
            }
        });
    }
    let secs = t.elapsed().as_secs_f64();
    println!(
        "{name:<28} {:>9} events in {secs:.3} s = {:>9.0} events/s ({:.2} us/event, {} emitted, {} errors)",
        events.len(),
        events.len() as f64 / secs,
        secs * 1e6 / events.len() as f64,
        emitted,
        w.stats.decode_errors + w.stats.no_schema
    );
    assert_eq!(w.stats.decode_errors + w.stats.no_schema, 0);
    // A floor that only a real regression (or a debug build run by mistake) can break.
    if !cfg!(debug_assertions) {
        assert!(
            events.len() as f64 / secs > 20_000.0,
            "decode ceiling below 20k events/s"
        );
    }
}

#[test]
#[ignore = "synthetic ceiling; run in release with --ignored --nocapture"]
fn synthetic_decode_ceiling() {
    const N: u64 = 200_000;
    let file: Vec<OwnedEvent> = (0..N).flat_map(file_create_and_end).collect();
    run("file Create+OperationEnd", &file);
    let desc = etw_core::tdh::PublicDescriptor(
        manifest_events(&KERNEL_REGISTRY.guid)
            .unwrap()
            .into_iter()
            .find(|d| d.Id == 2 && d.Version == 0)
            .unwrap(),
    );
    let reg: Vec<OwnedEvent> = (0..N * 2).map(|i| reg_open(i, &desc)).collect();
    run("registry OpenKey", &reg);
}
