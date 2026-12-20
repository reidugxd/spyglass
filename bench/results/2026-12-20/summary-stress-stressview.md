# Benchmark run 2026-12-20

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 4dae69b, release build, 11614 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stress, stressview; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stress,stressview`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 51699 | 0.19 | 522105 | 0.3 | 43.8 | 6 | 0 | 0 |
| -o reg -p __none__ #2 | 60810 | 0.19 | 614127 | 0.73 | 27.2 | 12.2 | 0 | 0 |
| -o reg (prints everything) #1 | 59303 | 2.16 | 0 | 1.59 | 35.2 | 22.2 | 0 | 0 |
| -o reg (prints everything) #2 | 59284 | 2.18 | 0 | 1.73 | 37.8 | 20 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
