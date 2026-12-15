# Project state and history (moved out of CLAUDE.md)

Long status history and "reality differs from the plan" notes. CLAUDE.md keeps only a short summary.

M0-M6 are done and committed. M5.1 (memory bounds): **flat soak MET (60 min, 0.00 MB/min), 64 MB burst gate NOT met (88-96 MB against 82.5); ~100-150 MB outside the heap during a 2M events/s external burst is unexplained** (BENCHMARKS section 11). M6 (`spyglass --tui`, crates `tracer-view` + `tracer-tui`) is committed; the owner reviews it on a real console. M7 Step 0 (framework spike, `spikes/`, BENCHMARKS section 13) is DONE: **the owner chose egui (eframe, glow backend) on 2026-12-14**; the slint spike was deleted, `spikes/egui-spike` stays as a reference only; M7 is in progress: **S1 (view layer: compact store, off-lock filter rebuild) is done, numbers in BENCHMARKS section 15**; **S2 (`tracer-capture`, `spyglass --cleanup`) and S3 (GUI skeleton `spyglass-gui`: asInvoker, instant window, background start, repaint policy, `--synthetic/--preload/--bench-log`, BENCHMARKS section 17) are done**; **S4 (cached, allocation-free table, BENCHMARKS section 18) and S5 (the design pass, below; BENCHMARKS section 19) are done**; S6-S7 follow the plan (**S6 must re-run `bench\gui-bench.ps1` with NO remote-desktop session**: the S3-S5 numbers were taken with TeamViewer active in part, BENCHMARKS section 19) agreed on 2026-12-14 ( S6 measurements (also: GUI memory breakdown and lowering the ~65 MB GL/egui baseline: no MSAA/depth/stencil, smaller font atlas; an experiment with periodic `ControlTraceW(EVENT_TRACE_CONTROL_FLUSH)` every ~250 ms in live GUI/TUI mode, kept only if latency/CPU numbers justify it; note for EVERY GUI measurement whether a remote-desktop session was active, final numbers with none; GUI store budget presets 64/150/512 MB, default 150), S7 acceptance + `/code-review`); the owner stops the work after S1 to review the numbers. Where this file still describes the plan, section 7 marks
what was finished and where reality differed. Evidence, numbers and raw observations are in
`docs/ETW-NOTES.md` (the source of truth for anything about ETW behaviour on this machine).

Reality that differs from, or adds to, the original plan:

- **Toolchain/deps:** `rust-toolchain.toml` pins `1.98.1` (not "stable"); `windows` is `0.101.0`
  (`BOOL` lives in `windows::core`, `GetTokenInformation` etc. return `Result`).
- **Providers are enabled per `--ops`:** Kernel-File only with `file`, Kernel-Registry only with `reg`.
  **Kernel-Process (PROCESS keyword) is always on**: its Start events name the process of every other event.
- **Kernel-File is enabled WITH `FILEIO` (0x20), always paired with an `EVENT_FILTER_TYPE_EVENT_ID`
  filter** admitting only ids 10, 11, 12, 14, 15, 16, 24, 26, 27, 28, 30. `Close` (14) and `OperationEnd`
  (24) exist only under FILEIO; Close evicts FileObjects, OperationEnd carries the NTSTATUS of a Create.
  A test enforces that FILEIO is never enabled without the id filter.
- **Create/Open carry a status.** `Create` (12) is held by `Irp` until `OperationEnd` (24) and ONE event is
  emitted (`Open`, or `Create` for a new file) with `detail.status` + `status_name`. Observed order for a new
  file: `Create, End, CreateNewFile(30), End`, so "new file" comes from `IoStatus.Information == FILE_CREATED`
  on the first End. OperationEnd events with no pending Create are dropped BEFORE TDH decoding. A pending
  create times out after 5 s and is emitted with `status: null`.
- **`delete_on_close` is an approximation.** `del`/`DeleteFile` open with FILE_DELETE_ON_CLOSE and produce no
  DeletePath event; a `Delete` (`detail.via = "delete_on_close"`) is reported when that FileObject is closed.
- **Registry: `KeyName` and `BaseName` are empty in practice.** A key is named only by the relative open that
  created its `KeyObject`; every later event is resolved through the `KeyObject -> path` table. A key opened
  before the trace is never named: such events are `unresolved` (null path, `relative_name`, `base_object`),
  never guessed.
- **Registry `CapturedData`/`PreviousData` are empty on this Windows build** (also at verbose level), so value
  data is not available. `--reg-data` is hidden and prints a warning; type and size are real.
- **One `RegCreateKeyEx` produces several events:** a failed lookup of the whole path (`KeyObject = 0`,
  `OBJECT_NAME_NOT_FOUND`) and then one CreateKey per component. Registry symlinks show `REPARSE` statuses.
- **Output is not ordered by `ts`.** Creates are emitted when their End arrives (or after the timeout) with the
  timestamp of the operation's start. Consumers that need an order must sort.
- **Real-time ETW reorders events across per-CPU buffers.** State tables use tombstones (a Close seen before its
  older Create must not be undone) and never trust an End older than the Create it would complete.
- **TDH needs a retry loop** on `ERROR_INSUFFICIENT_BUFFER` (the size can change between the two calls); the
  schema cache stores a failure only for a definitive `ERROR_NOT_FOUND`.
- **Queue (M4): byte-budget, not a bounded channel.** ETW delivers events in bursts (the queue peaks at 100-140k events at
  55-65k events/s). `etw_core::queue` is an unbounded channel plus an in-flight byte budget (64 MB until 2026-12-14, **32 MB default since**; hidden
  `--channel-capacity <MB>`); stress runs show 0 drops at 35-44 MB peak RAM. Decode speed was never the problem (2-4 us/event
  release, 10-20 % busy), so there is no parallel or hand-rolled decoding. Numbers: `docs/ETW-NOTES.md` ("M4").
- **The process filter runs BEFORE TDH decoding** (known, unselected PIDs are skipped; Kernel-Process events and unknown PIDs
  never are; an OperationEnd that completes a pending Create never is; a `Close`/`CloseKey` is not decoded but still evicts its
  entry from a raw pointer peek, because it can be logged under another PID, e.g. System). The file/registry tables therefore
  learn only from selected processes.
- **M5 measured (docs/BENCHMARKS.md is the source of truth; every number there comes from `bench/bench.ps1` logs):**
  cold start `spyglass -d 0` median 91.6 ms / p95 122.6 ms (goal <100 ms: met by the median, not the tail; the process snapshot is ~39 ms of it);
  time to the first event 1.0-2.0 s (ETW 1 s flush timer, not spyglass). Tracing a `cargo build --release` changes its wall time by -0.1..+3.3 %
  (spyglass workspace, 30.6 s) and +0.1..+1.3 % (ripgrep, 17.1 s): within noise; 0 channel drops, 0 ETW lost in every build run.
  **RAM against the <15 MB target (two numbers, target NOT changed): idle median 18.0 MB peak (14.2-24.3), typical 19.2 MB (16.7-22.6) at an
  ambient 11-30k events/s on this machine (7-8 MB at exit); stress peak 30-44 MB; synthetic bursts 43-97 MB.** The target is not met here.
- **Open items found by M5 (not fixed, do not forget them):** (1) soak 1 had one external burst (~10 s) that exhausted the 64 MB budget
  (2.9M events dropped, 25 %) and peaked the working set at 326.8 MB; the queue explains only ~75 MB of it (its accounting is accurate:
  x1.07-1.17), ~250 MB is unexplained and was not reproducible (not in soak 2, not in synthetic bursts up to ~220k events/s). (2) Memory still
  grows ~1.3 MB/min between minutes 5 and 10 of a soak (the `FileKey` map fills toward its 50k cap; 20k entries, 27k interned strings, after
  10 min); bounded, but the plateau was not measured and may sit above the 15 MB target; a smaller `FileKey` cap would trade RAM for the
  resolution of files opened before the trace. (3) Idle RAM peak is 18.0 MB now against 12.6-14.1 MB in M4: M4 was measured at 4-6k events/s ambient, M5 at 11-30k (the peak follows the ambient event rate, set by queued bursts); not yet profiled further. (4) The owner reviews pretty mode on a real console and sends feedback before M6.
- **M5.1 memory bounds (committed as PARTIAL; flat-soak gate NOT met, 64 MB burst gate UNTESTED; numbers and method in `docs/BENCHMARKS.md` sections 9-10, facts in ETW-NOTES "M5.1"):**
  *Instruments added* (all hidden or off by default): `--mem-log FILE` (one JSON line per second), `--stats` container table (len/cap/est. bytes), busiest second
  with its top processes, `FileKey` counters, process-heap probe (`HeapSummary`), optional counting allocator (`--features mem-profile`), `examples/burstgen.rs`,
  and bench sections `burstfile`, `idle60`, `ab` plus `-MemLog`, `-SpyArgs`, `-BuildOnly`. *Changes:* `FileKey` cap 16,384 (no measured hit was older); `NameDelete`
  of unselected processes evicts its key without decoding; queue budget reserved BEFORE the copy and `footprint()` fitted (x0.99-1.03 of real memory);
  tombstone/pending queues bounded by live entries; sparse containers shrink once a second; `HeapCompact` once a second (`--no-heap-compact` to turn off).
  *Findings:* the soak-1 burst (327 MB) was NOT reproduced (burstgen: 23-31k file events/s, working set 24-28 MB) and cannot be attributed (its stats were overwritten);
  the M4 -> M5 idle jump (12.6-14.1 -> 18.0 MB) is methodology (ambient load and a helper process), the two binaries are equal; `-d 0` already peaks at 10.1 MB;
  the process heap holds 8-11 MB committed for 0.2-1.5 MB allocated. *Gate (as of the first commit; SUPERSEDED by the overnight run, BENCHMARKS section 11):* the +0.25..+0.34 MB/min of 10-minute soaks was warm-up: a 60-min soak is flat (0.00 MB/min, minutes 5-60),
  ETW buffers are constant (3.4 MB); the 64 MB burst gate was then run for real and is NOT met (peak 88-96 MB, overhead 14-22 MB vs the 8.4 MB assumed). Heap compaction stays unproven but harmless.
  RAM at rest after the fixes: idle 13.0 MB at ~8.5k events/s ambient, 15.1 at 11.6k, 24 at 40k+; typical median 16.5 MB; the 15 MB target is unchanged.
- **M6 (TUI):** `tracer-view` (no drawing; shared with M7): byte-budgeted `EventStore`, `ViewFilter` (query terms `p:` `path:` `k:` `op:` `!fail`), `Aggregates`, pause/scroll in `ViewState`, `Snapshot`, `ViewSink` (batches
  decode-thread events into a `Mutex<ViewState>`), styling as data. `tracer-tui`: ratatui 0.30 renderer, `theme.rs` holds every visual constant, `input.rs` key handling (tested), `ui.rs` drawing (tested on a `TestBackend`).
  `--tui` conflicts with `--json/--raw/--output` and needs a TTY. View layer: 4M events/s push, snapshot 5 us, filter rebuild 6.5 ms per 160k events. Not tested by Claude: a real console (no TTY available to the agent).
- **GUI design (owner direction 2026-12-14, implemented in M7 S5): "a thermal camera for processes".** The only bold element is the thermal strip (one lane per target, last 60 s in 250 ms cells, colour = events/s on the ramp #1B2A5C #5B2A9E #E0457B #FF8A3D #FFE08A #FFFFFF, log scale with a 30/s floor and a 10k/s ceiling); the ramp is used ONLY there. Everything else is quiet: black-navy base #0A1020, raised #111A2E, selection #18243D, text #DCE3F0, secondary #8B97AD (violet-black palette replaced by navy on 2026-12-14), no borders/shadows/rounding/gradients, regions separated by tone; each event shows ONE Phosphor icon chosen by (kind, op) (shape = action, hue = kind; the mapping is the `EVENTS` table in theme.rs, a legend opens from the "?" button, hovering an icon says e.g. "File · Write"), in muted hues away from the ramp; red only for failures, always with ✕; path = directory in secondary text + name in primary text (middle ellipsis keeps the name); fonts Atkinson Hyperlegible Next (UI) and Iosevka (paths, PIDs, times, numbers), both OFL, embedded (Iosevka subset); copy in sentence case with plain verbs; the only motion is the strip. Layout: target bar / strip / filter row / table + details drawer / status bar of separate segments. All of it is data in `crates/tracer-gui/src/theme.rs` (tests enforce AA contrast). The side panel (top processes/paths) of the original M7 list was dropped in favour of the strip; `--demo` is the screenshot scenario.
- **M7 progress after S5 (2026-12-14):** targets change on a running capture without a restart (`Capture::set_procs`); targets with spaces work (quoted `p:"My App.exe"` query terms); hidden `--learn-all` / GUI `learn_all: true` = state learning (file Create/NameCreate and registry CreateKey/OpenKey of unselected processes feed the path tables, never shown; decode thread 1-7 % of a core, tables <1 MB, BENCHMARKS section 22, PROVISIONAL: TeamViewer present). **S6 done (BENCHMARKS sections 23-24, no remote session): GUI idle 0.00 % CPU, frame p99 1.11 ms at 10k/s and 1.41 ms at 50k/s, first frame ~250 ms, baseline ~70 MB (~58 MB of it GL/driver, not reducible by the knobs tried), 1M events = 201 MB; periodic FLUSH every 250 ms kept in GUI and `--tui` (mean lag 1,335 -> 410 ms, +~0.5 % of a core).** **S7 acceptance run done (BENCHMARKS section 25): 10-min GUI soak 0 drops / 0 ETW lost, store+heap flat after the budget fills, working set +7 MB over the last 4 minutes (PARTIAL); stress gate 0 drops; 374 tests; admin tests pass.** /code-review (medium, d3bee54~1..HEAD) done: fixed `--children` lost on live target change, the start-up race for target edits, flush loop ending on a transient error, empty quoted terms; M7 COMPLETE. Next: show the M8 plan and STOP (no M8 code before the owner approves).
- **Owner decisions 2026-12-14:** TUI kept as is; times are LOCAL in pretty mode and the TUI (JSON `ts` stays UTC); GUI = egui (eframe, glow); default queue budget 32 MB (stress gate re-run: 0 drops, peak queue 9-21 MB, BENCHMARKS section 14); the 100-150 MB non-heap burst memory is a KNOWN LIMITATION, no longer chased (`--mem-log` stays).
- **M5.1 overnight (2026-12-14):** hidden `--debug-stall <SECS>` holds the decode thread so the 64 MB queue really fills; `bench.ps1 -Sections fill`; `bench\overnight.ps1`; `--mem-log` now has `etw_buffers` and `vm` (VirtualQuery + all heaps).
- **Bench tooling:** `bench/bench.ps1` (elevated; sections cold, stress, burst, rest, build, soak) writes only scrubbed summaries to
  `bench/results/<date>/`; raw JSONL traces live in `%TEMP%\spyglass-bench`, are deleted after extraction and must NEVER be committed
  (`.gitignore` covers `bench/results/**/*.jsonl`). It stops spyglass through the hidden `--stop-file <FILE>` flag (no console tricks).
  `Start-Process -Verb RunAs` from an agent needs the UAC prompt answered: a launch that blocks for minutes did NOT start anything.
- **PowerShell corrupts non-ASCII when piping, in 5.1 AND in 7** (the console code page decodes spyglass' UTF-8); see README for the
  exact settings. Pretty mode on a live console was not tested by Claude (the owner reviews it).

## M7.1 usability (2026-12-16) - what exists and what did not get done

Modules: `responsive.rs` (measure + overflow into "More"), `plain.rs` (plain words), `actions.rs` (launching, never elevated; hashing; URLs), `signer.rs` (WinVerifyTrust incl. catalogs), `crosshair.rs` (pick a window), `settings.rs`, `shot.rs` (`--screenshot`), `app/rowmenu.rs` (menus, chips, dialogs), `app/keys.rs`, `app/tour.rs`; `tracer-view/src/rules.rs` (include/exclude/highlight/only-problems rules + time range, part of `ViewFilter`).
Deliberately NOT done / differs from the brief: (1) column WIDTHS are not user-resizable (columns are character-based); the header menu hides Time and PID only and settings store those two flags. (2) When the window is elevated, Explorer / Regedit / properties / URLs are NOT launched at all (a copy dialog instead); a de-elevated launch through the shell was not built or verified, so only a non-elevated window launches them. (3) Rule filtering cost on 1M events is not measured. (4) The toolbar measuring pass runs every frame (frame p99 +0.3-0.6 ms vs S6); caching the widths is the obvious fix. (5) Ctrl+X clears the display without confirmation (as Procmon does; /code-review flagged it).
Pre-existing flaky test (not touched by M7.1): `etw-core winutil::tests::the_address_space_summary_accounts_for_this_process` failed once in a parallel run, passes alone (6/6).
