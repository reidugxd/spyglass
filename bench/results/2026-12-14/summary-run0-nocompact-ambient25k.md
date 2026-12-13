# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1362 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: burstfile, idle60; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections burstfile,idle60`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## File burst with drops (burstgen, 8 threads, 11 s; all ops, no -p, JSON to a file; spyglass runs 26 s)
| queue budget MB | run | burstgen passes/s | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | heap live max MB | ETW lost |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 8 | #1 | 1083 | 30552 | 923104 | 132994 | 12.6 | 8 | 26.8 | 20.4 / 12.7 | 15.4 | 5.7 | 0 |
| 8 | #2 | 1130 | 24084 | 742892 | 45255 | 5.7 | 8 | 25.8 | 19.4 / 15.4 | 14.2 | 5.3 | 0 |
| 64 | #1 | 1103 | 22551 | 690405 | 0 | 0 | 10.6 | 23.6 | 15.2 / 12.4 | 10.6 | 1.2 | 0 |
| 64 | #2 | 1084 | 23392 | 755403 | 0 | 0 | 10.1 | 23.7 | 21.4 / 12.2 | 17.1 | 6.8 | 0 |

(per-run mem-log summaries: stats\memlog-burstfile-*.txt)

## Idle for 60 s with --mem-log (all ops, nothing printed: -p __none__)
- ambient events/s: 25319; peak RAM (stats) 28.4 MB; working set at exit 8.2 MB; private at exit 2.8 MB; channel drops 0
- mem-log: max ws 22.9 MB, last ws 11.4 MB, private max 17.5 MB, heap live max 1.7 MB (timeline: stats\timeline-idle60-000002.csv)

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
