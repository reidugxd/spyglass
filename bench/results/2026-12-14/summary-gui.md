# GUI benchmark run 2026-12-14

- machine: AMD Ryzen 9 3900XT 12-Core Processor           , 32 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass-gui: commit 60c75e3, release build, 6.5 MB
- command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1`; Windows Defender and other software were running as usual.

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 273 ms / 289 ms | 217 ms | n/a |
| --synthetic 10000 | 251 ms / 266 ms | 204 ms | 11 ms |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / worst-second p99 | working set |
|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 / 0.44 ms | 66 MB |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 / 0.00 ms | 65 MB |
| paused, 10k events/s still arriving | 3.12 % | 1 | 1 | 0.31 / 0.52 ms | 92 MB |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / worst-second p99 | working set |
|---|---|---|---|---|---|
| 10k events/s | 14.06 % | 61 | 61 | 1.00 / 3.52 ms | 103 MB |
| 10k events/s, minimized (feed + store only) | 1.56 % | 0 | 0 | 0.00 / 0.00 ms | 88 MB |
| 50k events/s | 21.87 % | 61 | 61 | 1.11 / 3.77 ms | 172 MB |
| 50k events/s, minimized (feed + store only) | 10.93 % | 0 | 0 | 0.00 / 0.00 ms | 150 MB |

## Real capture (elevated shell, --autostart)
- first frame 254 ms; capture ready 43 ms after main (session 0.8 ms, process snapshot at 41.5 ms); first event 1,004 ms after main
| real capture, ambient load | 4.68 % | 5 | 5 | 0.99 / 3.15 ms | 95 MB |

