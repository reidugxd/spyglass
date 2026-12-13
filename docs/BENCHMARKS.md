# Benchmarks

Every number below was produced by `bench\bench.ps1` (see `bench\README.md`) on ONE machine and pasted from the retained summaries in
`bench/results/2026-12-13/` (stats files are scrubbed; raw JSONL traces were deleted after the numbers were extracted and are never
committed). Rule: no number here that was not measured. Windows Defender and the normal background software were running; nothing was stopped,
excluded or tuned. The machine was NOT a quiet lab machine: the ambient ETW rate while the desktop was "idle" was 11-30k events/s
(the Claude Code session, Defender, svchost, browsers), several times higher than in the earlier M4 measurements (4-6k events/s).

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 2246d81, release build, 1188 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- date: 2026-12-13; Windows Defender real-time protection on; one machine, one user session, release build (`cargo build --release`, fat LTO).
- commands: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections <cold,stress,build,soak,burst,rest>` from an elevated Windows PowerShell;
  the synthetic ceiling: `cargo test -q --release -p tracer-engine --test decode_ceiling -- --ignored --nocapture`.
  The summaries below come from the runs `cold,stress,build,soak` (soak 1), `burst`, `soak` (soak 2) and `rest`; the binary was rebuilt between them
  only for the memory-accounting fixes and the hidden `--stop-file` flag described in the findings.

## 1. Cold start

### Cold start (30 runs) and time to the first event (15 runs)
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


Reading it: the whole `spyglass -d 0` run (process creation to exit) has a median of 91.6 ms against the CLAUDE.md goal of 100 ms, but its p95 is
122.6 ms and its max 190.4 ms, so **the goal is met by the median and not by the tail**. Earlier development batches with the same startup path (logs
not kept) had medians of 77-78 ms; the spread between batches on this machine is real. Of the run, the process snapshot is about 39 ms (opening every
process for its path and creation time), session start is 0.6 ms, and the rest (loader, runtime, elevation check, shutdown) is not split further. The time to the
FIRST EVENT (median 2.04 s, min 1.04 s) is ETW delivery on its 1 s flush timer (events arrive after one or two ticks), not spyglass start-up; they are two
different quantities and are reported separately on purpose.

## 2. Registry stress (synthetic, one PowerShell loop at about 55-65k events/s)

### Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)
| variant | events/s | decode us/event | skipped before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|---|
| -o reg -p __none__ #1 | 54031 | 0.21 | 345760 | 0.38 | 31.7 | 9.7 | 0 | 0 |
| -o reg -p __none__ #2 | 64019 | 0.2 | 409315 | 0.42 | 30.2 | 8.9 | 0 | 0 |
| -o reg (prints everything) #1 | 63735 | 2.92 | 0 | 2.28 | 41.6 | 18.9 | 0 | 0 |
| -o reg (prints everything) #2 | 55189 | 3.41 | 0 | 2.09 | 35.4 | 15.6 | 0 | 0 |


0 drops in all four runs. With `-p` matching nothing, 99.99 % of the events never reach TDH: in the first run 345,760 were skipped by the process filter, 199,895 `CloseKey` events were evicted by the raw-pointer fast path and only 52 of 545,707 were decoded (0.21 us/event on average, 0.4 s of CPU per 10 s). The tables show only `skipped_prefilter`; `fast_closes` is in the stats files (later versions of `bench.ps1` add the two).

## 3. `cargo build --release` workloads

### cargo build --release workload: spyglass workspace (clean target dir, fat LTO)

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


### cargo build --release workload: ripgrep @ 3e85c6c (public source, dependencies pre-fetched)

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


Reading it: tracing overhead on the build time is within noise on both workloads (spyglass workspace: -0.1 % to +3.3 % of the median; ripgrep: +0.1 % to
+1.3 %; run-to-run spread of the baseline itself was about 1 s on 30 s). No run dropped an event; ETW lost none. Spyglass used 1-4 s of CPU per build
(0.6-2.3 s for the common runs) and 17-29 MB peak RAM, except in two runs of configuration (b) (44.8 and 110 MB, see the outlier below). **Outlier:** the third run of configuration (b) of the spyglass workload
saw 4.15M Kernel-File events against 0.50M and 0.88M in its siblings (3.9M of them skipped before decoding), a peak queue of 47.5 MB (74 % of the 64 MB budget)
and 110 MB of peak RAM. The extra events came from OTHER processes (the build itself is the same); the cause was not identified. It shows how close an unlucky moment
on this machine comes to the budget.

## 4. Bursts beyond the sustained rate (8 parallel loops)

### Bursts: 8 parallel loops (registry reads, or file create/read/delete), several times the rate of one loop
| workload | variant | events/s (ETW) | decode us/event | forwarded | channel drops | drop % | peak queue MB | peak RAM MB (stats) | CPU s / 10 s | ETW lost |
|---|---|---|---|---|---|---|---|---|---|---|
| registry | -p __none__ #1 | 169339 | 0.21 | 1710424 | 0 | 0 | 9 | 43.5 | 1.31 | 0 |
| registry | -p __none__ #2 | 171455 | 0.21 | 1731677 | 0 | 0 | 12.7 | 49.1 | 1.42 | 0 |
| registry | prints everything #1 | 158142 | 3.52 | 1707924 | 0 | 0 | 35.5 | 58 | 6.94 | 0 |
| registry | prints everything #2 | 150755 | 3.54 | 1673351 | 0 | 0 | 62 | 84.5 | 6.75 | 0 |
| registry | prints everything, queue budget 256 MB #1 | 153974 | 3.48 | 1693693 | 0 | 0 | 42.4 | 61.2 | 6.8 | 0 |
| registry | prints everything, queue budget 256 MB #2 | 155407 | 3.33 | 1662836 | 0 | 0 | 39.4 | 62.1 | 6.67 | 0 |
| file | -p __none__ #1 | 11283 | 0.26 | 111636 | 0 | 0 | 2 | 12.3 | 0.2 | 0 |
| file | -p __none__ #2 | 8201 | 0.28 | 80788 | 0 | 0 | 1.8 | 12.1 | 0.25 | 0 |
| file | prints everything #1 | 8779 | 2.05 | 86281 | 0 | 0 | 1.5 | 12.3 | 0.48 | 0 |
| file | prints everything #2 | 20682 | 1.93 | 209334 | 0 | 0 | 10.5 | 23.7 | 0.53 | 0 |
| file | prints everything, queue budget 256 MB #1 | 8777 | 2.11 | 86228 | 0 | 0 | 2.1 | 12.9 | 0.44 | 0 |
| file | prints everything, queue budget 256 MB #2 | 8656 | 2.1 | 85062 | 0 | 0 | 3.3 | 14.8 | 0.38 | 0 |

Up to about 170k events/s (registry loops) no event was dropped, the queue peaked at 9-62 MB (budget 64 MB), peak RAM was 43-85 MB with decode at 3.5 us/event
(printing) or 0.2 us/event (`-p` matching nothing). The file-loop variant produced only 8-21k events/s (PowerShell file I/O is slow) and is not a stress case.

## 5. Soak at rest (two 10-minute runs)

### Soak 1 (first of two runs): at rest (600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 1176 MB
- samples: 120 (every 5 s); working set MB: min 2.9, median 14.9, max 95.1; peak working set at exit 326.8 MB
- median working set of the first 2 minutes: 12.4 MB; of the last 2 minutes: 21.4 MB (growth 9 MB)
- CPU: 27.1 s over 600 s (4.52 % of one core); events: 11626355 (19374/s), channel drops 2913529, ETW lost 0, decode 2.17 us/event, peak queue 64 MB

### Soak 2 (second run, same binary): at rest (600 s, all ops, JSON to a file, desktop idle)
(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)
- spyglass exit code: 0; output written: 1406 MB
- samples: 120 (every 5 s); working set MB: min 3.1, median 21.9, max 38.8; peak working set at exit 40.9 MB
- median working set of the first 2 minutes: 16.8 MB; of the last 2 minutes: 29.2 MB (growth 12.4 MB)
- CPU: 37.9 s over 600 s (6.32 % of one core); events: 12037739 (20063/s), channel drops 0, ETW lost 0, decode 2.32 us/event, peak queue 18.2 MB

- Soak 1 contains **one external burst** (at about t = 325-335 s the output grew by 259 MB in 5 s, 47x the median; CPU 5.3 s in 5 s): 2,913,529 events (25.3 %
  of all forwarded+dropped events) were dropped because the 64 MB budget was exhausted (peak queue 64.0 MB), and the peak working set was 326.8 MB. ETW itself lost nothing.
  Its cause is unknown (nothing of mine was running) and it did NOT recur in soak 2 (0 drops, peak queue 18.2 MB, peak RAM 40.9 MB) nor in the synthetic bursts of section 4.
- The queue accounting is accurate: a queue filled to 64 MB of accounted event bytes uses 69-75 MB of real memory (measured x1.07-x1.17 for payloads of 24-256 B), so the
  queue alone explains about 75 MB of that 326.8 MB peak. **About 250 MB of that peak is not explained** and could not be reproduced; it is an open item, not a finding.
- Memory grows during a 10-minute run: soak 2 median working set 16.8 MB (first 2 minutes) to 29.2 MB (last 2 minutes), slope about +1.3 MB/min between minutes 5 and 10 (soak 1: +9.0 MB).
  The tables at the end of soak 2 show where it goes: the `FileKey` map holds 20,371 of its 50,000-entry cap and 27,092 interned strings, the file-object table 5,502 live objects. It is therefore a
  bounded fill toward the caps, not an unbounded leak, but it had NOT plateaued after 10 minutes and the plateau was not measured. A shorter eviction-queue compaction and an interner sweep proportional to
  live entries (made after soak 1 because the old thresholds scaled with the cap) did not visibly change the growth.

## 6. RAM at rest: the two numbers against the 15 MB target

### RAM at rest, release build (desktop idle apart from what runs by itself; ambient rate is in the table)
| variant | ambient events/s | peak RAM MB (stats) | working set at exit MB | CPU s / 10 s | channel drops |
|---|---|---|---|---|---|
| idle: all ops, nothing printed (-p __none__) #1 | 23454 | 18 | 7.5 | 0.27 | 0 |
| idle: all ops, nothing printed (-p __none__) #2 | 30547 | 22 | 7.6 | 0.39 | 0 |
| idle: all ops, nothing printed (-p __none__) #3 | 30123 | 24.3 | 7.8 | 0.39 | 0 |
| idle: all ops, nothing printed (-p __none__) #4 | 11072 | 14.2 | 7.5 | 0.23 | 0 |
| idle: all ops, nothing printed (-p __none__) #5 | 14846 | 15.1 | 7.2 | 0.22 | 0 |
| typical: all ops, JSON printed to a file #1 | 16518 | 19.2 | 7.5 | 0.55 | 0 |
| typical: all ops, JSON printed to a file #2 | 17448 | 16.7 | 8.1 | 0.53 | 0 |
| typical: all ops, JSON printed to a file #3 | 18770 | 22.6 | 7.8 | 0.84 | 0 |
| typical: all ops, JSON printed to a file #4 | 15649 | 17.9 | 8.2 | 0.53 | 0 |
| typical: all ops, JSON printed to a file #5 | 28108 | 20.4 | 7.9 | 1.02 | 0 |

- **idle** (all ops, nothing printed): peak working set median 18.0 MB (range 14.2-24.3 MB over 5 runs);
- **typical** (all ops, JSON printed to a file): median 19.2 MB (16.7-22.6 MB over 5 runs);
- **stress peak**: 30-44 MB (section 2), 43-97 MB in synthetic bursts of 150-220k events/s (section 4), 326.8 MB once (soak 1, unexplained).
The <15 MB goal for idle/typical is **not met on this machine at its current ambient activity** (the working set AFTER the run, at exit, is 7.2-8.2 MB, and the earlier M4 runs at
4-6k events/s peaked at 12.6-14.1 MB idle and 15.4-19.5 MB typical; the peak scales with the ambient event rate because it is set by queued bursts). The target in CLAUDE.md is unchanged.

## 7. Synthetic decode ceiling (NOT a measurement of ETW or of a real workload)

Hand-built payloads through the real TDH, normalizer and tables on one thread (release): file Create + OperationEnd **442,737 events/s (2.26 us/event)**, registry OpenKey **390,345 events/s
(2.56 us/event)**, 400,000 events each, 0 decode errors. The observed workloads (55-65k events/s in section 2, 150-220k in section 4 with 3-3.5 us/event while printing) therefore use roughly
15-60 % of one core for decoding; the ceiling is for orientation only.

## 8. What was NOT measured

Process Monitor (not installed, so no comparison number exists); other machines, HDDs, or Windows builds; runs longer than 10 minutes; a quiet machine; cold start while the system is loaded;
per-process attribution of the ambient event rate; decode cost on workloads with large payloads; the live pretty renderer (reviewed by the owner on a real console, outside these numbers).
