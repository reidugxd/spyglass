# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit f65f70a, release build, 1664 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: fill; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections fill`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Budget fill (burstgen 8 threads 40 s, decode stalled for the first 30 s, default 64 MB budget, all ops, JSON to a file; spyglass runs 66 s)
| run | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | ETW lost | gate (WS <= 82.5) |
|---|---|---|---|---|---|---|---|---|---|---|
| #1 | 33877 | 1240600 | 1065363 | 46.2 | 64 | 88.4 | 31.7 / 17 | 27.5 | 0 | NOT met |
| #2 | 34605 | 1176980 | 1167577 | 49.8 | 64 | 88.8 | 32.8 / 16.7 | 27 | 0 | NOT met |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
