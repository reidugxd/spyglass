# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit c1c2a40, release build, 1270 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: ab; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections ab`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Idle RAM A/B (interleaved): A = %USERPROFILE%\AppData\Local\Temp\spyglass-ab\m4\target\release\spyglass.exe ; B = %USERPROFILE%\AppData\Local\Temp\spyglass-ab\m5\target\release\spyglass.exe
| exe | helper PowerShell | run | ambient events/s | peak RAM MB | ws at exit MB | CPU s | drops |
|---|---|---|---|---|---|---|---|
| A | yes | #1 | 9350 | 16.2 | 7.6 | 0.22 | 0 |
| B | yes | #1 | 15828 | 17.3 | 8.2 | 0.09 | 0 |
| A | no | #1 | 15441 | 15.1 | 7.4 | 0.23 | 0 |
| B | no | #1 | 10362 | 12.9 | 7.1 | 0.22 | 0 |
| A | yes | #2 | 9904 | 16.6 | 7.4 | 0.25 | 0 |
| B | yes | #2 | 10162 | 14.4 | 7.3 | 0.08 | 0 |
| A | no | #2 | 8595 | 13.4 | 7.1 | 0.06 | 0 |
| B | no | #2 | 7907 | 13.8 | 7.4 | 0.09 | 0 |
| A | yes | #3 | 10474 | 14.7 | 7.2 | 0.05 | 0 |
| B | yes | #3 | 9266 | 14.1 | 7.6 | 0.09 | 0 |
| A | no | #3 | 9184 | 12.7 | 7.4 | 0.03 | 0 |
| B | no | #3 | 7820 | 12.9 | 7.1 | 0.17 | 0 |
| A | yes | #4 | 9964 | 16 | 7.2 | 0.09 | 0 |
| B | yes | #4 | 8789 | 14 | 7.3 | 0.09 | 0 |
| A | no | #4 | 9194 | 13.2 | 7.2 | 0.06 | 0 |
| B | no | #4 | 8333 | 12.8 | 7.6 | 0.11 | 0 |
| A | yes | #5 | 10511 | 13.6 | 7.5 | 0.05 | 0 |
| B | yes | #5 | 9028 | 12.9 | 7.1 | 0.14 | 0 |
| A | no | #5 | 20034 | 19.6 | 7.7 | 0.12 | 0 |
| B | no | #5 | 8446 | 13.2 | 7.2 | 0.09 | 0 |

| exe | helper | runs | median peak RAM MB | min-max | median ambient events/s |
|---|---|---|---|---|---|
| A | no | 5 | 13.4 | 12.7-19.6 | 9194 |
| A | yes | 5 | 16 | 13.6-16.6 | 9964 |
| B | no | 5 | 12.9 | 12.8-13.8 | 8333 |
| B | yes | 5 | 14.1 | 12.9-17.3 | 9266 |

Fixed part (-d 0 --stats: loader, runtime, session, process snapshot, shutdown; peak working set at exit):

| exe | median peak MB | min-max |
|---|---|---|
| A | 10.1 | 10.1-10.1 |
| B | 10.1 | 10.1-10.1 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
