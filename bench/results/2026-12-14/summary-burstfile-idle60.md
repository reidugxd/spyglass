# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1366 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: burstfile, idle60; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections burstfile,idle60`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## File burst with drops (burstgen, 8 threads, 11 s; all ops, no -p, JSON to a file; spyglass runs 26 s)
| queue budget MB | run | burstgen passes/s | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | heap live max MB | ETW lost |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 8 | #1 | 1275 | 25477 | 699282 | 54663 | 7.3 | 8 | 26.3 | 20.4 / 14 | 15.3 | 5.5 | 0 |
| 8 | #2 | 1304 | 25333 | 650954 | 93652 | 12.6 | 8 | 26.5 | 17.6 / 11.8 | 13.7 | 2.7 | 0 |
| 64 | #1 | 1267 | 26088 | 808791 | 0 | 0 | 13.9 | 28.1 | 26.7 / 12.8 | 21.5 | 12.1 | 0 |
| 64 | #2 | 1274 | 25044 | 755525 | 0 | 0 | 12.4 | 26.3 | 25.3 / 13.9 | 20 | 9.9 | 0 |

(per-run mem-log summaries: stats\memlog-burstfile-*.txt)

## Idle for 60 s with --mem-log (all ops, nothing printed: -p __none__)
- ambient events/s: 7500; peak RAM (stats) 14.6 MB; working set at exit 7.8 MB; private at exit 2.2 MB; channel drops 0
- mem-log: max ws 12.6 MB, last ws 10.9 MB, private max 7.9 MB, heap live max 0.8 MB (timeline: stats\timeline-idle60-003643.csv)

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
