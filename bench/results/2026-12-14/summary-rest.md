# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1289 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: rest; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections rest`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## RAM at rest, release build (desktop idle apart from what runs by itself; ambient rate is in the table)
| variant | ambient events/s | peak RAM MB (stats) | working set at exit MB | CPU s / 10 s | channel drops |
|---|---|---|---|---|---|
| idle: all ops, nothing printed (-p __none__) #1 | 44960 | 24 | 7.8 | 0.42 | 0 |
| idle: all ops, nothing printed (-p __none__) #2 | 11587 | 15.1 | 7.7 | 0.17 | 0 |
| idle: all ops, nothing printed (-p __none__) #3 | 39105 | 23.9 | 7.5 | 0.41 | 0 |
| idle: all ops, nothing printed (-p __none__) #4 | 8380 | 13.1 | 7.5 | 0.06 | 0 |
| idle: all ops, nothing printed (-p __none__) #5 | 8588 | 13 | 7.6 | 0.22 | 0 |
| typical: all ops, JSON printed to a file #1 | 9734 | 16.5 | 8.6 | 0.48 | 0 |
| typical: all ops, JSON printed to a file #2 | 10550 | 19.5 | 7.9 | 0.41 | 0 |
| typical: all ops, JSON printed to a file #3 | 12989 | 21.6 | 8.4 | 0.3 | 0 |
| typical: all ops, JSON printed to a file #4 | 9005 | 14.4 | 7.7 | 0.33 | 0 |
| typical: all ops, JSON printed to a file #5 | 7698 | 14.3 | 7.8 | 0.22 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
