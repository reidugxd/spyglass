# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit f65f70a, release build, 1296 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: soak; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections soak`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Soak at rest (3600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 4576 MB
- working set slope, minutes 5-60: 0 MB/min (least squares over 3280 1-s samples)
- mem-log summary: stats\memlog-soak-012331.txt (max ws 188.4 MB, private max 184.5 MB)
- samples: 3579 (every 1 s); working set MB: min 3.1, median 19.1, max 163.7; peak working set at exit 198.7 MB
- median working set of the first 2 minutes: 12.9 MB; of the last 2 minutes: 19 MB (growth 6.1 MB)
- CPU: 112.5 s over 3600 s (3.13 % of one core); events: 36774456 (10215/s), channel drops 2579210, ETW lost 0, decode 2.09 us/event, peak queue 64 MB

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
