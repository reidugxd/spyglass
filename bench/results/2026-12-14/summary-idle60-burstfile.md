# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1366 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: idle60, burstfile; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections idle60,burstfile`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## File burst with drops (burstgen, 8 threads, 11 s; all ops, no -p, JSON to a file; spyglass runs 26 s)
| queue budget MB | run | burstgen passes/s | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | heap live max MB | ETW lost |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 8 | #1 | 1300 | 24689 | 626016 | 90969 | 12.7 | 8 | 26.3 | 16.1 / 11.8 | 10.7 | 2.1 | 0 |
| 8 | #2 | 1305 | 25529 | 680952 | 66493 | 8.9 | 8 | 25.9 | 18 / 12.3 | 12.8 | 4.1 | 0 |
| 64 | #1 | 1297 | 25170 | 734257 | 0 | 0 | 11.1 | 25.5 | 18.5 / 12 | 13.8 | 4.1 | 0 |
| 64 | #2 | 1281 | 25188 | 737221 | 0 | 0 | 14.3 | 28.2 | 23.3 / 11.9 | 19.4 | 8.1 | 0 |

(per-run mem-log summaries: stats\memlog-burstfile-*.txt)

## Idle for 60 s with --mem-log (all ops, nothing printed: -p __none__)
- ambient events/s: 9926; peak RAM (stats) 20.8 MB; working set at exit 7.8 MB; private at exit 2.2 MB; channel drops 0
- mem-log: max ws 17.5 MB, last ws 13.5 MB, private max 12.1 MB, heap live max 0.5 MB (timeline: stats\timeline-idle60-004014.csv)

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
