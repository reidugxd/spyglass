# MORNING REPORT 2026-12-14 (overnight run, elevated, no git push)

**Commits (master):** `d6470b0` M5.1 overnight results and instruments, `a928154` M6 live TUI, `185ef3e` CLAUDE.md status, `3a853fc` M6 code-review fixes, `13aa15d` M7 Step 0 spike.
(`/code-review medium` ran once over M5.1+M6: 7 findings, 5 fixed, 2 documented as intended limits; not run on the throwaway spike.) Tests: fmt, clippy -D warnings and `cargo test --workspace` green; the admin live tests (M0-M4) passed before the runs; no `Spyglass-Trace` session left.

**M5.1 gates:**
- Flat soak: **MET.** 60 min, 36.8M events, working-set slope minutes 5-60 = **0.00 MB/min** (30-60: -0.03). The old +0.25..+0.39 MB/min was warm-up (9.5 -> ~19 MB over the first ~20 min, then flat). **Slope source: none left after the plateau**; the warm-up is the FileKey map, interner and heap commit filling. ETW buffers excluded (constant 3.4 MB).
- Burst that fills the 64 MB budget: **NOT MET.** The queue does fill (64 MB, 46-51 % dropped, 0 ETW lost) and its accounting holds, but peak working set is **88.4-96.3 MB against my pre-set 82.5** (fixed 10.1 + 64 + 8.4); the real overhead at 64 MB is 14.3-22.2 MB. Gate not changed to fit. Options for you: smaller default budget (32 MB peaks ~32 MB lower) or accept "~90 MB during a sustained burst".
- **Unexplained, open:** the soak caught a real external burst (BackgroundDownload.exe: 648k file events in one second, 1.95M events/s counted): peak WS **198.7 MB**, of which ~100-150 MB was private memory outside our heap, queue, tables and ETW buffer pool, gone within ~5 s (details section 11.2). The `VirtualQuery` instrument that would name its owner exists now (`--mem-log` field `vm`) but the burst has not recurred under it and burstgen cannot reach that rate.
- 15 MB idle target: unchanged and still not met under ambient load (soak steady state ~19 MB at 10k events/s).

**M6 (TUI), `spyglass --tui`:** done and unit-tested (view layer 4M events/s, snapshot 5 us; frames rendered to a test buffer), **never run on a real console by me** (no TTY here): please try it, `cargo run -p tracer-tui --example preview` shows a frame as text.
Visual defaults (all in `crates/tracer-tui/src/theme.rs`, one constant each): 30 fps; side panel 40 columns, hidden below 110 terminal columns (Tab toggles); colors process magenta / image blue / file green / registry yellow, failures red + bold status name, unresolved paths dim italic;
columns time 12 (local `HH:MM:SS.mmm`; JSON `ts` stays UTC), `process:pid` 20, kind 5, op 11, then the path shortened in the middle; sparkline panel 6 rows, top-10 lists; event store 32 MB (`--tui-store`); successful OpenKey hidden until `o`; scroll step 1 row; help on `?`.
Choices (owner approved 2026-12-14; times now local): `q`/Ctrl+C to quit but Esc does not, filter applies while typing.

**M7 Step 0 (no pick made):** 1M rows + 10k events/s, interleaved 2 reps, live mode: **egui** 99 MB RAM, 9.5 % CPU (29 fps), 250 ms first frame, 5.6 MB binary, MIT/Apache; **slint** 119 MB, 22 % CPU (60 fps, not equalized), 300 ms, 12.0 MB binary, needs the AboutSlint widget in an About dialog or a "Made with Slint" badge on the download page (Royalty-free 2.0; GPL otherwise). Both scroll smoothly (no frame over 4 ms / 18.2 ms). Full table and caveats: section 13.

**What needs you:** (1) look at `--tui` on a real console and send visual feedback; (2) choose egui or slint; (3) decide the burst budget (keep 64 MB / lower it); (4) say whether to chase the 100-150 MB non-heap burst memory (needs a generator above 600k events/s or a recurrence of the external burst); (5) cargo fetched `ratatui`, `egui`/`eframe`, `slint` and their dependencies into `~/.cargo` (a normal build effect, nothing installed system-wide) and the spikes pop up two windows for ~4 minutes; I kept both spike projects outside the workspace so CI is unaffected.

---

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

## 9. M5.1 Phase B: where the memory goes (INTERIM: measurements only, no fix made yet)

Same machine and day as above (2026-12-13, 23:25-23:47). Binary: commit c1c2a40 plus the uncommitted M5.1 instrumentation, built with
`--features mem-profile` (counting allocator; every other build option unchanged) except the A/B, which compares the plain M4 (`2246d81`) and
M5 (`c1c2a40`) binaries. Commands: `bench.ps1 -Sections burstfile,idle60 -MemLog`, `-Sections ab -ExeA <m4> -ExeB <m5>`,
`-Sections build -SkipRipgrep -BuildOnly a,b -BuildReps 2`, `-Sections soak -MemLog` (summaries and timelines in `bench/results/2026-12-13/`;
the M5.1 files are the ones with the `232516`, `233224` and `233459` suffixes and `summary-ab.md`).

### 9.1 File burst with drops (burstgen: 8 threads create/write/read/delete files for 11 s; all ops, no `-p`, JSON to a file)
| queue budget | run | file events/s (ETW) | drops | peak queue MB | WS max / last MB | private max MB | heap live max MB |
|---|---|---|---|---|---|---|---|
| 8 MB | #1 | 26,852 | 12.3 % | 8.0 | 24.4 / 16.2 | 18.3 | 9.7 |
| 8 MB | #2 | 23,043 | 4.3 % | 8.0 | 23.7 / 13.8 | 18.4 | 8.8 |
| 64 MB | #1 | 23,303 | 0 | 9.4 | 26.1 / 13.9 | 21.0 | 10.0 |
| 64 MB | #2 | 23,139 | 0 | 9.7 | 25.3 / 13.8 | 20.3 | 10.5 |

- **The soak-1 event was NOT reproduced.** burstgen reaches 23-27k file events/s (the busiest second of the whole system, with ambient
  load, was 66-76k events/s; its busiest process was burstgen with 33.7k file events in one second, then Defender and a PowerShell helper).
  The "about 290k events/s" of soak 1 is an estimate from 2.9M drops in about 10 s and could not be measured or attributed after the fact.
- At this rate the working set stays at 24-26 MB (about 10 fixed + queue/heap up to 10-12 + about 5 outside the heap) and falls back to 14-16 MB
  within about 3 s of the end of the burst. The containers are small (estimated 2.4-2.7 MB in total at the end). **Hypotheses H1-H3 (tombstone
  queue, pending creates, capacity never shrinking) cannot explain 250 MB at this rate**; they scale with the event rate and were not tested at
  the rate of soak 1. What the data confirms: capacity is never given back (`file.tombstones.order` cap 32,768 and `file.pending.order` cap 8,192-32,768
  stay after the burst; est. under 1 MB each).
- After the burst the process does not return to its pre-burst size: 64 MB run #1: working set 9.4 MB at t = 1 s, 13.5-14.9 MB afterwards; private bytes
  4.3 -> 8.3-9.3 MB; heap live 0.2 -> 2.6 MB (containers 2.3 MB of it); so about 4.4 MB stay, 2.4 MB of them live tables and about 2 MB held by the allocator or outside the heap.

### 9.2 `FileKey` fallback (counters added in M5.1; "age" = inserts into the key map since the key was learned)
| run | lookups | by FileObject | by FileKey (fallback) | key known to neither | fallback age <1k / <4k / <16k / >=16k | NameDelete hit / miss |
|---|---|---|---|---|---|---|
| soak 10 min, all ops | 137,934 | 103,588 | 920 (0.67 %) | 33,426 | 613 / 307 / 0 / 0 | 873 / 25 |
| build (a) #1 | 88,955 | 70,856 | 1,386 (1.6 %) | 16,713 | 1,083 / 303 / 0 / 0 | 897 / 12 |
| build (a) #2 | 118,500 | 75,158 | 677 (0.57 %) | 42,665 | 202 / 475 / 0 / 0 | 1,316 / 628 |
| build (b) #1 | 54,206 | 53,235 | 14 (0.03 %) | 957 | 14 / 0 / 0 / 0 | 356 / 2 |
| build (b) #2 | 54,283 | 53,308 | 8 (0.02 %) | 967 | 8 / 0 / 0 / 0 | 338 / 3 |
| burst 8 MB #1 / #2 | 62,658 / 48,642 | 44,015 / 45,160 | 105 / 35 | 18,538 / 3,447 | 72/2/31/0 ; 10/0/25/0 | 1,384/134 ; 13/4,388 |
| burst 64 MB #1 / #2 | 53,132 / 48,167 | 50,717 / 44,990 | 50 / 12 | 2,365 / 3,165 | 45/0/5/0 ; 8/0/4/0 | 15/7,637 ; 27/6,903 |

- The fallback resolves 0.02-1.6 % of lookups. Of 3,207 fallback hits in all runs, **0 were 16k inserts old or older**, 65 (2 %, all in the synthetic burst, where one
  burst inserts 13k keys in 12 s) were 4k-16k old, and the rest (98 %) were under 4k old.
- A much larger loss is files that neither map knows: 19-36 % of lookups in the soak and the whole-system build (opened before the trace or by processes whose
  names were never seen). No cap changes that; only a file rundown would.
- Under create/delete churn (burstgen) `NameDelete` almost never finds its key (13-27 hits against 4,388-7,637 misses) while `NameCreate` inserts 11-13k keys: the key map then
  fills at about 1k keys/s and only the cap removes entries. At rest `NameDelete` mostly hits (873 of 898). This is the likely mechanism of the slow fill seen in the M5 soak.
- `Create` (12) carries no `FileKey`: a key is learned only from `NameCreate` or from the first Read/Write/path event of an object that already resolves. Refcounting keys
  by FileObject therefore cannot start at the open; a key learned from `NameCreate` has no FileObject at all.
- Under `-p`, `NameCreate`/`NameDelete` of unselected processes are skipped before decoding (only `Close`/`CloseKey` have a fast path), so deleted keys of other processes are never evicted.

### 9.3 Idle: M4 against M5 (interleaved A,B,A,B; 5 runs per cell, 10 s each; ambient 8-10k events/s, one run 20k)
| exe | helper PowerShell | median peak RAM MB | min-max | median ambient events/s |
|---|---|---|---|---|
| M4 | no | 13.4 | 12.7-19.6 | 9,194 |
| M5 | no | 12.9 | 12.8-13.8 | 8,333 |
| M4 | yes | 16.0 | 13.6-16.6 | 9,964 |
| M5 | yes | 14.1 | 12.9-17.3 | 9,266 |

- **No real growth between M4 and M5**: the two binaries are within noise of each other (M5 is not higher in any cell). The 12.6-14.1 MB (M4 notes) against 18.0 MB (M5 table)
  is methodology: the M5 `rest` runs had 11-30k events/s of ambient load (the M4 notes 4-6k) and spawn a PowerShell helper during every run, which alone adds about 1-3 MB at the peak.
  The one run at 20k events/s (M4 binary) peaked at 19.6 MB, in line with the peak following the ambient rate.
- **Fixed part**: `-d 0` (no events at all) peaks at **10.1 MB** in both binaries, so two thirds of the 15 MB target is paid before the first event.
- Where the idle megabytes go (60 s idle, mem-log, ambient 11.2k events/s): working set median 11.0 MB, private 5.7 MB, heap live 0.2 MB (peak 6.8 MB in the allocator counters:
  event bursts shorter than the 1 s sample). So steady state is about 5 MB resident image/DLL pages + about 5 MB private memory outside the live heap + 0.2 MB of live data,
  and the 20.3 MB peak is that plus up to about 7 MB of queued events during an ambient burst. (A `-d 0` run with the counting allocator was not made; the split of the fixed
  private memory between allocator and other sources is not measured.)

### 9.4 Soak, 10 minutes, all ops (mem-profile build, 0 drops, 9.7k events/s, peak queue 8.9 MB)
- Working-set slope minutes 5-10: **+0.39 MB/min** (gate is +-0.2): the gate is NOT met. Median working set 12.2 MB (first 2 min) -> 16.2 MB (last 2 min).
- What grew, as medians of the first and last 2 minutes: private 7.3 -> 11.5 MB (+4.2), live heap 1.1 -> 1.7 MB (+0.6), containers 0.5 -> 1.1 MB (+0.6), `FileKey` entries 167 -> 627.
  **Most of the growth is private memory that is not live heap (+3.6 MB)**, i.e. memory the allocator holds after use, or something outside the heap; the tables are not the driver in this run
  (the `FileKey` map ended with 635 entries, against 20,371 in the M5 soak 2 at 20k events/s).
- Not yet separated: allocator retention/fragmentation (H4) against memory outside the heap such as ETW consumer buffers (H5). A committed-versus-allocated reading of the process heap is the next instrument.

## 10. M5.1 Phase C: after the fixes (2026-12-14; results in `bench/results/2026-12-14/`)

Binary: the M5.1 working tree (not yet committed). What changed in the code: `FileKey` map capped at 16,384 (was 50,000); `NameDelete` of unselected
processes evicts its key without decoding; the queue budget is reserved from the payload length BEFORE the event is copied (a dropped event allocates
nothing) and `footprint()` is fitted to the measured cost; the tombstone and pending-create queues are bounded by their live entries instead of by the
event rate; sparse maps and queues give their capacity back once a second; the process heap is compacted once a second while the queue is nearly empty
(`--no-heap-compact` turns it off). The first full run was cut short on purpose (the machine was needed), so `summary-run0-nocompact-ambient25k.md` is a
valid burst/idle run WITHOUT compaction but at 25k events/s of ambient load; it is kept only as the run that first showed the heap probe numbers.

### 10.1 The finding that moved the work: the process heap holds memory it does not use
`HeapSummary` on the process heap (probe added in M5.1, in `--stats` and `--mem-log`, default build): **committed 7.9-11.6 MB for 0.2-1.5 MB allocated**, at idle and after
bursts, with compaction off. The queue's burst memory is freed to the allocator and stays committed.

### 10.2 Footprint fit (`cargo test --release -p etw-core real_memory_versus_budget -- --ignored`, queue filled to 64 MB)
| payload | real MB for 64 MB accounted, before | after the fit |
|---|---|---|
| 24 B | x1.17 | x0.99 |
| 64 B | x1.18 | x1.03 |
| 128 B | x1.12 | x1.02 |
| 256 B | x1.07 | x1.01 |

The accounted cost per event is now about 15 % higher, so the same 64 MB budget holds correspondingly fewer events (441,505 instead of 524,288 events of 24 B).

### 10.3 Compaction, quick A/B (same session, one run of each; NOT interleaved, ambient load differed)
| | compaction ON | compaction OFF |
|---|---|---|
| idle 60 s, ambient events/s | 7,498 | 9,926 |
| idle 60 s, peak RAM (`--stats`) / WS max / private max | 14.6 / 12.6 / 7.9 MB | 20.8 / 17.5 / 12.1 MB |
| heap committed at exit | 1.9 MB | 5.0 MB |
| burst, 4 runs: peak WS (sampled) | 26.3, 26.5, 28.1, 26.3 MB | 26.3, 25.9, 25.5, 28.2 MB |
| cost | 58 runs, 0.9 ms in total (idle); 14 runs, 0.4 ms (burst) | - |

The idle difference is in the direction of the fix but the two arms had different ambient load, so it is a hint, not a result. The burst peak is unchanged (it happens
during the burst). Drops and ETW lost are the same in both arms (0 lost; drops only at the 8 MB budget, 6-13 %).

### 10.4 Soak, 10 minutes, compaction ON (mem-profile build, 8.9k events/s, 0 drops, 0 ETW lost, decode 2.25 us/event, peak queue 17.8 MB)
- Working-set slope, minutes 5-10: **+0.34 MB/min** by the external 1-s sampler (+0.25 MB/min by the `--mem-log` working set). The gate (+-0.2 MB/min) is **NOT met**;
  it is also not clearly different from the +0.39 MB/min of the soak before the fixes (section 9.4). Median working set 12.6 -> 16.6 MB (first/last 2 minutes), peak at exit 33.8 MB.
- Medians first -> last 2 minutes: private 7.2 -> 11.0 MB; process heap committed 4.6 -> 7.2 MB, allocated 0.9 -> 1.2 MB; containers (estimated) 0.4 -> 0.7 MB.
  In minutes 5-10 the **heap commit is flat (-0.006 MB/min) while private bytes still grow +0.16 MB/min**: what keeps growing is not the heap (and not the tables:
  `FileKey` map 441 -> 1,438 entries). Compaction did not stop the heap from holding committed-but-free memory (committed minus allocated 3.7 -> 6.0 MB with 530 compactions
  of 7.4 ms in total). The source of the remaining growth is not identified; ETW's own consumer buffers are the untested candidate (`NumberOfBuffers` of the session was not recorded).
- `FileKey` after the cap change: 142,676 lookups, 869 (0.6 %) by fallback, ages 561 under 1k and 308 under 4k, none older: the smaller cap lost nothing measurable.
- `NameDelete`: 796 hits, 38 misses at rest.

### 10.5 RAM at rest, default release build, compaction ON (5 runs per row; the ambient rate varied from 8k to 45k events/s during the session)
| variant | ambient events/s | peak RAM MB (`--stats`) |
|---|---|---|
| idle (all ops, nothing printed) | 8,380 / 8,588 | 13.1 / 13.0 |
| idle | 11,587 | 15.1 |
| idle | 39,105 / 44,960 | 23.9 / 24.0 |
| typical (JSON printed to a file), 5 runs at 7.7k-13.0k | | median 16.5, range 14.3-21.6 |

Working set at exit 7.5-8.6 MB. **The target of 15 MB is met at idle only when the ambient load is about 8k events/s, and not for typical use (median 16.5 MB) or at
high ambient load.** The target was not changed.

### 10.6 Burst gate
At the 8 MB budget the peak working set was 25.8-26.8 MB over 6 runs (the two in `summary-run0-nocompact-ambient25k.md` and the four of the A/B): 10.1 MB fixed (`-d 0`) + 8.0 MB queue + about 8.4 MB for everything else (documented fixed overhead F: allocator
retention, tables of 2-3 MB, ETW buffers; not split further). The 64 MB budget was never filled (peak queue 10-14 MB: burstgen reaches only 23-31k file events/s here), so
"within budget" is verified only for the 8 MB budget. The soak-1 burst (about 290k events/s) was never reproduced.

### 10.7 Status of the M5.1 gate
- **M5.1 is committed as PARTIAL.** Flat working set after warm-up (+-0.2 MB/min): **NOT met** (+0.25 to +0.34 MB/min). Open: find what grows outside the process heap.
- Synthetic burst within budget + documented overhead: met at 8 MB with F = 8.4 MB; **UNTESTED at the default 64 MB budget** (the budget was never filled: the generator is slower than the decoder).
- Idle 12.6-14.1 -> 18.0 MB: explained (ambient load and the helper process of the `rest` runs; M4 and M5 binaries are equal).
- Unproven and kept on: heap compaction (hint at idle, no effect on the soak slope or the burst peak). Longest single compaction: not recorded in these runs (the `--stats`
  line `longest=` was added afterwards).

## 11. M5.1 overnight gate run (2026-12-14, elevated, `bench\overnight.ps1`; summaries in `bench/results/2026-12-14/`)

Binary: working tree after commit f65f70a plus the new instruments (ETW buffer counters and, from the last run on, a `VirtualQuery` breakdown in `--mem-log`; hidden `--debug-stall`).
Regression before the runs: fmt, clippy `-D warnings`, `cargo test --workspace` 3 times, and the admin `--ignored` live tests (M0-M4 acceptance, 1 thread): all green, `logman query -ets` empty afterwards.

### 11.1 Soak, 60 minutes, all ops, JSON to a file, compaction ON (`summary-soak-012331.md`)
| | |
|---|---|
| events | 36.8M (10.2k/s), decode 2.09 us/event, CPU 3.1 % of one core |
| working-set slope, minutes 5-60 (least squares, 3,280 samples) | **0.00 MB/min** (minutes 30-60: -0.03) |
| private bytes slope, minutes 5-60 / 30-60 | -0.01 / -0.03 MB/min |
| process-heap allocated / committed slope, minutes 5-60 | +0.004 / +0.010 MB/min |
| working set at 1 s / 5 min / 15 min / 30 min / 46 min / end | 9.5 / 13.3 / 18.1 / 19.5 / 20.5 / 19.0 MB |
| ETW session buffers (`NumberOfBuffers` x 64 KB) | 48-54 (about 3.4 MB), never grew |

**Flat-soak gate: MET** over 60 minutes (|slope| <= 0.2 MB/min). The +0.25..+0.39 MB/min of the 10-minute soaks was **warm-up, not a leak**: the working set climbs from 9.5 to
about 19 MB during the first ~20 minutes (FileKey map 566 -> 3,300 entries, interner 850 -> 5,000-6,000 strings, heap committed 5 -> 9-10 MB) and then plateaus.
A 10-minute soak cannot see the plateau; the gate should be judged on a run of 30 minutes or more. So the "private bytes grow +0.16 MB/min from an unknown source" of section 10.4 is
the same warm-up: no slope source exists after the plateau. ETW buffers were the untested candidate and are excluded (constant, 3.4 MB, mapped memory).

### 11.2 The soak contained a real external burst (it reproduces the "soak 1" event of M5)
At minute 7.6 (23:33:09 by event time) one process, `BackgroundDownload.exe` (pid 37140), produced **648,775 file events in one second** (660k file + 22k registry in total; ETW counted
1.95M events in the busiest tick of the mem-log). The queue hit its 64 MB budget (**2.58M events dropped over the hour, all in this burst**, ETW lost 0) and:
- **peak working set 198.7 MB** (mem-log max 188.4, private max 184.5), back to 71 MB 4 s later and 19 MB at the end;
- at the peak the default process heap held only **1-59 MB allocated and 17-74 MB committed**, the queue 0-64 MB, the containers under 1 MB, the ETW buffer pool 53-54 buffers:
  **about 100-150 MB of private memory was NOT in our heap, queue, tables or ETW's buffer pool.** It appears and disappears within seconds and scales with the delivery rate
  (not with the queue). Its owner is not identified (the `VirtualQuery` instrument was added after this run); the candidates are the ETW consumer path inside ntdll (event reordering
  / buffer handling at about 2M events/s) or other heaps. It is not reproducible with burstgen (which reaches 23-97k events/s).
- Decode never got the chance to fall behind in a way our counters show: the callback counted every event, and the drops are the queue budget doing its job.
This is the 250 MB that M5 could not explain; it is now attributed to an external process (the burst) and located outside the process heap. **Open: what owns that memory.**

### 11.3 Burst that fills the 64 MB budget (`summary-fill*.md`; burstgen 8 threads 40 s with the decode thread held back for 30 s by `--debug-stall 30`)
| run | file events/s | drops | peak queue | peak working set (sampled) | overhead beyond fixed 10.1 MB + 64 MB |
|---|---|---|---|---|---|
| 012036 #1 | 43,102 | 46.4 % | 64 MB | 88.7 MB | 14.6 MB |
| 012036 #2 | 97,479 | 51.0 % | 64 MB | 96.3 MB | 22.2 MB |
| 022918 #1 | 33,877 | 46.2 % | 64 MB | 88.4 MB | 14.3 MB |
| 022918 #2 | 34,605 | 49.8 % | 64 MB | 88.8 MB | 14.7 MB |

The queue really fills (the first time this was tested) and its accounting holds: the heap's allocated bytes follow the queue within x0.98-1.03. The gate I wrote down in advance was
peak <= 10.1 (fixed) + 64 (budget) + 8.4 (overhead F measured at the 8 MB budget) = 82.5 MB: **NOT met in all four runs (88.4-96.3 MB)**. The overhead at 64 MB is **14.3-14.7 MB when the delivery rate
is about 35k events/s** and up to 22 MB at 97k events/s, not 8.4: the allocator's committed-but-free memory, 4.4 MB of mapped ETW buffers, about 5 MB of image pages and the tables all grow with the burst.
The gate was NOT changed to fit. In a real burst the overhead is larger still (11.2). Mitigation that exists today: `--channel-capacity <MB>` (a 32 MB budget peaks about 32 MB lower).
Not done: a smaller default budget (a decision for the owner: 64 MB means "up to about 90 MB RSS during a sustained burst", 200 MB if the 11.2 phenomenon repeats).

### 11.4 M5.1 gate status after the overnight run
- Flat working set after warm-up: **MET** (60 min, 0.00 MB/min). The earlier "not met" was a measurement window shorter than the warm-up.
- Burst within budget + overhead at 64 MB: **NOT MET** (88.4-96.3 MB against 82.5); at 8 MB it was met. Overhead measured: 14.3-22.2 MB.
- Unexplained: about 100-150 MB of private memory outside the heap during a 2M events/s external burst (11.2).
- Heap compaction stays "unproven, harmless": longest compaction not recorded again; the plateau is flat with it on.

## 12. M6 view layer (release, synthetic; `cargo test --release -p tracer-view throughput -- --ignored --nocapture`, 2026-12-14)
2,000,000 events pushed into `ViewState` with a live two-term filter: **4.0M events/s (0.25 us each)**; `snapshot(50)` **5.4 us**; changing the filter (rebuild of the index and the aggregates over 160,717 stored events) **6.5 ms**.
The TUI needs 10k events/s and 30 snapshots/s, so the view layer uses well under 1 % of a core at that rate. NOT measured: the terminal's own rendering cost on a real console, and RAM of `--tui` in a long run (the store is capped at 32 MB by default, so expect 32 MB + the usual 10-20 MB).

Known limits of the view layer (from the M6 code review, kept on purpose): events that the live filter hides still use the 32 MB store (so with successful `OpenKey` hidden, the visible history is shorter than
the budget suggests); a filter edit rebuilds the index while holding the view lock (about 6.5 ms per 160k stored events, during which the decode thread waits; the queue holds 64 MB, so this is far from a drop).

## 13. M7 Step 0: GUI framework spike (2026-12-14; `spikes/`, throwaway; NO framework chosen)

Two standalone prototypes (`spikes/egui-spike`: eframe 0.38 + egui_extras, glow backend; `spikes/slint-spike`: slint 1.19.1, default renderer) show the same virtualized table of **1,000,000 preloaded rows
plus a live 10,000 events/s feed** (rows are 12-byte records formatted on demand, identical in both). `spikes/measure.ps1`: 30 s per run, 2 interleaved reps, RAM/CPU sampled from second 10, frame times from second 8.
Machine: Ryzen 9 3900XT, Windows 11 build 26300. Numbers are the two reps (they agree within 1 %), the first pair of runs after a build was discarded for being cold (slint first frame 1,118 ms, egui WS 160 MB).

| | egui (eframe, glow) | slint |
|---|---|---|
| **live mode** (follow newest, 1.29M rows at the end): working set / private | **99.4 MB / 105 MB** | 119 MB / 132 MB |
| live mode CPU (% of one core) | **9.4-9.9 %** at 29 fps (repaint every 33 ms) | 21.8-22.0 % at 60 fps (it repainted at 60 fps although the timer ticks at 30 Hz: not investigated) |
| cold start to first frame (from `main`) | 245-256 ms | 295-301 ms |
| release binary | **5.6 MB** | 12.0 MB |
| scroll sweep at 25,000 rows/s: frame time p50 / p95 / max | 1.8 / 2.2 / 4.0 ms (uncapped: about 540 fps, so this is render headroom, not a vsync-paced figure) | 16.3 / 17.0 / 18.2 ms (vsync-paced 60 fps, no frame above 18.2 ms) |
| scroll mode CPU | 158-160 % (uncapped repaint, NOT comparable) | 31 % |
| both smooth? | yes (no frame over 4 ms) | yes (no frame over 18.2 ms) |
| license | MIT OR Apache-2.0 (same as this project) | `GPL-3.0-only OR Slint Royalty-free 2.0 OR Slint Software 3.0` |
| what the license would require of us | nothing | **Royalty-free 2.0**: allowed for desktop apps; we must EITHER show the `AboutSlint` widget in an About dialog reachable from the top-level menu (or in the splash screen) OR show the "Made with Slint" badge on a public page, preferably the download page; may not remove license notices; may not expose Slint's APIs through our application; no embedded use. GPLv3 instead would force the GUI binary to GPLv3 (our crates are MIT/Apache). |

What the table does NOT show: the comparison of memory is for the table alone (the real GUI also holds an event store; its RAM target must be set from the final baseline, not from these numbers); text rendering quality,
accessibility, text selection/copy, IME and high-DPI behaviour were not tested; egui's scroll mode and slint's live mode ran at different frame rates (so CPU is comparable only in live mode between 30 fps and 60 fps, which favours egui);
no screen recording was made. Development effort (immediate-mode Rust against a declarative `.slint` file plus a custom `Model`) is a judgment, not a measurement: both prototypes took about the same effort here, egui needed an API
adaptation to 0.38 (`App::ui`), slint needed none. **No pick is made here, as instructed: the choice is the owner's.**

## 14. Owner decisions of 2026-12-14: 32 MB queue default (stress gate re-run) and known limitation

- **Default queue budget lowered from 64 MB to 32 MB** (`--channel-capacity <MB>` still raises it, up to 4096). Only the registry stress gate was re-run, as instructed
  (`bench.ps1 -Sections stress`, release, commit `14afc3e` plus this change, summary `bench/results/2026-12-14/summary-stress.md`):
  all four runs **0 channel drops, 0 ETW lost**; peak queue 11 / 9 MB (`-o reg -p __none__`) and 21.3 / 21.0 MB (`-o reg`, prints everything), i.e. below 32 MB;
  peak RAM 31-42 MB at 65-70k events/s. Not re-run: the fill gate (its 82.5 MB gate was set for 64 MB and is retired with it; a 32 MB fill would peak about 32 MB lower,
  which is an expectation, NOT a measurement) and the soak.
- **Known limitation (no longer investigated):** during an external burst of about 2M events/s (soak of 2026-12-14, BackgroundDownload.exe) the working set peaked at 198.7 MB;
  about 100-150 MB of private memory was outside the process heap, the queue and the ETW buffers, and it was gone within about 5 s. Its owner was never identified.
  The `--mem-log` memory breakdown (`etw_buffers`, `vm`) stays so a future occurrence can be attributed. Treat bursts of that size as able to use roughly 100-200 MB.
- **Local time:** pretty mode and the TUI show local time of day (Windows time-zone API, daylight saving included); JSON `ts` and everything else stay UTC.
- **GUI framework:** egui (eframe, glow backend). The slint spike was deleted; `spikes/egui-spike` is kept as a reference only.

## 15. M7 S1: compact store and off-lock filter rebuild (2026-12-14; release, `crates/tracer-view/examples/store_bench.rs`)

Machine: Ryzen 9 3900XT, Windows 11 build 26300. Input: a **real** 45 s trace captured with `spyglass -d 45` on this machine at ambient load (156,097 events, 3.5k events/s, 6,540 distinct paths; the trace itself is NOT committed: it holds this machine's paths).
The bench replays it until 1,000,000 events are stored. Bytes per event come from a counting global allocator (live heap of the store only; RSS, fragmentation and the filter index are separate). Command:
`cargo run --release -q -p tracer-view --example store_bench -- <trace.jsonl> 1000000 [unique]`, `BENCH_THREADS=1` for one thread. Medians of 4 timed rounds per query.

Two modes, because path reuse decides the memory: **replay** (the captured trace, repeated: heavy path reuse, 6.5k distinct paths in 1M events: an optimistic mix) and **unique** (every event gets its own path: the worst case, 1M distinct paths; real captures sit in between).

| 1,000,000 stored events | before (`Event` in a `VecDeque`) | after (packed 64-byte record, interned strings, byte-coded detail, 2048-event chunks) |
|---|---|---|
| bytes per event, replay | **908** (908 MB) | **106** (106 MB) |
| bytes per event, unique paths | **1,001** (1,001 MB) | **260** (260 MB) |
| push, replay / unique | 0.16 / 0.24 us per event | 0.43 / 1.03 us per event (2.3M / 1.0M events/s; the cost of interning) |

Filter change on 1,000,000 stored events: time until the new index is visible (begin + lock-free rebuild + catch-up swap). The side-panel counts (top processes/paths) are a second background step that lands afterwards.

| query | before (all under the lock, incl. side panel), replay / unique | after, 1 thread, replay / unique | after, 8 threads, replay / unique | of which under the lock (8 thr.) | side-panel counts land +(replay / unique) |
|---|---|---|---|---|---|
| `k:reg` | 109 / 140 ms | 7.0 / 7.1 ms | **2.5 / 2.9 ms** | 0.25 ms | 5.3 / 15.8 ms |
| `chrome` (path substring) | 155 / 167 ms | 8.0 / **87.6 ms** | **3.0 / 12.8 ms** | 0.24 ms | 0.0 / 0.0 ms |
| `p:svchost` | 97 / 114 ms | 7.6 / 7.9 ms | **2.5 / 2.7 ms** | 0.27 ms | 1.5 / 6.0 ms |
| `!fail` | 152 / 206 ms | 6.6 / 7.0 ms | **2.4 / 2.9 ms** | 0.24 ms | 6.1 / 18.1 ms |
| `windows path:system32` | 165 / 195 ms | 9.5 / **87.9 ms** | **3.1 / 12.7 ms** | 0.23 ms | 2.1 / 6.9 ms |
| `zzzz-no-match` | 153 / 160 ms | 8.1 / **79.8 ms** | **3.1 / 11.8 ms** | 0.25 ms | 0.0 / 0.0 ms |

- Single-thread first, as decided: it meets 50 ms everywhere except the unique-path worst case with a substring term (80-88 ms: each of the 1M distinct paths must be scanned; with reuse a substring test runs once per distinct string and is memoized by the string's address).
  Only for that reason the rebuild now spreads the chunks over up to 8 threads (workers claim chunks; each has its own memo): 12-13 ms worst case. Decode/capture is never blocked: the lock is held 0.2-0.4 ms (begin + catch-up), not for the rebuild.
- `fill_rows(50)` (the table's row accessor) at a random position: 3.8 us, **0 allocator calls** (strings are shared `Arc<str>`, the result label is inline). The terminal's `snapshot(50)` still allocates (150 calls, 14.8 us: it builds `String`s for ratatui).
- Not measured here: RSS of a process holding 1M events (heap, allocator slack, the 4-byte-per-matching-event index are extra), anything about a window. Correctness is covered by tests that compare the index with a one-by-one run of the filter after pushes, evictions and cancellations during a rebuild.

**Proposed GUI store budget (to be confirmed by the owner):** **150 MB**. At 106 bytes per event that keeps about 1.4M events; in the all-unique worst case (260 bytes) about 575k. Past the budget the oldest chunk (2048 events) is evicted and the status bar must show it (`evicted`). The 1M-events-in-150 MB goal holds for the replay mix, not for the unique worst case. The CLI/TUI default stays 32 MB.

## 16. M7: registry stress gate through the view push (2026-12-14, release, commit `1fc141a` + the hidden `--debug-view-sink` flag)

`bench.ps1 -Sections stressview` (summary: `bench/results/2026-12-14/summary-stressview.md`). `--debug-view-sink` runs the same `ViewSink` as `--tui` (every event is packed into the chunked store, 32 MB budget) and reads the view state the way a renderer does (a `snapshot(50)` every 33 ms, a `tick()` per second), without a terminal (the agent has no TTY; the terminal's own drawing cost is not part of this). Registry loop, everything pushed, 2 runs:

| | events/s | decode + push us/event | peak RAM | peak queue | channel drops | ETW lost |
|---|---|---|---|---|---|---|
| view push #1 / #2 | 47.8k / 52.7k | **2.29 / 2.19** | 49.9 / 51.5 MB | 18.2 / 17.5 MB | **0 / 0** | **0 / 0** |
| JSON to a file, same loop (section 14) | 67.6k / 65.2k | 2.17 / 2.23 | 40.9 / 42.1 MB | 21.3 / 21.0 MB | 0 / 0 | 0 / 0 |

`decode us/event` is the worker's busy time per event and includes the sink call, so it already contains the push into the store. The event rate was lower in the view runs because the load generator (a PowerShell registry loop) ran slower, not because spyglass fell behind (0 drops, queue peak lower); the per-event cost is the same within noise. Peak RAM is higher by about 9 MB (the 32 MB store filling with packed events plus its strings).

## 17. M7 S3: GUI skeleton (release; `bench\gui-bench.ps1`, summary `bench/results/2026-12-14/summary-gui.md`, commit of S3)

`spyglass-gui` (egui 0.38, glow, `asInvoker` manifest, 6.8 MB). The window opens without admin rights; capture or the synthetic feed start on background threads. Machine: Ryzen 9 3900XT, Windows 11 build 26300, an NVIDIA GPU with the default driver, Defender running as usual. All numbers are from `--bench-log` lines (the log's own writer thread is negligible: one line per second).
The list in the window is a PLACEHOLDER (one `ui.horizontal` of labels per visible row, strings built every frame): S4 replaces it with the cached, allocation-free table, so the frame times below are an upper bound for the final table, not a claim about it.

**Start-up** (10 runs each, `--quit-after 3`; "since process" counts from the OS process creation time, so loader and runtime start-up are included; "first frame" = the end of the first `App::ui` call, i.e. the first frame handed to the renderer; the second frame begins about 60-70 ms later):

| | first frame since process creation (median / max of 10) | since `main` (median) | first event since `main` (median) |
|---|---|---|---|
| window only | 273 ms / 289 ms (an earlier identical run: 252 / 284 ms) | 217 ms | n/a |
| `--synthetic 10000` | 251 ms / 266 ms (earlier: 254 / 277 ms) | 204 ms | 11 ms |
| real capture, `--autostart`, elevated (1 run) | 254 ms | - | **1,004 ms** (session ready 0.8 ms after the call, process snapshot done at 41.5 ms, then ETW's 1 s flush timer) |

The first frame never waits for the session or the snapshot (the real-capture run shows the window at 254 ms and the capture ready at 43 ms after `main`, in parallel). Most of the 250 ms is window and GL context creation in eframe (the spike measured 245-256 ms from `main`); not tuned yet. The time to the first real event is ETW's, not ours (as in the CLI: BENCHMARKS section 1).

**CPU, seconds 6-25 of a 25 s run, medians** (process CPU from `GetProcessTimes`, all threads; **its resolution is one 15.6 ms scheduler tick, so a one-second value moves in steps of 1.56 %**; frame CPU is eframe's own per-frame figure: `App::ui` plus rendering, excluding the vsync wait, first pass of each frame):

| scenario | process CPU | frames/s | frame CPU p50 / worst-second p99 | working set |
|---|---|---|---|---|
| idle, window visible, nothing arriving | **0.00 %** | 0 | - | 66 MB |
| idle, minimized | **0.00 %** | 0 | - | 65 MB |
| view paused, 10k events/s still arriving (synthetic) | 3.12 % (4.68 % in an earlier run) | 1 | 0.31 / 0.52 ms | 92 MB |
| 10k events/s, window visible | 14.06 % | 61 | 1.00 / 3.52 ms | 103 MB |
| 10k events/s, minimized (feed + store, no frames) | 1.56 % | 0 | - | 88 MB |
| 50k events/s, window visible | 21.87 % | 61 | 1.11 / 3.77 ms | 172 MB |
| 50k events/s, minimized (feed + store, no frames) | 10.93 % | 0 | - | 150 MB |
| real capture, ambient load of this machine | 4.68 % | 5 | 0.99 / 3.15 ms | 95 MB |

- **Idle is 0.00 %**: with nothing arriving there are no frames at all (0 frames/s, 0 UI calls/s); the one-second ticker thread does not ask for a repaint when nothing visible changed.
- **Frame cap**: 61 frames/s while streaming (data-driven frames are spaced 16.67 ms from the start of the previous frame); paused: 1 frame/s (the status bar counters).
- **Frame time**: worst per-second p99 was **3.5 ms at 10k/s and 3.8 ms at 50k/s** (target: p99 under 8 ms at 10k/s), with the placeholder list. The per-frame figure does not include GPU time or the vsync wait.
- The minimized rows isolate the synthetic generator plus the push into the store, which is most of the CPU at 50k/s (the generator builds `String`s per event; the real capture's decode cost is in BENCHMARKS sections 14 and 16). So the window's own cost at 50k/s is roughly 11 % of a core.
- **Working set** here includes the GL driver and egui (about 65 MB with an empty store) plus the store (at 50k events/s for 25 s: about 1.25M events in 172 MB with this generator). Idle and 1M-event RAM targets are set in S6, not here.
- NOT measured yet: p99 of the wall-clock frame interval (only the CPU part of a frame), filtering and scrolling at 1M events in the window, the elevated relaunch (it needs an interactive UAC answer), RAM with 1M events (S6).

## 18. M7 S4: the cached, allocation-free table (release; `bench\gui-bench.ps1`, `bench/results/2026-12-14/summary-gui.md`)

**What changed:** the placeholder list of section 17 is replaced by a custom-painted virtualized table (`crates/tracer-gui/src/table.rs`): per frame only the visible rows are read (`ViewState::fill_rows`) and looked up in a direct-mapped cache of formatted cells; a row is formatted once, when it first becomes visible, into per-cell `String` buffers reserved at layout time; the text layout of each cell is created at that moment and reused by later frames.

**Allocation gate (a test, `cargo test -p tracer-gui`, counting global allocator, current thread only):** after warm-up, in OUR path
- row access (`fill_rows` at five different positions): **0 allocations**;
- cache hits (the same 64 rows again): **0 allocations**;
- formatting 64 never-seen rows (time, `name (pid)` with the name ellipsized, kind, op, a 90-character path ellipsized to the column, the failure label): **0 allocations**;
- a layout change (window resized) reserves the new buffers once, after which formatting is again 0.

**egui's own allocations (information, not a gate; same test with `-- --nocapture`, headless 1280x720 frame):** **37 allocations per frame** with every visible row cached; a frame in which one new row had to be laid out cost **154**, i.e. about **117 per new row** (egui lays out six cells and takes the text by value). When events arrive faster than the screen scrolls, every frame shows new rows, so that cost is paid for each visible new row.

**Frame CPU, whole run after a 5 s warm-up** (eframe's per-frame figure: `App::ui` + rendering, not the vsync wait; synthetic feed, 40 s runs, **a TeamViewer session was active during all of these runs: `TeamViewer_Desktop.exe` present**, so they are provisional; the final numbers must be taken with no remote session, see the S6 plan):

| | process CPU | frames/s | frame CPU p50 | p99 | p99.9 | max |
|---|---|---|---|---|---|---|
| 10k events/s | 14.1 % | 60 | 0.97 ms | **2.13 ms** | 2.80 ms | 3.17 ms |
| 50k events/s | 21.9 % | 61 | 1.05 ms | **2.51 ms** | 4.37 ms | 19.68 ms (one frame in 40 s) |

Target: p99 under 8 ms at 10k events/s: **met (2.13 ms)**; "smooth at 50k": p99 2.5 ms, one outlier frame of 19.7 ms in the 40 s run (not investigated). Idle and paused CPU are unchanged from section 17 (0.00 % idle, 3.12 % paused with a 10k/s feed arriving, which is the generator). Honest comparison with the placeholder: the median frame cost is the same (about 1 ms) because egui already caches its own text layouts, so the table's gain here is the allocation discipline and a bounded per-frame cost, not a lower median; it should matter more on a larger window. The statistic changed too (section 17 reported the worst single second's p99, this section the whole run), so the two p99 figures are not comparable.

**Caveat for section 17:** a TeamViewer session was also active during the S3 runs (found when checking: `TeamViewer_Desktop.exe` has been running since 08:16 on 2026-12-14), so those figures are provisional too. `gui-bench.ps1` now records, for every scenario, whether a remote-desktop session (TeamViewer_Desktop, AnyDesk, RDP) was active before and after the run.

## 19. M7 S5: the thermal-camera design pass (release; `bench\gui-bench.ps1`, `bench/results/2026-12-14/summary-gui.md`)

**What was built:** the window of the design brief (target bar, thermal strip, filter row, table + details drawer, status bar), the theme as data (`theme.rs`), embedded fonts, targets that restart the capture, export, process picker, store-size presets, and the `--demo` scenario. The look was checked against real screenshots of the running window (not only by tests).

**Fonts: licenses and cost.** Atkinson Hyperlegible Next (Regular, Bold) and Iosevka v34.9.2 (Regular) are both under the SIL Open Font License 1.1 (Iosevka's `LICENSE.md` and Atkinson's `OFL.txt`; the font files' own license metadata say the same). Neither declares a Reserved Font Name, so the subset keeps its name; texts and the exact modification are in `crates/tracer-gui/assets/fonts/`. Only the three weights in use are embedded. Iosevka Regular was 11.7 MB, so it was subset (Latin, Greek, Cyrillic, punctuation, shapes, a few symbols; hinting and layout tables dropped) to **101 KB**; Atkinson (65 KB + 67 KB) was left whole.

| | S4 (`4c408af`) | S5 | change |
|---|---|---|---|
| `spyglass-gui.exe` | 6,870,528 bytes | 7,766,528 bytes | **+896,000 bytes** (the three embedded fonts are 233 KB of it; the rest is new window code, menus, text edit, the save dialog) |
| idle working set (3 alternating runs each, seconds 8-14) | 71.8 / 66.3 / 71.5 MB | 67.5 / 67.3 / 67.4 MB | no measurable change (run-to-run noise is larger than the difference) |
| working set with 300k preloaded events | 123.3 MB | 117.5 MB | none |
| first frame since process creation (same runs) | 260 / 241 / 240 ms | 251 / 247 / 267 ms | none |

So the fonts cost 233 KB of binary and nothing measurable in RAM or start-up; subsetting Iosevka was worth it (11.7 MB of binary otherwise), subsetting Atkinson would save under 100 KB and was not done.

**A defect found and fixed: frames drawn twice.** The demo scenario first ran at **89 frames/s against the 60 fps cap**. Frame gaps showed pairs (about 19.8 ms, then 0.7 ms later another frame). Cause: calling `request_repaint_after` from inside `ui()` (for the strip step and the recording timer) and, separately, eframe honouring an immediate cross-thread `request_repaint()` once for the request and once more for the frame it caused. Fix: the window never asks for frames from `ui()`; a strip-clock thread steps the strip on its 250 ms boundaries (only while it has heat in view), the 1 Hz ticker drives the recording timer, and one pacer thread (condition variable, 0 CPU when idle) turns every "new data" notification into one `request_repaint_after(1 ms)` per 16.7 ms. Result: **demo 51 frames/s, 10k events/s 54 frames/s** (the cap is 60; Windows' 15.6 ms timer granularity makes the pacer's sleeps slightly longer), and the frame gaps are clean 18-20 ms.

**Frame and CPU numbers, final code (the run with a remote-desktop session active, so provisional):** seconds 6-30 of 30 s runs, whole-run frame CPU after a 5 s warm-up (eframe's per-frame figure, excluding the vsync wait):

| scenario | process CPU | frames/s | frame CPU p50 | p99 | p99.9 | max | working set |
|---|---|---|---|---|---|---|---|
| idle, nothing arriving | **0.00 %** | 0 | - | - | - | - | 68 MB |
| idle, minimized | **0.00 %** | 0 | - | - | - | - | 67 MB |
| paused, 10k/s still arriving | 3.12 % | 1 | 0.39 ms | 0.75 ms | 0.75 ms | 0.75 ms | 97 MB |
| 10k events/s | 14.05 % | 54 | 0.80 ms | **1.65 ms** | 3.18 ms | 4.64 ms | 103 MB |
| 10k events/s, minimized (feed + store only) | 3.12 % | 0 | - | - | - | - | 91 MB |
| 50k events/s | 18.74 % | 54 | 0.87 ms | **1.76 ms** | 4.11 ms | 4.84 ms | 185 MB |
| 50k events/s, minimized (feed + store only) | 9.37 % | 0 | - | - | - | - | 161 MB |
| demo (two lanes, bursts, strip stepping) | 9.37 % | 52 | 0.74 ms | 1.64 ms | 2.32 ms | 2.96 ms | 106 MB |
| real capture, ambient load of this machine | 7.81 % | 7 | 0.57 ms | 1.75 ms | 1.86 ms | 1.86 ms | 98 MB |

Start-up (10 runs): first frame **263 ms** median (max 296) since process creation, 209 ms since `main`; first synthetic event 12 ms; real capture: first frame 220 ms, capture ready 48 ms after `main` (session 1.5 ms, process snapshot 47 ms), first event 1,006 ms (ETW's flush timer).

**An earlier batch of the same scenarios with NO remote-desktop session** (before the frame-pacing fix, so its frames/s is the doubled one for the demo, 89): idle 0.00 %; 10k events/s 9.37 % CPU, frame p99 1.08 ms, 61 frames/s; 50k events/s 14.06 % CPU, p99 1.21 ms, p99.9 3.89 ms, max 11.0 ms; demo 10.93 % CPU at 89 frames/s; first frame 240 ms median since process creation; real capture 1.56 % CPU. The no-remote numbers are lower than the provisional ones above, but the two batches also differ in the frame-pacing code (61 against 54 frames/s at 10k events/s), so the difference cannot be attributed to the remote session alone; that is exactly why the final run must have none connected. **The final numbers must be re-run with no remote session connected** (`powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1 -Sections startup,idle,feed,real -Secs 30`); the script prints the remote-session state for every row.

**egui's own allocations (information, `cargo test -p tracer-gui egui_per_frame -- --nocapture`):** 37 per frame with every visible row cached; about 195 more for each newly laid-out row (eight cells). Our table path (row access, cache hits, formatting new rows) stays at 0 allocations (test), unchanged by the new columns.

**Not measured:** the effect of a larger window or a 4K display on frame time; the thermal strip's own cost separate from the rest (it redraws 4 times a second while it has heat); the elevated relaunch and the Save dialog (they need an interactive answer).

## 20. M7 S5: event icons (Phosphor, subset)

The abstract kind glyphs were replaced by one icon per event chosen by (kind, op), from Phosphor Icons (MIT; the `egui-phosphor` 0.15 crate also supports egui 0.38 and is MIT OR Apache-2.0, but it embeds whole fonts with no subsetting, so the official `Phosphor.ttf` (Regular, 488,636 bytes) was subset directly with fontTools to the 16 glyphs the window uses: **4,784 bytes**).

| | before icons (navy palette build) | with icons | change |
|---|---|---|---|
| `spyglass-gui.exe` | 7,803,904 bytes | 7,831,040 bytes | **+27,136 bytes** (the font subset is 4,784 of it; the rest is the legend window and the icon table) |

Colour contrast: a test checks every event icon colour (the kind hue, and the muted twin used for Unload, which is the hue mixed 55 % toward the secondary text colour) against base, raised and selected: all at least 4.5:1. The mapping is data in `theme.rs` (`EVENTS`), with tests that every event the normalizers emit has its own, non-dot icon, that icons within a kind differ, that every other (kind, op) pair gets the neutral dot, and that the embedded font really contains each icon (glyph lookup in a headless egui context).

## 21. M7 S5: the thermal strip shows true rates; paging I/O (2026-12-14)

**Why real captures looked striped.** A 25 s real capture of all processes (91,245 events, JSONL from the CLI) binned by each event's own ETW timestamp in 250 ms cells showed the cause is the activity, not delivery: `svchost.exe` emits about 1,367 events inside ONE 250 ms cell exactly once per second and almost nothing in the other three (per-cell rate 5,468/s then about 0), while the all-process total is never empty (0 of 100 cells empty; svchost alone: 49 of 100 empty). The window already binned by event time, so ETW's one-second delivery batches were not the cause; the per-cell rate of a once-a-second burst is. What changed in the strip:

- Colour is the true event rate over the **second ending at each cell** (4 cells), sampled every cell; for that svchost pattern every cell reads 1,367/s (test: `a_rate_is_the_true_average_over_the_last_second`). This hides the fact that the events come in one burst per second; hovering a cell shows both the 1 s rate and what that single cell holds.
- Cells are drawn on whole-pixel edges shared by neighbours (test), so there are no seams.
- The newest 1.5 s of a real capture (ETW delivers in batches about a second apart) is "pending": faded and hatched, not cold. Synthetic feeds stamp events when they are made, so only the current, always-incomplete cell is pending there.
- Time before a capture started, or while it is stopped (including the gap when targets change and the capture restarts), has no track at all: "not recording", never a zero. Recording spans are tracked per capture/feed; only recorded cells count in a rate, so a recording's start is not diluted.
- The lane readout is the last COMPLETE second (it showed 0/s while it averaged the pending cells; fixed).

Verified with screenshots of the real window: all processes (about 6.6k events/s: a continuous hot band from the capture start at 28 s, blank before it, hatched pending edge), one target (`svchost.exe`: a continuous band at about 1.4k events/s), `System` (sparse, true low rates), and `--demo` for comparison. The demo's gradient is smoother because its synthetic rates vary smoothly; real activity is as smooth as the machine's is.

**Paging I/O.** `detail.paging = true` rows are hidden in the window by default (the terminal view is unchanged) and the filter row has a "Show paging I/O" toggle. In the 25 s capture 374 of 20,971 file events were paging; for `System`, 295 of its 343 file writes. The 48 `System` writes that remain are not paging by ETW's flag (`no_cache: true`, uncached writes by the file system / lazy writer, flags 0x60a01) and are unresolved because their file was opened before the trace: they are kept.

**Follow-ups (same day).** *Targets change without a restart:* the decode worker accepts a new process selection between two events (`ScopeUpdates`, rebuilt from its own process table), so the ETW session is never stopped and nothing is lost in a gap. Proven against real ETW (`cargo test -p tracer-capture -- --ignored the_selection`): two copies of `cmd.exe` read a file in a loop; with `A` selected 29,723 events of A were captured, after switching to `B` 27,246 events of B, in ONE session that kept running, and A's events stopped. Engine tests also check that a switched-to process is selected at once and that files it opened before the switch are unresolved, not guessed. *Smooth / Detail:* in Detail mode the strip shows each 250 ms cell's own rate; for `svchost.exe`'s once-a-second burst it shows pulses (5,468/s, 0, 0, 0) where Smooth shows a steady 1,367/s (test + screenshot of a real capture). *A bug found by looking at a screenshot:* after "hide paging" was applied right after the targets filter, rows of other processes appeared in the demo; two quick filter edits made the later one start from the last APPLIED filter and drop the pending one. Edits now build on the latest requested filter (tests: `edits_made_while_a_rebuild_is_pending_build_on_each_other`, `editing_back_to_the_applied_filter_still_cancels_after_chained_edits`).

## 22. M7: state learning for unselected processes (2026-12-14, release CLI, hidden `--learn-all`)

What: with the selection on a target that does not exist (`-p __none__`, so everything is "unselected"), `-o file,reg --json --output <file> -d 12 --stats`, learning off vs on (`--learn-all`: file Create/NameCreate and registry CreateKey/OpenKey of unselected processes are decoded only to feed the path tables and never shown; every other event stays pre-skipped). 3 repetitions per load, alternating off/on, on a machine with ambient load that varies a lot (86k-1.26M events received in the same 12 s window), so compare the decode thread's busy time, not the per-event averages. Loads: "desktop" = ambient only; "stress" = a hidden PowerShell loop reading the registry and listing `C:\Windows\System32`. **A TeamViewer process was present (`TeamViewer.exe`, `TeamViewer_Service.exe`); whether a session was connected was not checked: PROVISIONAL.** Script (scratch, not committed): launches spyglass, parses `--stats`.

| load | learning | decode busy / 12 s (3 runs) | busy % of one core | events learned (3 runs) |
|---|---|---|---|---|
| desktop | off | 0.02, 0.27, 0.05 s | 0.2-2.3 % | 0 |
| desktop | on | 0.80, 0.15, 0.14 s | 1.2-6.7 % | 205,550 / 34,784 / 40,184 |
| stress | off | 0.06, 0.08, 0.07 s | 0.5-0.7 % | 0 |
| stress | on | 0.37, 0.26, 0.23 s | 1.9-3.1 % | 86,671 / 59,652 / 55,535 |

- Cost per learned event, from the largest run (0.80 s - 0.02 s over 205,550 events): about 3.8 us; the other runs give 1-4 us. Decode us/event rises from ~0.2 to 0.65-1.3 because the denominator includes the pre-skipped events.
- Tables after the run: file objects 579-1,375 (peak), file keys 119-1,518, registry keys 134-541; containers about 0.4-0.7 MB in total (against 0.1 MB off). 0 evictions, nowhere near the 16,384-entry caps. Process working-set peaks (14-34 MB) follow the ambient burst, not the learning (the off runs span 14-17 MB, one on run 34 MB during a burst); not separated further.
- Channel drops: not extracted from these runs (the run script only parsed the decode line); the stress gate (section 16) is the drop reference and was not re-run with learning on.
- Verdict: the cost is small (decode thread at most 7 % of one core, tables under 1 MB), so the GUI enables it (`learn_all: true`); the CLI keeps it off (hidden flag). Benefit: a process added to the selection later has the files and keys it opened since the capture started resolved (test `state_learning_resolves_the_files_a_process_opened_before_it_was_selected`); what it opened before the capture started stays unresolved.

## 23. M7 S6: GUI memory breakdown, baseline experiments, periodic FLUSH (2026-12-14, release)

**Remote-desktop state: none for these runs (no `TeamViewer_Desktop.exe`/AnyDesk process; `TeamViewer.exe` and its service were running, idle). Machine ambient load as usual.** Single runs, not medians: treat differences under ~3 MB as noise.

### GUI memory breakdown (`--bench-log`, last second of a 16 s run; new fields `store_mb`, `private_mb`, `heaps_*_mb`, `mapped_mb`, `image_mb`)

| scenario | working set | private (committed) | store (accounted) | heaps allocated / committed | mapped | image (DLLs, not private) |
|---|---|---|---|---|---|---|
| idle window | 72.7 MB | 70.5 | 0.2 | 11.4 / 12.4 | 10.1 | 230.8 |
| `--preload 1000000` | 201.3 | 197.7 | 95.5 | 110.7 / 137.2 | 10.1 | 230.8 |
| `--synthetic 10000` | 102.8 | 98.4 | 17.9 | 32.4 / 39.4 | 10.1 | 230.8 |

- Idle: only ~11 MB of the 70 MB private bytes are Rust heap; **~58 MB is private memory outside the heaps** (the OpenGL driver, swap chain and GPU-side allocations in this process; not attributable further without a GPU-side tool).
- 1M events: the store accounts 95.5 MB (96 B/event, the budget is 150 MB); heaps hold 15 MB more than the store (filter indexes, row cache, strings), the working set is baseline + ~130 MB.
- **Experiments on the ~70 MB baseline.** eframe's defaults already have MSAA 0, depth 0 and stencil 0 (verified in the eframe 0.38 source), so there was nothing to turn off. Dropping egui's bundled default fonts behind ours (Ubuntu-Light, Hack, emoji): idle 72.7 -> 69.8 MB (-2.9 MB, within noise), 1M 201.3 -> 200.1, 10k 102.8 -> 103.6. **Not kept** (no measurable gain, and it risks missing glyph fallbacks). The baseline is not reducible from our side with the knobs tried; a GUI RAM target is therefore ~70 MB baseline + ~130 MB per 1M stored events (set from these measurements, not tuned).

### Periodic ETW FLUSH (`ControlTraceW(EVENT_TRACE_CONTROL_FLUSH)` from a thread, hidden `--flush-ms`, `--lag`)

Arrival lag = decode-thread clock minus the event's own timestamp (all events received, `-p __none__ -o file,reg`, 12 s, 3 runs per setting, ambient desktop load, 0 channel drops in every run):

| flush | mean lag | max lag | process CPU over 12 s (3 runs) |
|---|---|---|---|
| none (ETW 1 s flush timer) | 1,335 ms (single run: p99 <= 2,000, max 2,242) | 2,242 | 0.09, 0.12, 0.12 s |
| every 250 ms | 410-412 ms | 715-736 | 0.22, 0.16, 0.11 s |
| every 100 ms | 163-181 ms | 279-297 | 0.19, 0.22, 0.19 s |

(The baseline lag row is from one extra run, because the script's regex missed the baseline line; its CPU numbers are from the three script runs.) Verdict: 250 ms cuts the mean lag about 3x for roughly +0.05-0.1 s of CPU per 12 s (+0.4-0.8 % of one core), no drops: **kept in the GUI and in `--tui` (250 ms); off in the plain CLI.** The strip's "pending" edge stays at 1.5 s (not shortened without a separate check).

## 24. M7 S6: speed targets, final run with NO remote-desktop session (2026-12-14, release, commit of S6)

Command: `powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1 -Sections startup,idle,feed,real -Secs 30` (here with `-Exe` pointing at the S6 build). Remote-desktop session during every scenario: **none** (the script checks `TeamViewer_Desktop.exe`, AnyDesk, RDP; recorded per row in `bench/results/2026-12-14/summary-gui.md`). These supersede the provisional S3-S5 numbers.

| target | measured | verdict |
|---|---|---|
| idle ~0 % CPU | 0.00 % (window visible, 0 frames/s), 0.00 % minimized, paused with 10k/s arriving 1.56 % (feed thread) | met |
| repaint only on new data, <= 60 fps | 54-55 frames/s at 10k-50k events/s | met |
| first frame does not wait for ETW | first frame 245-262 ms from process creation (209/195 ms from main); capture ready 40 ms after main, in the background | met |
| time to first event (real capture) | 564 ms after main (was ~1,005 ms before the 250 ms FLUSH) | measured |
| frame time p99 < 8 ms at 10k/s | p99 1.11 ms, p99.9 2.01, max 2.14 | met |
| smooth at 50k/s | p99 1.41 ms, p99.9 4.40, max 4.79; 55 frames/s | met |
| filter change on 1M events < 50 ms off the UI thread | 2.4-3.1 ms (worst 12.8 ms), section 15 | met |
| no per-frame allocations in the table hot path | 0 in our table code (counting-allocator test), section 18 | met |
| RAM | idle 66-68 MB; 10k/s 106 MB; 50k/s 187 MB; 1M stored events 201 MB (section 23) | measured; target set as ~70 MB + ~130 MB per 1M events |

CPU: 10k/s 10.89 % (feed thread alone 3.11 %), 50k/s 17.05 % (feed alone 9.30 %), demo 7.78 %, real capture at ambient load 6.22 % (13 frames/s).

## 25. M7 S7: acceptance run (2026-12-14, release build of the S7 commit, no remote-desktop session at the start or the end of the soak)

- **10-minute real capture in the GUI** (`--autostart`, all processes, 150 MB store, ambient desktop load, `--bench-log`; 595 one-second samples; remote session none -> none). Last sample of each minute:

| min | working set | store | heaps allocated | drops | ETW lost |
|---|---|---|---|---|---|
| 1 | 166.7 MB | 62.0 | 78.7 | 0 | 0 |
| 2 | 192.9 | 80.8 | 97.8 | 0 | 0 |
| 3 | 213.1 | 98.4 | 115.6 | 0 | 0 |
| 4 | 235.6 | 116.4 | 134.0 | 0 | 0 |
| 5 | 256.8 | 134.2 | 152.0 | 0 | 0 |
| 6 | 277.8 | 150.0 (budget full) | 168.4 | 0 | 0 |
| 7 | 280.7 | 149.9 | 168.3 | 0 | 0 |
| 8 | 283.0 | 149.9 | 168.2 | 0 | 0 |
| 9 | 283.7 | 149.8 | 168.1 | 0 | 0 |
| 10 | 285.0 | 149.8 | 168.4 | 0 | 0 |

  Memory grows while the store fills (the store reached its 150 MB budget after 6 minutes) and then the **store and the heap are flat** (149.8-150.0 / 168.1-168.4 MB, evictions keep the store at its budget). The working set kept creeping by +7.2 MB over minutes 6-10 (277.8 -> 285.0, decelerating 2.9, 2.3, 0.7, 1.3 per minute) and is NOT proven flat: the creep is outside the Rust heap (private memory outside the heaps: GL driver and allocator fragmentation are the candidates, not separated). A longer run would tell; verdict **mostly flat / PARTIAL**. Process CPU median per minute 7.7-10.8 %. No session left running after the window closed (`logman query -ets` shows no Spyglass-Trace).
- **Live GUI capture of a harmless target** (a renamed copy of `cmd.exe` started 4 s after `--autostart -p <name>`, writing/reading/deleting a temp file): the table shows its opens with correct drive-letter paths, the temp file `Open` and `Delete`, image `Load`/`Unload` and `Stop`, with the right icons; the thermal lane lights at those moments; 0 dropped, 0 ETW lost. (`notepad.exe` itself was not used: this Windows build's Notepad is a single-instance packaged app that hands a new file to the already-running window, so a launch does not start a traced process, and the owner's own Notepad was open.)
- **Registry stress gate (M4, CLI, S7 build, 2 runs each):** `-o reg -p __none__` 56.6k / 68.8k events/s, 0.18 us/event, 0 drops, 0 ETW lost; `-o reg` printing everything 65.5k / 61.8k events/s, 2.1 us/event, 0 drops, 0 ETW lost (`bench/results/2026-12-14/summary-stress-190356.md`).
- **Regression M0-M6:** `cargo test --workspace` 374 passed (3 runs of the suite over the S6/S7 steps, 0 failed); ignored admin tests passed: `live_admin` 4, `live_files` 3, `live_registry` 3, `tracer-capture` 2 (stale cleanup, live selection change); `spyglass --debug-panic` exits 101 and leaves no session.
- **Export:** the GUI export writes the same serde `Event` as the CLI (`serde_json::to_writer` of `to_event()`, the packed form is lossless, tested) after a header line `{"schema_version":1,...}`; unit test `export_writes_the_header_and_the_view_or_everything`. The Save dialog itself needs a person (not clicked by the agent).
- Not verified by the agent (needs a person): UAC relaunch click-through, Save dialog, hover tooltips, the narrow "More filters" layout, 50k events/s scrolling feel on a real real-time capture (the synthetic 50k feed measured p99 1.41 ms).

## 26. M7.1 usability (2026-12-16, release build of the M7.1 commit, NO remote-desktop session during the runs: `Remote-Session` in `bench\gui-bench.ps1` said "none"; TeamViewer.exe/TeamViewer_Service.exe were running idle in the tray, no session open)

What changed on the hot paths: the toolbars measure their items every frame (an invisible sizing pass, `responsive.rs`), the table formats plain words and has a context menu, highlight and bookmark painting, a filter-rule check per stored event. Method: `bench\gui-bench.ps1 -Sections idle` for idle; the streaming rows were run by hand (`spyglass-gui.exe --synthetic <rate> --bench-log F --quit-after 20`, frames summary and `sec` lines of the log) because the script's feed rows reported 0 frames in this session (a script/window artefact, not investigated).

| scenario | result |
|---|---|
| idle, window visible, no feed | 0.00 % CPU, 0 frames/s, 68 MB working set |
| idle, minimized | 0.00 % CPU |
| 10k events/s synthetic | 831 frames in 20 s, frame CPU p50 0.90 / p99 1.71 / max 3.85 ms |
| 50k events/s synthetic | 822 frames in 20 s, frame CPU p50 0.90 / p99 1.70 / max 4.99 ms |

Against section 24 (p99 1.11 ms at 10k/s, 1.41 ms at 50k/s) the frame p99 is about 0.3-0.6 ms higher; still far under the 8 ms target. Probable cause: the per-frame measuring pass of the toolbars (caching the measured widths would remove it; not done). Idle is unchanged at 0.00 %. The table hot path still allocates nothing once warm (the existing allocation test passes). The `--synthetic` process CPU (10-25 % of a core in the `sec` lines) includes the feed generator thread and was not compared with section 24 (different method); do not read it as a regression or an improvement.

Rule filtering cost was NOT measured on 1M events (the 50 ms filter-rebuild target applies to a rule change too); rules are checked per event without the string memo the query terms use. Open item.

## 27. M8 step 1: network (2026-12-16, release CLI, elevated, no remote session)

`spyglass.exe -o proc,image,file,reg,net --json --stats -d 25 > nul` while `cargo build -p tracer-geo` and three `curl`s ran: 349,297 events (13.9k/s), **channel dropped=0, ETW lost=0**, decode 2.35 us/event, peak queue 11.6 MB, working set 38 MB, peak 54.9 MB (about 20 MB of that is the decompressed DB-IP tables, loaded on the first network event only; a run without `net` never loads them). This is one run, not the full `bench.ps1 stress` gate; the formal gate is in M8 step 5. Offline lookup test: 8.8.8.8 -> US, AS15169 Google.


## 28. M8 step 3: alert rule cost

Command: `cargo test -p tracer-engine --release -- --ignored --nocapture rule_cost` (200,000 synthetic events, mixed file/registry/image,
50 pids, 16 rules incl. the stateful detectors), this machine (Ryzen 9 3900XT), 2026-12-20, not elevated, no capture.

| Metric | Result |
|---|---|
| Rule engine cost | **0.81 us/event** (single thread) |

At 50k events/s that is about 4 % of one core; at 10k events/s under 1 %. The live stress gate with rules on (0 drops) needs an elevated
terminal and is listed for the owner (step 5).


## 29. M8 step 5: acceptance numbers (not elevated; 2026-12-20, commit after step 4)

Machine: Ryzen 9 3900XT, Windows 11 build 26300, Defender running as usual. **Remote-desktop session: none** (the script records it for every row). The agent session was NOT elevated, so everything that needs a real ETW capture is NOT measured here and is listed under "Owner (elevated)".

GUI (`powershell -File bench\gui-bench.ps1 -Sections startup,idle,feed -Secs 25`, summary `bench/results/2026-12-20/summary-gui.md`, medians of seconds 6-25):

| Gate | Result | Verdict |
|---|---|---|
| Idle CPU (window visible, no events) | 0.00 % (0 frames/s) | PASS |
| Idle CPU (minimized) | 0.00 % | PASS |
| Frame CPU p99 at 10k events/s | 1.84 ms (p99.9 4.53, max 4.56) | PASS (< 8 ms) |
| Frame CPU p99 at 50k events/s | 2.78 ms (p99.9 6.69, max 8.79) | PASS (< 8 ms) |
| Process CPU at 10k / 50k events/s | 13.96 % / 26.32 % of one core (includes the synthetic generator thread) | information |
| First frame since process start | 359 ms (max 388) window only; 368 ms with `--synthetic 10000` | information |
| Working set idle / 10k / 50k | 68 / 106 / 178 MB | information |

View-layer cost added by M8 (`cargo test -p tracer-view --release -- --ignored --nocapture observe_cost`, 400k mixed events): **0.99 us/event** for everything `Insights::observe` does (rules, feed, digest, consent, network, signer lookup not included). With the rule engine alone at 0.81 us/event (section 28) this is about 5 % of one core at 50k events/s.

Filter change on 1M stored events (< 50 ms): NOT re-measured (no captured trace here; the filter code was not touched by M8). Last measurement: 2.4-3.1 ms (worst 12.8 ms), section 15.

**DB-IP MMDB decision (embedded or separate file): STAYS EMBEDDED.** Measured (`cargo test -p tracer-geo --release -- --ignored --nocapture size_probe`): 9.0 MB gzip in the binary (country 4.0 + ASN 5.0), 17.3 MB in memory once loaded, load 94 ms on a background thread. The release GUI binary is 19.7 MB. The data is loaded only when the first network event arrives (`Geo::preload`), so idle RAM and start-up are unaffected (table above was measured without network ops). A separate file would save 9 MB on disk and add a failure mode (missing or stale file) for no runtime gain; revisit only if an installer needs a smaller executable.

**Owner (elevated terminal), not run by the agent:**
1. Stress gate with network + alerts: `bench\bench.ps1` stress section (see `bench/README.md`) and confirm 0 drops, 0 ETW lost.
2. Live alert tests: `cargo test -p tracer-engine --test live_alerts -- --ignored --nocapture --test-threads=1`.
3. Other live suites still pass: `cargo test --workspace -- --ignored --test-threads=1`.
4. False-positive run: `spyglass-gui` (elevated) for 10 minutes of normal use plus updating a common app; open Alerts and note each one; then `spyglass --alerts-only --json -o proc,image,file,reg,net -d 600 --output alerts.jsonl` for the same kind of session. Tell the agent the alerts, the rules get tuned from them.


## 30. M8 step 5: elevated gates (2026-12-20, elevated shell, remote session: none)

- **Live tests:** `live_alerts` 2/2 pass (a `Run` value named SpyglassTest and a renamed `whoami.exe` as `svchost.exe` in %TEMP%, both cleaned up); `cargo test --workspace -- --ignored --test-threads=1` all suites pass; no `Spyglass-Trace*` session left (`logman query -ets`).
- **Registry stress (`bench.ps1 -Sections stress`, summary `bench/results/2026-12-20/summary-stress-stressview.md`):** 51.7k-60.8k events/s, **0 channel drops, 0 ETW lost** in all four variants.
- **Network + alerts on, 12 s all-ops run with a registry/file loop (`--alerts`, `--output`):** 81k events/s without `--alerts`: 0 drops, decode 2.09 us/event; 64k events/s with `--alerts`: 0 drops, decode 2.89 us/event (the alert engine adds about 0.8 us/event). One earlier identical run dropped 15,270 of 1.04M (1.5 %) with the queue at its 32 MB cap during an 85k events/s burst; it did not reproduce in the two repeats. **Gate: 0 drops met in 2 of 3 runs at 64-81k events/s; at the queue cap bursts are still dropped and counted (known behavior).**
- **10-minute false-positive run (`--alerts-only -o proc,image,file,reg,net -d 600`, ambient desktop use, no app update was performed):** 10.6M events (17.7k/s), ETW lost 0, channel drops 70,548 (0.67 %, queue peak at the 32 MB cap during bursts). 17 alerts: 12 first-internet-connection (low, expected on a first run: the CLI does not persist the known list), 1 impact-ransomware-rate (high, chrome.exe), 2 persistence-scheduled-task (System, svchost.exe), 1 credential-firefox-store + 1 credential-read-then-internet (both MsMpEng.exe = Windows Defender scanning).
- **Tuning from those numbers:** the rate rule now counts DISTINCT files (chrome rewrote one download file thousands of times); Defender, the search indexer and OneDrive are excluded from the credential-store rules; the scheduled-task rule is `low` and ignores `System` (task files are always written by the Task Scheduler service on behalf of the real program, which is not visible); test added for the repeated-file case.


## 31. M8 step 3.5 (Glass UI): backdrop spike and final gates (2026-12-21; remote session: none in every run)

Spike (`bench\gui-bench.ps1 -Sections startup,idle,feed -ExtraText "--backdrop <kind>"`, summary `bench/results/2026-12-20/summary-gui.md`, medians of seconds 6-25).
All three materials apply and DWM reports them back (`DwmGetWindowAttribute`).

| | none | Mica | Acrylic |
|---|---|---|---|
| first frame since process (window only) | 371 ms | 364 ms | 380 ms |
| idle CPU, visible | 0.00 % | 0.00 % | 0.00 % |
| frame CPU p99 at 10k events/s | 1.79 ms | 1.67 ms | 1.61 ms |
| frame CPU p99 at 50k events/s | 3.38 ms | 2.91 ms | 3.00 ms |
| process CPU at 50k events/s | 27.9 % | 24.8 % | 24.8 % |

Within noise: the backdrop costs nothing measurable in OUR process. **GPU/DWM cost was NOT measured** (the frame numbers are CPU time of our
frame; the compositor's work is in dwm.exe and the GPU, which this script does not read). **Default = Mica**: equal numbers, and Mica is
tinted by the wallpaper only, while Acrylic blurs whatever windows are behind (more compositor work, and it would show the blurred
content of other windows through our panels).

Final gates with the shipped default (Auto -> Mica) after the restyle: idle 0.00 % (visible and minimized), frame CPU p99 1.70 ms at 10k and
2.94 ms at 50k events/s (< 8 ms), first frame 382 ms (window only) / 381 ms (`--synthetic 10000`), working set 70 / 106 / 177 MB.
A glass-on screenshot check cannot show the real system material (the egui screenshot is the framebuffer only), so the look was judged
with `--faux-bg` over a dark, a bright and a busy test wallpaper (`docs/screens/glass-*.png`); screen capture of the desktop was NOT used
(it also captures other people's windows).


## 32. Frosted glass modes (cards, new look; 2026-12-21; remote session: none in every run)

`bench\gui-bench.ps1 -Sections startup,idle,feed -ExtraText "--backdrop <kind>"`, medians of seconds 6-25 (summary `bench/results/2026-12-21/summary-gui.md`).

| | none (solid) | Mica | Acrylic | Strong (default) |
|---|---|---|---|---|
| first frame since process (window only) | 307 ms | 374 ms | 334 ms | 314 ms |
| idle CPU, window visible | 0.00 % | 0.00 % | 0.00 % | 0.00 % |
| idle working set | 70 MB | 70 MB | 70 MB | 83 MB |
| frame CPU p99 at 10k events/s | 2.33 ms | 1.62 ms | 2.20 ms | 2.69 ms |
| frame CPU p99 at 50k events/s | 3.07 ms | 3.14 ms | 3.17 ms | 5.01 ms |
| process CPU at 50k events/s | 26.3 % | 26.2 % | 31.0 % | 29.4 % |

All gates hold (idle 0 %, p99 < 8 ms at 10k and 50k). Strong costs the most: +13 MB at idle (a transparent, alpha-blended surface) and a p99 of 5.0 ms at 50k events/s (max 9.0 ms), still under the gate. GPU/dwm.exe cost was NOT measured (the numbers are our process' frame CPU). Single runs per mode on a machine with ambient load: differences of 1 ms are within noise.

Readability on real pixels (`bench/glass-rig.ps1` + `bench/glass-contrast.py`, bright and busy test wallpaper windows of ours behind a blurred Spyglass): all 16 region/colour pairs pass 4.5:1 for Strong. Findings of the diagnosis: the system backdrop was applied and the clear colour transparent from the start; the problem was opaque panel fills and flush panels. Windows draws Mica/Acrylic flat gray when the window is not active (Acrylic measured as constant 84,84,84), which Strong (accent policy) does not.

## 33. M9: rundown and stacks, elevated gates (2026-12-22; Ryzen 9 3900XT, Windows 11 build 26300, release CLI)

**Live tests:** `live_rundown` 2/2, `live_admin` 4/4, `live_files` 3/3, `live_registry` 3/3, `live_alerts` 2/2, `tracer-capture --ignored` 2/2; no `Spyglass-Trace*` session left. Negative control: with the rundown off the rundown test names neither the key nor the file, with it on it names both, so `KeyObject` / `FileObject` equal the handle's object address on this build.

**Start cost of the rundown** (`spyglass [-p explorer.exe] [--rundown] --stats -d 2 --output x.jsonl`, 5 runs each, time added after the process snapshot):

| selection | rundown | added, median (min-max) | names | runs with a hung name query |
|---|---|---|---|---|
| none | off (default) | 0 ms | 0 | 0 of 5 |
| none | `--rundown` | 362 ms (314-378) | ~19,500 | 4 of 5 |
| `-p explorer.exe` | default (on) | 117 ms (116-119) | ~1,190 | 0 of 5 |

The session is live before the rundown starts, so events queue up and none is missed; the first event reaches the output after 1-2 s with or without it (flush timer). A hung query leaves a duplicate of another program's handle open until Spyglass exits, which is why the rundown is off without a selection.

**Registry stress** (`bench.ps1 -Sections stress [-SpyArgs ...]`, 2 runs per variant, final binary; summaries `bench/results/2026-12-22/summary-stress-{033026,033113,033159}.md`):

| arguments | variant | events/s | decode us/event | peak queue MB | peak RAM MB | channel drops | ETW lost |
|---|---|---|---|---|---|---|---|
| none | `-p __none__` | 56.9k-65.1k | 0.23-0.24 | 7-9 | 28-29 | 0 | 0 |
| none | prints everything | 61.9k-62.2k | 2.6-2.7 | 24-25 | 37-42 | 0 | 0 |
| `--rundown` | `-p __none__` | 52.1k-67.4k | 0.26 | 9 | 27-31 | 0 | 0 |
| `--rundown` | prints everything | 62.2k-62.4k | 2.8-3.0 | 19-25 | 37-41 | 0 | 0 |
| `--stacks` | `-p __none__` | 39.5k-47.5k | 0.33 | 1.4 | 62-63 | 0 | 0 |
| `--stacks` | prints everything | 43.7k-44.8k | 10.7-11.3 | 32-38 | 62-64 | 0 | 0 |

A set taken an hour earlier on a busier machine (`-031705`, `-031754`, `-031842`: 25k-46k events/s, base 3.8-4.3 us/event) also had 0 drops and 0 ETW lost. The load loop itself runs slower with `--stacks` on.

A program that is not running yet (`-p <name>` before launching it) skips the handle scan: rundown adds 0.1 ms.

**`--stacks` failed first, and what fixed it** ("prints everything", 39k-53k events/s):

| state | queue budget | channel drops (two runs) | peak queue MB |
|---|---|---|---|
| as written (`025843`) | 32 MB | 39,717 / 62,563 | 32 |
| frames formatted once per event (`030039`) | 32 MB | 39,091 / 23,068 | 32 |
| same, larger queue (`030341`) | 256 MB | 0 / 0 | 47 / 43 |
| also kernel frames cut at copy (`030649`) | 32 MB | 20,395 / 83,937 | 32 |

So the queue was too small in bytes for the bursts. With `--stacks` the budget is now at least 128 MB (a cap, not an allocation).

**Not measured:** stacks or rundown under file load, the GUI with the rundown, a machine under other load.
