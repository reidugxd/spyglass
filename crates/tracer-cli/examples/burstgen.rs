//! Synthetic file-event burst generator for the memory benchmarks (`bench/bench.ps1 -Sections burstfile`).
//!
//! `N` threads each loop: create a small file, write 4 KiB, read it back, delete it. Every pass
//! is a Create + Write + Read + Close + Delete in Kernel-File, far more events per second than
//! the PowerShell loop the earlier bursts used (8-21k events/s). Std only, no unsafe.
//!
//! ```text
//! cargo run --release --example burstgen -- [--threads N] [--secs S] [--files K] [--dir DIR]
//! ```
//!
//! Prints its PID first (so a trace can be checked against it) and the pass count at the end.
//! Everything it creates lives in one new subdirectory `DIR\spyglass-burstgen-<pid>` (DIR defaults to
//! the temp directory) and only that subdirectory is removed at the end.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

struct Args {
    threads: usize,
    secs: u64,
    files: u64,
    dir: PathBuf,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        threads: 4,
        secs: 10,
        files: 200,
        dir: std::env::temp_dir(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = |what: &str| it.next().ok_or_else(|| format!("{what} needs a value"));
        match flag.as_str() {
            "--threads" => a.threads = value("--threads")?.parse().map_err(|e| format!("{e}"))?,
            "--secs" => a.secs = value("--secs")?.parse().map_err(|e| format!("{e}"))?,
            "--files" => a.files = value("--files")?.parse().map_err(|e| format!("{e}"))?,
            "--dir" => a.dir = PathBuf::from(value("--dir")?),
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    if a.threads == 0 || a.threads > 256 || a.files == 0 {
        return Err("--threads must be 1..=256 and --files at least 1".into());
    }
    // Always work in a fresh subdirectory of --dir and remove only that one at the end, so a
    // --dir that already holds files is never emptied.
    a.dir = a
        .dir
        .join(format!("spyglass-burstgen-{}", std::process::id()));
    Ok(a)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("burstgen: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = fs::create_dir_all(&args.dir) {
        eprintln!("burstgen: cannot create {}: {e}", args.dir.display());
        std::process::exit(1);
    }
    println!(
        "burstgen: pid={} threads={} secs={} files={} dir={}",
        std::process::id(),
        args.threads,
        args.secs,
        args.files,
        args.dir.display()
    );

    let passes = AtomicU64::new(0);
    let errors = AtomicU64::new(0);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(args.secs);
    std::thread::scope(|s| {
        for t in 0..args.threads {
            let (dir, files, passes, errors) = (&args.dir, args.files, &passes, &errors);
            s.spawn(move || {
                let payload = [0x5Au8; 4096];
                let mut back = [0u8; 4096];
                let mut i = 0u64;
                while Instant::now() < deadline {
                    let path = dir.join(format!("t{t}-{}.tmp", i % files));
                    i += 1;
                    let ok = (|| -> std::io::Result<()> {
                        let mut f = OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .open(&path)?;
                        f.write_all(&payload)?;
                        drop(f);
                        let mut f = OpenOptions::new().read(true).open(&path)?;
                        f.read_exact(&mut back)?;
                        drop(f);
                        fs::remove_file(&path)
                    })();
                    if ok.is_ok() {
                        passes.fetch_add(1, Ordering::Relaxed);
                    } else {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let elapsed = started.elapsed().as_secs_f64();
    let passes = passes.load(Ordering::Relaxed);
    let _ = fs::remove_dir_all(&args.dir);
    println!(
        "burstgen: done passes={passes} errors={} elapsed={elapsed:.1}s ({:.0} passes/s)",
        errors.load(Ordering::Relaxed),
        passes as f64 / elapsed.max(f64::EPSILON)
    );
}
