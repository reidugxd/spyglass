# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1348 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: build; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections build`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## cargo build --release workload: spyglass workspace (clean target dir, fat LTO)

| configuration | run | build s | exit | file events | registry events | process events | decode us/event | skipped or fast-closed before decode | drops | ETW lost | spyglass CPU s | spyglass peak RAM MB | peak queue MB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| (a) whole system, all ops | 1 | 35.9 | 0 | 646183 | 401918 | 10446 | 2.72 | 0 | 0 | 0 | 3.7 | 30.6 | 11.4 |
| (a) whole system, all ops | 2 | 37.1 | 0 | 693182 | 302781 | 9405 | 2.81 | 0 | 0 | 0 | 3.5 | 24.2 | 8.9 |
| (b) -p cargo.exe --children -o file,reg,proc | 1 | 34.9 | 0 | 509821 | 241376 | 329 | 1.12 | 434109 | 0 | 0 | 1.4 | 20.5 | 5.5 |
| (b) -p cargo.exe --children -o file,reg,proc | 2 | 34 | 0 | 499912 | 216602 | 335 | 1.18 | 399209 | 0 | 0 | 1.8 | 20.4 | 6.5 |

Median build time: (a) whole system, all ops = 36.5 s; (b) -p cargo.exe --children -o file,reg,proc = 34.4 s.

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
