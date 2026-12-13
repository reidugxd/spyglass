# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 2246d81, release build, 1188 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: rest; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections rest`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## RAM at rest, release build (desktop idle apart from what runs by itself; ambient rate is in the table)
| variant | ambient events/s | peak RAM MB (stats) | working set at exit MB | CPU s / 10 s | channel drops |
|---|---|---|---|---|---|
| idle: all ops, nothing printed (-p __none__) #1 | 23454 | 18 | 7.5 | 0.27 | 0 |
| idle: all ops, nothing printed (-p __none__) #2 | 30547 | 22 | 7.6 | 0.39 | 0 |
| idle: all ops, nothing printed (-p __none__) #3 | 30123 | 24.3 | 7.8 | 0.39 | 0 |
| idle: all ops, nothing printed (-p __none__) #4 | 11072 | 14.2 | 7.5 | 0.23 | 0 |
| idle: all ops, nothing printed (-p __none__) #5 | 14846 | 15.1 | 7.2 | 0.22 | 0 |
| typical: all ops, JSON printed to a file #1 | 16518 | 19.2 | 7.5 | 0.55 | 0 |
| typical: all ops, JSON printed to a file #2 | 17448 | 16.7 | 8.1 | 0.53 | 0 |
| typical: all ops, JSON printed to a file #3 | 18770 | 22.6 | 7.8 | 0.84 | 0 |
| typical: all ops, JSON printed to a file #4 | 15649 | 17.9 | 8.2 | 0.53 | 0 |
| typical: all ops, JSON printed to a file #5 | 28108 | 20.4 | 7.9 | 1.02 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
