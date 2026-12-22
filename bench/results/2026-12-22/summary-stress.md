# Benchmark run 2026-12-22

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 0624478, release build, 11760 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 53480 | 0.24 | 540089 | 0.58 | 27.4 | 11.3 | 0 | 0 |
| -o reg -p __none__ #2 | 67394 | 0.24 | 680627 | 0.91 | 32.2 | 12.7 | 0 | 0 |
| -o reg (prints everything) #1 | 61223 | 2.57 | 0 | 2.23 | 35.9 | 22.9 | 0 | 0 |
| -o reg (prints everything) #2 | 59398 | 2.75 | 0 | 2.16 | 32.5 | 12.8 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
