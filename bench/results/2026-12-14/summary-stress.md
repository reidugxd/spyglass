# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 14afc3e, release build, 1664 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 70286 | 0.18 | 709833 | 0.5 | 41.3 | 11 | 0 | 0 |
| -o reg -p __none__ #2 | 70531 | 0.18 | 712309 | 0.55 | 31 | 9 | 0 | 0 |
| -o reg (prints everything) #1 | 67581 | 2.17 | 0 | 1.94 | 40.9 | 21.3 | 0 | 0 |
| -o reg (prints everything) #2 | 65246 | 2.23 | 0 | 1.95 | 42.1 | 21 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
