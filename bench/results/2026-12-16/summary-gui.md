# GUI benchmark run 2026-12-16

- machine: AMD Ryzen 9 3900XT 12-Core Processor           , 32 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass-gui: commit a3d1ef4, release build, 8.8 MB
- command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1`; Windows Defender and other software were running as usual.

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-20, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.43 / p99.9 0.43 / max 0.43 ms | 68 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 68 MB | none |
| paused, 10k events/s still arriving | 3.11 % | 1 | 1 | 0.52 ms / whole-run p99 0.81 / p99.9 0.81 / max 0.81 ms | 90 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-20, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 1.56 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 101 MB | none |
| 10k events/s, minimized (feed + store only) | 3.11 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 88 MB | none |
