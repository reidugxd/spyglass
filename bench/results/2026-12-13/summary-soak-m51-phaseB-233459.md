# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1348 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: soak; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections soak`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Soak at rest (600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 804 MB
- working set slope, minutes 5-10: 0.39 MB/min (least squares over 298 1-s samples)
- mem-log summary: stats\memlog-soak-233459.txt (max ws 23.4 MB, private max 17.9 MB)
- samples: 596 (every 1 s); working set MB: min 3.1, median 13.6, max 23.4; peak working set at exit 24.2 MB
- median working set of the first 2 minutes: 12.2 MB; of the last 2 minutes: 16.2 MB (growth 4 MB)
- CPU: 21.9 s over 600 s (3.66 % of one core); events: 5835007 (9723/s), channel drops 0, ETW lost 0, decode 2.49 us/event, peak queue 8.9 MB

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
