# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1348 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: burstfile, idle60; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections burstfile,idle60`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## File burst with drops (burstgen, 8 threads, 11 s; all ops, no -p, JSON to a file; spyglass runs 26 s)
| queue budget MB | run | burstgen passes/s | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | heap live max MB | ETW lost |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 8 | #1 | 1160 | 26852 | 769737 | 107461 | 12.3 | 8 | 30.3 | 24.4 / 16.2 | 18.3 | 9.7 | 0 |
| 8 | #2 | 1208 | 23043 | 658185 | 29299 | 4.3 | 8 | 26.1 | 23.7 / 13.8 | 18.4 | 8.8 | 0 |
| 64 | #1 | 1192 | 23303 | 693529 | 0 | 0 | 9.4 | 26.9 | 26.1 / 13.9 | 21 | 10 | 0 |
| 64 | #2 | 1198 | 23139 | 694478 | 0 | 0 | 9.7 | 26.5 | 25.3 / 13.8 | 20.3 | 10.5 | 0 |

(per-run mem-log summaries: stats\memlog-burstfile-*.txt)

## Idle for 60 s with --mem-log (all ops, nothing printed: -p __none__)
- ambient events/s: 11199; peak RAM (stats) 20.9 MB; working set at exit 7.9 MB; private at exit 2.6 MB; channel drops 0
- mem-log: max ws 20.3 MB, last ws 9.4 MB, private max 15 MB, heap live max 1.3 MB (timeline: stats\timeline-idle60-232516.csv)

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
