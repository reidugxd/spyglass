# GUI benchmark run 2026-12-20

- machine: AMD Ryzen 9 3900XT 12-Core Processor           , 32 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass-gui: commit b344136, release build, 18.8 MB
- command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1`; Windows Defender and other software were running as usual.

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 359 ms / 388 ms | 242 ms | n/a (remote session: none) |
| --synthetic 10000 | 368 ms / 408 ms | 245 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.96 / p99.9 0.96 / max 0.96 ms | 68 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 68 MB | none |
| paused, 10k events/s still arriving | 4.65 % | 1 | 1 | 0.57 ms / whole-run p99 1.38 / p99.9 1.38 / max 1.38 ms | 95 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 13.96 % | 54 | 54 | 1.05 ms / whole-run p99 1.84 / p99.9 4.53 / max 4.56 ms | 106 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 91 MB | none |
| 50k events/s | 26.32 % | 55 | 55 | 1.11 ms / whole-run p99 2.78 / p99.9 6.69 / max 8.79 ms | 178 MB | none |
| 50k events/s, minimized (feed + store only) | 15.48 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 154 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 12.40 % | 52 | 52 | 1.12 ms / whole-run p99 2.18 / p99.9 4.39 / max 4.87 ms | 105 MB | none |


### Variant: backdrop=none (extra args: --backdrop,none)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|

### Variant: backdrop=mica (extra args: --backdrop,mica)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|

### Variant: backdrop=acrylic (extra args: --backdrop,acrylic)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|

### Variant: backdrop=none (extra args: --backdrop none)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 371 ms / 399 ms | 249 ms | n/a (remote session: none) |
| --synthetic 10000 | 363 ms / 382 ms | 244 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.78 / p99.9 0.78 / max 0.78 ms | 69 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 68 MB | none |
| paused, 10k events/s still arriving | 3.11 % | 1 | 1 | 0.61 ms / whole-run p99 1.25 / p99.9 1.25 / max 1.25 ms | 96 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 13.98 % | 54 | 54 | 1.09 ms / whole-run p99 1.79 / p99.9 3.41 / max 4.51 ms | 105 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 91 MB | none |
| 50k events/s | 27.94 % | 55 | 55 | 1.16 ms / whole-run p99 3.38 / p99.9 8.02 / max 10.19 ms | 177 MB | none |
| 50k events/s, minimized (feed + store only) | 17.02 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 154 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 13.96 % | 52 | 52 | 1.13 ms / whole-run p99 1.91 / p99.9 3.92 / max 4.33 ms | 106 MB | none |


### Variant: backdrop=mica (extra args: --backdrop mica)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 364 ms / 373 ms | 243 ms | n/a (remote session: none) |
| --synthetic 10000 | 365 ms / 401 ms | 241 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.56 / p99.9 0.56 / max 0.56 ms | 70 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 4.66 % | 1 | 1 | 0.74 ms / whole-run p99 0.98 / p99.9 3.09 / max 3.09 ms | 96 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 13.97 % | 54 | 54 | 1.06 ms / whole-run p99 1.67 / p99.9 4.28 / max 4.31 ms | 107 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 24.79 % | 55 | 55 | 1.13 ms / whole-run p99 2.91 / p99.9 7.73 / max 7.81 ms | 177 MB | none |
| 50k events/s, minimized (feed + store only) | 13.94 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 155 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 13.96 % | 52 | 52 | 1.12 ms / whole-run p99 2.08 / p99.9 3.44 / max 3.49 ms | 106 MB | none |


### Variant: backdrop=acrylic (extra args: --backdrop acrylic)

## Startup (10 runs each; since_process counts from process creation, loader included; since_main from the first line of main)
| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |
|---|---|---|---|
| no feed (window only) | 380 ms / 487 ms | 257 ms | n/a (remote session: none) |
| --synthetic 10000 | 358 ms / 386 ms | 249 ms | 12 ms (remote session: none) |

## Idle CPU (no events arrive, or the view is paused / minimized)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| idle, window visible, no feed | 0.00 % | 0 | 0 | 0.00 ms / whole-run p99 0.59 / p99.9 0.59 / max 0.59 ms | 70 MB | none |
| idle, minimized | 0.00 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 69 MB | none |
| paused, 10k events/s still arriving | 4.66 % | 1 | 1 | 0.56 ms / whole-run p99 1.12 / p99.9 1.12 / max 1.12 ms | 100 MB | none |

## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)
| scenario (seconds 6-25, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / whole-run p99 / p99.9 / max (after 5 s) | working set | remote-desktop session during the run |
|---|---|---|---|---|---|---|
| 10k events/s | 12.44 % | 54 | 54 | 1.05 ms / whole-run p99 1.61 / p99.9 3.08 / max 3.66 ms | 107 MB | none |
| 10k events/s, minimized (feed + store only) | 4.66 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 92 MB | none |
| 50k events/s | 24.75 % | 55 | 55 | 1.10 ms / whole-run p99 3.00 / p99.9 8.85 / max 10.71 ms | 178 MB | none |
| 50k events/s, minimized (feed + store only) | 15.49 % | 0 | 0 | 0.00 ms / whole-run no frames ms | 154 MB | none |
| demo scenario (two lanes, bursts, thermal strip stepping) | 12.41 % | 52 | 52 | 1.11 ms / whole-run p99 1.93 / p99.9 4.07 / max 5.20 ms | 106 MB | none |

