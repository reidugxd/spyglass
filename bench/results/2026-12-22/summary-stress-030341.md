# Benchmark run 2026-12-22

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 0624478, release build, 11760 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 38882 | 0.3 | 392649 | 0.77 | 59 | 4 | 0 | 0 |
| -o reg -p __none__ #2 | 43426 | 0.3 | 438537 | 1.02 | 60.6 | 1.6 | 0 | 0 |
| -o reg (prints everything) #1 | 42328 | 9.44 | 0 | 4.78 | 73.2 | 46.9 | 0 | 0 |
| -o reg (prints everything) #2 | 38734 | 9.86 | 0 | 4.94 | 69.6 | 42.9 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
