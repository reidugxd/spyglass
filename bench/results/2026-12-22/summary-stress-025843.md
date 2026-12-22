# Benchmark run 2026-12-22

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 0624478, release build, 11760 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 41435 | 0.3 | 418430 | 0.78 | 65.6 | 3.8 | 0 | 0 |
| -o reg -p __none__ #2 | 50558 | 0.35 | 510570 | 1.44 | 62.1 | 3.9 | 0 | 0 |
| -o reg (prints everything) #1 | 43276 | 14.2 | 0 | 6.77 | 72.7 | 32 | 39717 | 0 |
| -o reg (prints everything) #2 | 44049 | 13.99 | 0 | 6.55 | 72.1 | 32 | 62563 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
