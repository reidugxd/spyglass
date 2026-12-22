# Benchmark run 2026-12-22

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c0111ae, release build, 11758 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 52109 | 0.26 | 526241 | 0.47 | 27.3 | 8.8 | 0 | 0 |
| -o reg -p __none__ #2 | 67407 | 0.26 | 680753 | 0.69 | 31 | 9 | 0 | 0 |
| -o reg (prints everything) #1 | 62414 | 3.01 | 0 | 2.55 | 37.3 | 18.9 | 0 | 0 |
| -o reg (prints everything) #2 | 62166 | 2.77 | 0 | 2.53 | 41.2 | 25.2 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
