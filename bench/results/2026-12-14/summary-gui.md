# GUI benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor           , 32 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass-gui: commit 16d15ab, release build, 7.4 MB
- command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1`; Windows Defender and other software were running as usual.

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 263 ms / 296 ms | 209 ms | n/a (remote session: YES (TeamViewer_Desktop)) |
| --synthetic 10000 | 264 ms / 277 ms | 210 ms | 12 ms (remote session: YES (TeamViewer_Desktop)) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-30, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.51 / p99.9 0.51 / max 0.51 ms | 68 MB | YES (TeamViewer_Desktop) |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 67 MB | YES (TeamViewer_Desktop) |
| paused, 10k events/s still arriving | 3.12 % | 1 | 1 | 0.39 ms / whole-run p99 0.75 / p99.9 0.75 / max 0.75 ms | 97 MB | YES (TeamViewer_Desktop) |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-30, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 14.05 % | 54 | 54 | 0.80 ms / whole-run p99 1.65 / p99.9 3.18 / max 4.64 ms | 103 MB | YES (TeamViewer_Desktop) |
| 10k events/s, minimized (feed + store only) | 3.12 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 91 MB | YES (TeamViewer_Desktop) |
| 50k events/s | 18.74 % | 54 | 54 | 0.87 ms / whole-run p99 1.76 / p99.9 4.11 / max 4.84 ms | 185 MB | YES (TeamViewer_Desktop) |
| 50k events/s, minimized (feed + store only) | 9.37 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 161 MB | YES (TeamViewer_Desktop) |
| demo scenario (two lanes, bursts, thermal strip stepping) | 9.37 % | 52 | 52 | 0.74 ms / whole-run p99 1.64 / p99.9 2.32 / max 2.96 ms | 106 MB | YES (TeamViewer_Desktop) |

## Real capture (elevated shell, --autostart)
- remote-desktop session during the run: YES (TeamViewer_Desktop)
- first frame 220 ms; capture ready 48 ms after main (session 1.5 ms, process snapshot at 47.1 ms); first event 1,006 ms after main
| real capture, ambient load | 7.81 % | 7 | 7 | 0.57 ms / whole-run p99 1.75 / p99.9 1.86 / max 1.86 ms | 98 MB | YES (TeamViewer_Desktop) |

