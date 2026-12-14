# Benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 1fc141a, release build, 1715 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: stressview; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections stressview`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can) through the view push (--debug-view-sink: the TUI/GUI path without a terminal)
| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg --debug-view-sink (everything pushed to the view) #1 | 47829 | 2.29 | 0 | 1.45 | 49.9 | 18.2 | 0 | 0 |
| -o reg --debug-view-sink (everything pushed to the view) #2 | 52744 | 2.19 | 0 | 1.58 | 51.5 | 17.5 | 0 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
