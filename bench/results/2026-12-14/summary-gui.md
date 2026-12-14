# GUI benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor           , 32 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass-gui: commit f161617, release build, 6.6 MB
- command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1`; Windows Defender and other software were running as usual.

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-40, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 14.06 % | 60 | 60 | 0.97 ms / whole-run p99 2.13 / p99.9 2.80 / max 3.17 ms | 114 MB | YES (TeamViewer_Desktop) |
| 10k events/s, minimized (feed + store only) | 3.12 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 97 MB | YES (TeamViewer_Desktop) |
| 50k events/s | 21.87 % | 61 | 61 | 1.05 ms / whole-run p99 2.51 / p99.9 4.37 / max 19.68 ms | 223 MB | YES (TeamViewer_Desktop) |
| 50k events/s, minimized (feed + store only) | 9.37 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 186 MB | YES (TeamViewer_Desktop) |

