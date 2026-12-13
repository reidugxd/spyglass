# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1366 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: soak; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections soak`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Soak at rest (600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 701 MB
- working set slope, minutes 5-10: 0.34 MB/min (least squares over 298 1-s samples)
- mem-log summary: stats\memlog-soak-004530.txt (max ws 29.9 MB, private max 24.4 MB)
- samples: 597 (every 1 s); working set MB: min 3.1, median 13.9, max 24.5; peak working set at exit 33.8 MB
- median working set of the first 2 minutes: 12.6 MB; of the last 2 minutes: 16.6 MB (growth 4 MB)
- CPU: 18.4 s over 600 s (3.07 % of one core); events: 5328026 (8879/s), channel drops 0, ETW lost 0, decode 2.25 us/event, peak queue 17.8 MB

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
