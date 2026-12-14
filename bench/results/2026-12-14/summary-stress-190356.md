# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit b4cfcb9, release build, 1769 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 56627 | 0.18 | 571873 | 0.38 | 29 | 10.5 | 0 | 0 |
| -o reg -p __none__ #2 | 68830 | 0.18 | 695128 | 0.7 | 32.5 | 11.4 | 0 | 0 |
| -o reg (prints everything) #1 | 65529 | 2.14 | 0 | 1.83 | 37.2 | 24 | 0 | 0 |
| -o reg (prints everything) #2 | 61820 | 2.11 | 0 | 1.58 | 37.3 | 23.9 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
