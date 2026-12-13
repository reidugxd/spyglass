# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 2246d81, release build, 1188 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: cold, stress, build, soak; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections cold,stress,build,soak`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Cold start
**spyglass -d 0 --stats** (process creation to exit: runtime start, elevation check, session start, process snapshot, shutdown), 30 of 30 runs OK:

| metric | median | p95 | min | max |
|---|---|---|---|---|
| wall time of the whole run (ms) | 91.6 | 122.6 | 76.3 | 190.4 |
| session ready, from main (ms) | 0.6 | 0.9 | 0.5 | 0.9 |
| snapshot done, from main (ms) | 39 | 44.2 | 35.6 | 44.5 |

**Time to the first event line** on stdout (process creation to the first event after the header; measures ETW delivery, which batches events on a 1 s flush timer, plus spyglass start), 15 of 15 runs:

| median (ms) | p95 (ms) | min (ms) | max (ms) |
|---|---|---|---|
| 2039 | 2045.1 | 1042.4 | 2045.1 |

## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 54031 | 0.21 | 345760 | 0.38 | 31.7 | 9.7 | 0 | 0 |
| -o reg -p __none__ #2 | 64019 | 0.2 | 409315 | 0.42 | 30.2 | 8.9 | 0 | 0 |
| -o reg (prints everything) #1 | 63735 | 2.92 | 0 | 2.28 | 41.6 | 18.9 | 0 | 0 |
| -o reg (prints everything) #2 | 55189 | 3.41 | 0 | 2.09 | 35.4 | 15.6 | 0 | 0 |

## cargo build --release workload: spyglass workspace (clean target dir, fat LTO)

| configuration | run | build s | exit | file events | registry events | process events | decode us/event | skipped before decode | drops | ETW lost | spyglass CPU s | spyglass peak RAM MB | peak queue MB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| baseline (no spyglass) | 1 | 31.6 | 0 | - |
| baseline (no spyglass) | 2 | 30.6 | 0 | - |
| baseline (no spyglass) | 3 | 30.6 | 0 | - |
| (a) whole system, all ops | 1 | 30.6 | 0 | 498179 | 176262 | 8897 | 2.16 | 0 | 0 | 0 | 2.1 | 23.2 | 7.4 |
| (a) whole system, all ops | 2 | 31.3 | 0 | 609544 | 182549 | 8896 | 2.2 | 0 | 0 | 0 | 2.3 | 29.2 | 11.7 |
| (a) whole system, all ops | 3 | 30.6 | 0 | 493933 | 175031 | 8667 | 2.23 | 0 | 0 | 0 | 2.1 | 24.4 | 8.5 |
| (b) -p cargo.exe --children -o file,reg,proc | 1 | 30.6 | 0 | 502649 | 180392 | 329 | 1.09 | 266595 | 0 | 0 | 1.3 | 22.2 | 5.8 |
| (b) -p cargo.exe --children -o file,reg,proc | 2 | 33.4 | 0 | 877255 | 239079 | 330 | 0.74 | 675145 | 0 | 0 | 1.6 | 44.8 | 17.1 |
| (b) -p cargo.exe --children -o file,reg,proc | 3 | 31.6 | 0 | 4151550 | 195536 | 335 | 0.38 | 3917148 | 0 | 0 | 4 | 110 | 47.5 |
| (c) -p __none__ (pure filter cost) | 1 | 30.9 | 0 | 597673 | 266999 | 13163 | 0.26 | 696298 | 0 | 0 | 1.3 | 23.4 | 5.7 |
| (c) -p __none__ (pure filter cost) | 2 | 30.6 | 0 | 518934 | 194552 | 8958 | 0.27 | 575626 | 0 | 0 | 0.9 | 19.1 | 4 |
| (c) -p __none__ (pure filter cost) | 3 | 30.3 | 0 | 485638 | 179622 | 8902 | 0.27 | 537195 | 0 | 0 | 0.6 | 17.2 | 3.2 |

Median build time: baseline (no spyglass) = 30.6 s; (a) whole system, all ops = 30.6 s (-0.1% vs baseline); (b) -p cargo.exe --children -o file,reg,proc = 31.6 s (3.3% vs baseline); (c) -p __none__ (pure filter cost) = 30.6 s (-0.1% vs baseline).

## cargo build --release workload: ripgrep @ 3e85c6c (public source, dependencies pre-fetched)

| configuration | run | build s | exit | file events | registry events | process events | decode us/event | skipped before decode | drops | ETW lost | spyglass CPU s | spyglass peak RAM MB | peak queue MB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| baseline (no spyglass) | 1 | 17.1 | 0 | - |
| baseline (no spyglass) | 2 | 17.1 | 0 | - |
| baseline (no spyglass) | 3 | 17.1 | 0 | - |
| (a) whole system, all ops | 1 | 17.1 | 0 | 307940 | 119429 | 6405 | 2.35 | 0 | 0 | 0 | 1.1 | 19.8 | 5.8 |
| (a) whole system, all ops | 2 | 17.3 | 0 | 315717 | 126054 | 6366 | 2.54 | 0 | 0 | 0 | 1.8 | 21.4 | 7.3 |
| (a) whole system, all ops | 3 | 17.3 | 0 | 314482 | 131538 | 6631 | 2.41 | 0 | 0 | 0 | 1.4 | 21.3 | 6.1 |
| (b) -p cargo.exe --children -o file,reg,proc | 1 | 17.4 | 0 | 291694 | 111994 | 240 | 1.51 | 137719 | 0 | 0 | 0.8 | 20 | 5.9 |
| (b) -p cargo.exe --children -o file,reg,proc | 2 | 17.1 | 0 | 320634 | 124451 | 250 | 1.34 | 172060 | 0 | 0 | 1 | 22.2 | 8.3 |
| (b) -p cargo.exe --children -o file,reg,proc | 3 | 17.1 | 0 | 290039 | 111858 | 237 | 1.36 | 136794 | 0 | 0 | 1 | 19 | 5.5 |

Median build time: baseline (no spyglass) = 17.1 s; (a) whole system, all ops = 17.3 s (1.3% vs baseline); (b) -p cargo.exe --children -o file,reg,proc = 17.1 s (0.1% vs baseline).

## Soak at rest (600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 1176 MB
- samples: 120 (every 5 s); working set MB: min 2.9, median 14.9, max 95.1; peak working set at exit 326.8 MB
- median working set of the first 2 minutes: 12.4 MB; of the last 2 minutes: 21.4 MB (growth 9 MB)
- CPU: 27.1 s over 600 s (4.52 % of one core); events: 11626355 (19374/s), channel drops 2913529, ETW lost 0, decode 2.17 us/event, peak queue 64 MB

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
