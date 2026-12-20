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


### Variant: frost=none (cards, new look) (extra args: --backdrop none)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 307 ms / 338 ms | 205 ms | n/a (remote session: none) |
| --synthetic 10000 | 300 ms / 304 ms | 201 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.65 / p99.9 0.65 / max 0.65 ms | 70 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 3.11 % | 1 | 1 | 0.63 ms / whole-run p99 1.52 / p99.9 1.52 / max 1.52 ms | 97 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 17.08 % | 54 | 54 | 1.12 ms / whole-run p99 2.33 / p99.9 3.99 / max 5.53 ms | 107 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 26.27 % | 55 | 55 | 1.05 ms / whole-run p99 3.07 / p99.9 11.43 / max 15.38 ms | 177 MB | none |
| 50k events/s, minimized (feed + store only) | 15.52 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 155 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 10.87 % | 52 | 52 | 1.03 ms / whole-run p99 1.94 / p99.9 3.46 / max 5.13 ms | 109 MB | none |


### Variant: frost=mica (cards, new look) (extra args: --backdrop mica)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 374 ms / 464 ms | 230 ms | n/a (remote session: none) |
| --synthetic 10000 | 301 ms / 350 ms | 202 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.63 / p99.9 0.63 / max 0.63 ms | 70 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 3.11 % | 1 | 1 | 0.65 ms / whole-run p99 1.05 / p99.9 1.05 / max 1.05 ms | 98 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 13.98 % | 54 | 54 | 0.97 ms / whole-run p99 1.62 / p99.9 2.79 / max 3.48 ms | 103 MB | none |
| 10k events/s, minimized (feed + store only) | 3.11 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 26.24 % | 54 | 54 | 0.98 ms / whole-run p99 3.14 / p99.9 5.42 / max 6.99 ms | 173 MB | none |
| 50k events/s, minimized (feed + store only) | 13.97 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 155 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 10.88 % | 52 | 52 | 1.04 ms / whole-run p99 1.97 / p99.9 3.82 / max 4.44 ms | 110 MB | none |


### Variant: frost=acrylic (cards, new look) (extra args: --backdrop acrylic)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 334 ms / 344 ms | 224 ms | n/a (remote session: none) |
| --synthetic 10000 | 342 ms / 438 ms | 239 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 1.04 / p99.9 1.04 / max 1.04 ms | 70 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 3.11 % | 1 | 1 | 0.66 ms / whole-run p99 1.00 / p99.9 1.00 / max 1.00 ms | 98 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 17.07 % | 54 | 54 | 1.04 ms / whole-run p99 2.20 / p99.9 3.71 / max 4.03 ms | 104 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 30.97 % | 55 | 55 | 1.03 ms / whole-run p99 3.17 / p99.9 6.93 / max 17.59 ms | 175 MB | none |
| 50k events/s, minimized (feed + store only) | 17.05 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 155 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 13.97 % | 53 | 53 | 1.02 ms / whole-run p99 1.92 / p99.9 3.35 / max 4.01 ms | 110 MB | none |


### Variant: frost=strong (cards, new look) (extra args: --backdrop strong)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 314 ms / 339 ms | 211 ms | n/a (remote session: none) |
| --synthetic 10000 | 320 ms / 528 ms | 219 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 1.09 / p99.9 1.18 / max 1.18 ms | 83 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 4.66 % | 1 | 1 | 0.63 ms / whole-run p99 1.26 / p99.9 1.78 / max 1.78 ms | 104 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 17.07 % | 54 | 54 | 1.16 ms / whole-run p99 2.69 / p99.9 4.44 / max 10.03 ms | 103 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 29.44 % | 54 | 54 | 1.34 ms / whole-run p99 5.01 / p99.9 7.76 / max 8.96 ms | 176 MB | none |
| 50k events/s, minimized (feed + store only) | 23.23 % | 62 | 62 | 1.05 ms / whole-run no frames ms | 183 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 15.50 % | 52 | 52 | 1.46 ms / whole-run p99 2.73 / p99.9 5.59 / max 7.66 ms | 124 MB | none |

