# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 2246d81, release build, 1188 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: soak; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections soak`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Soak at rest (600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 1406 MB
- samples: 120 (every 5 s); working set MB: min 3.1, median 21.9, max 38.8; peak working set at exit 40.9 MB
- median working set of the first 2 minutes: 16.8 MB; of the last 2 minutes: 29.2 MB (growth 12.4 MB)
- CPU: 37.9 s over 600 s (6.32 % of one core); events: 12037739 (20063/s), channel drops 0, ETW lost 0, decode 2.32 us/event, peak queue 18.2 MB

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
