# GUI benchmark run 2026-12-21

- machine: AMD Ryzen 9 3900XT 12-Core Processor           , 32 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass-gui: commit aeebd7b, release build, 18.9 MB
- command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1`; Windows Defender and other software were running as usual.


### Variant: final: Auto glass (default Mica) (extra args: )

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 382 ms / 517 ms | 255 ms | n/a (remote session: none) |
| --synthetic 10000 | 381 ms / 418 ms | 261 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.73 / p99.9 0.73 / max 0.73 ms | 70 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 6.21 % | 1 | 1 | 0.44 ms / whole-run p99 0.88 / p99.9 1.82 / max 1.82 ms | 104 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 15.52 % | 54 | 54 | 1.06 ms / whole-run p99 1.70 / p99.9 4.04 / max 4.05 ms | 106 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 26.29 % | 55 | 55 | 1.14 ms / whole-run p99 2.94 / p99.9 8.32 / max 17.86 ms | 177 MB | none |
| 50k events/s, minimized (feed + store only) | 15.48 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 155 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 12.42 % | 52 | 52 | 1.21 ms / whole-run p99 1.93 / p99.9 2.80 / max 3.15 ms | 106 MB | none |

