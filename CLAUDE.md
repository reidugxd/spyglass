# CLAUDE.md — Spyglass: a driverless ETW system tracer for Windows, in Rust

> "Spyglass" is only a working name; renaming it later is cheap. This file is the
> project brief for Claude Code, so read all of it before writing any code.

## 0. Current state (this repo copy is the only copy; read this first)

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

## 1. What we are building

Spyglass is a native Windows tool that shows, live, everything a program does:
files it creates, reads, writes and deletes, registry keys it opens or sets,
processes it starts and DLLs it loads. It runs **without a kernel driver**, using
only ETW (Event Tracing for Windows).

It replaces the Sysinternals **Process Monitor** for observation work, and also
ProcMonX, which was archived in 2020. Procmon needs a minifilter driver and is
GUI-only. Spyglass is meant to be:

- **Driverless.** It uses ETW real-time sessions only, so there is nothing to sign
  and nothing to break HVCI.
- **Filtered at capture time.** Unwanted events are dropped before they are
  decoded and stored.
- **Headless first.** It streams JSONL to stdout, so you can pipe it to `jq`, use
  it in CI, or leave it running for long hunts.
- **Small and fast.** The targets are cold start under 100 ms, idle RAM under
  15 MB, zero dropped events during a full `cargo build`. These are goals we
  measure and publish, not claims.
- **Good-looking when live.** A later milestone adds a ratatui view that is
  meant for screen recordings and demo reels.

It is **observation only**. ETW cannot block operations, and we will not pretend
it can.

### Killer use case
```
spyglass --proc Discord.exe --ops file,reg --json | jq .
spyglass --proc setup.exe --duration 60 --output install-trace.jsonl
```

## 2. Who you are working with

- **User:** Reidu, a 3rd-year mechatronics student at UPB in Bucharest. He has
  programming, embedded and cybersecurity background and is new to ETW internals.
  He may write in Romanian or English, so reply in the language he uses. Code,
  comments, commit messages and docs are in English.
- **Machine:** Windows desktop with a Ryzen 9 3900XT (12C/24T, two CCDs). Check
  the Windows version with `winver` / `[System.Environment]::OSVersion` before
  relying on Win11-only APIs.
- He wants to understand the concepts, not only receive code. When you introduce
  an ETW concept (session, provider, keyword, TDH, rundown), explain it in 2–4
  sentences the first time.

## 3. Ground rules

1. **Do one milestone at a time** (section 7). At the end of each one, stop,
   summarize what works, show how to run it, and wait for the go-ahead.
2. Use **plan mode** before any milestone that touches more than about 3 files.
3. **Use no ETW crate.** Do not depend on `ferrisetw`: its 1.2.0 release pins
   `windows ^0.57` and it is barely maintained. Do not depend on `ferrisetw2`
   either: it is AI-maintained and its provenance is unverified. Write our own
   thin layer on `windows` (windows-rs). You may *read* their source, and
   Microsoft's `krabsetw` (C++) and ProcMonX (C#), as references.
4. **Pin a single `windows` crate version** in `[workspace.dependencies]`. Get the
   current latest with `cargo search windows` / `cargo add` instead of guessing.
   Do the same for every other dependency.
5. **Keep `unsafe` contained.** All FFI lives in `etw-core` (and small, clearly
   marked modules elsewhere if they are unavoidable). Every `unsafe` block gets a
   `// SAFETY:` comment. Use `#![deny(unsafe_op_in_unsafe_fn)]` and
   `#![warn(clippy::undocumented_unsafe_blocks)]`.
6. **Wrap every OS resource in an RAII type.** Session handles, consumer trace
   handles and process handles all get a type whose `Drop` cleans up.
7. **CI must stay green:** `cargo fmt --check`, `cargo clippy --workspace
   --all-targets -- -D warnings`, `cargo test --workspace`.
8. **Never claim a number you didn't measure.** Performance claims go in
   `docs/BENCHMARKS.md` with the command, the machine and the date.
9. **Do not invent API details.** If you are unsure of a struct field, flag, event
   ID or keyword value, check Microsoft Learn or the provider manifest on the
   machine (section 5.4). Several values in this file come from memory and are
   marked "verify".

## Token efficiency
- Run tests with `cargo test -q`; show me only failures and the summary line.
- Repeat the full suite 3 times (not 10 or 15) unless a test is suspected flaky.
- Benchmark and soak scripts write to files; read and report only summaries and medians.
- Don't print whole files or long logs; summarize them and quote only the relevant lines.
- Run /code-review only at the end of milestones that touch etw-core or the pipeline
  (skip it for M5).
- I /clear between milestones: CLAUDE.md and docs/ must hold everything needed to
  resume, so update them before saying a milestone is done.

## 4. Workspace layout

```
spyglass/
├── Cargo.toml                 # [workspace], shared deps, release profile (panic stays "unwind")
├── rust-toolchain.toml        # 1.98.1, x86_64-pc-windows-msvc
├── CLAUDE.md  README.md
├── docs/ARCHITECTURE.md  docs/ETW-NOTES.md  docs/BENCHMARKS.md
├── bench/                     # bench.ps1 + README + results/<date>/ (scrubbed summaries only)
├── crates/
│   ├── tracer-capture/        # (M7 S2) capture lifecycle shared by CLI and GUI: providers_for, Capture::start/stop, panic hook, cleanup_stale
│   ├── etw-core/              # REUSABLE, knows nothing about "spyglass"; ALL FFI lives here
│   │   └── src/ lib.rs error.rs elevation.rs (is_elevated, current_user_sid)
│   │            session.rs (Session, stop_session_by_name, event-id filter)
│   │            consumer.rs (OpenTrace/ProcessTrace thread, callback, Counters, EventStream)
│   │            trace.rs (LiveTrace: ordered shutdown) console.rs (Ctrl+C handler)
│   │            record.rs (OwnedEvent) tdh.rs (schema cache + decoder) time.rs (FILETIME -> RFC 3339)
│   │            provider.rs (GUIDs, keywords, id filters) winutil.rs (snapshot, NT->DOS paths)
│   ├── tracer-engine/         # normalization, correlation, filtering (no FFI)
│   │   ├── src/ model.rs filter.rs pipeline.rs (Worker, run)
│   │   │        state/{capped,process,file,registry}.rs   # bounded tables, tombstones
│   │   │        normalize/{process,file,registry,status}.rs
│   │   └── tests/ pipeline_e2e file_e2e registry_e2e prefilter_e2e (real TDH, no admin)
│   │              decode_ceiling (#[ignore], synthetic release ceiling)
│   │              live_admin live_files live_registry (#[ignore], admin)
│   ├── tracer-cli/            # binary `spyglass` (main.rs, output.rs)
│   ├── tracer-view/           # (M6, done) shared view layer, no drawing: event store, filters, aggregates, scroll/pause, styling data
│   ├── tracer-tui/            # (M6, done) ratatui renderer over tracer-view (`spyglass --tui`)
│   └── tracer-gui/            # (M7 S3, in progress) egui window, binary `spyglass-gui`: engine.rs (background capture/feed, repaint policy), app.rs, theme.rs, synth.rs, bench.rs
└── .github/workflows/ci.yml   # windows-latest: fmt, clippy, test
```

`etw-core` must stay generic, because the same engine will later power a DPC/ISR
latency analyzer and an install-change recorder. It must not import anything
from `tracer-*`.

## 5. Technical design

### 5.1 Sessions

- **One real-time session per process,** named `Spyglass-Trace-<pid>` (so a second instance never stops a live one; the bare `Spyglass-Trace` is the legacy name, always treated as leftover; stale recovery and `--cleanup` stop only legacy or dead-PID sessions, see `tracer-capture`), carrying the
  **manifest-based kernel providers** (5.2). These work in a normal private
  real-time session with admin rights, so we do **not** use the
  `NT Kernel Logger` singleton, which Procmon and other tools fight over.
- A second session using `EVENT_TRACE_SYSTEM_LOGGER_MODE` with classic kernel
  flags is **post-MVP**, and only if needed (stack walks, DiskIO). Do not build
  it early.
- `EVENT_TRACE_PROPERTIES` must be allocated with extra space for the logger name
  after the struct. Set `Wnode.BufferSize` to the total size and
  `LoggerNameOffset` to the struct size.
  `LogFileMode = EVENT_TRACE_REAL_TIME_MODE`. `Wnode.ClientContext = 1` (QPC).
  `Wnode.Flags = WNODE_FLAG_TRACED_GUID`.
- `FlushTimer = 1` (second), so live output appears quickly. ETW normally lags
  1–3 s, which hurts a live demo.
- Buffers: start with `BufferSize = 64` (KB), `MinimumBuffers = 2 * logical CPUs`,
  `MaximumBuffers = 4 * MinimumBuffers`, then tune against measured lost-event
  counts.
- **If a stale session exists** (`StartTraceW` returns `ERROR_ALREADY_EXISTS`):
  stop it by name with `ControlTraceW(..., EVENT_TRACE_CONTROL_STOP)`, then retry
  once.
- **The session must always be stopped on exit:**
  - Normal exit: `Drop` on the session guard.
  - Ctrl+C / console close: `SetConsoleCtrlHandler` signals shutdown, and then
    the guards drop.
  - Panic: keep `panic = "unwind"` (do **not** use `abort` in the release
    profile, because it skips `Drop`) and also install a panic hook that stops
    the session by name.
  - Verify with `logman query -ets`: no `Spyglass-Trace*` session of this process must be listed after
    any kind of exit.
- Windows has a limit of 64 concurrent sessions. Report `ERROR_NO_SYSTEM_RESOURCES`
  clearly.

### 5.2 Providers (as implemented; GUIDs and keywords verified on this machine, see docs/ETW-NOTES.md)

| Provider | GUID | Enabled when | Keywords | Events used |
|---|---|---|---|---|
| Microsoft-Windows-Kernel-Process | `22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716` | ALWAYS (PROCESS); IMAGE only with `image` | PROCESS `0x10`, IMAGE `0x40` | 1 ProcessStart, 2 ProcessStop, 5 ImageLoad, 6 ImageUnload, 15 ProcessRundown |
| Microsoft-Windows-Kernel-File | `EDD08927-9CC4-4E65-B970-C2560FB5C289` | `file` in `--ops` | `0x1ff0` = FILENAME, FILEIO, OP_END, CREATE, READ, WRITE, DELETE_PATH, RENAME_SETLINK_PATH, CREATE_NEW_FILE, **plus an event-id filter** `{10,11,12,14,15,16,24,26,27,28,30}` | 10/11 NameCreate/NameDelete, 12 Create, 14 Close, 15 Read, 16 Write, 24 OperationEnd, 26 DeletePath, 27 RenamePath, 28 SetLinkPath, 30 CreateNewFile |
| Microsoft-Windows-Kernel-Registry | `70EB4F03-C1DE-4F73-A051-33D13D5413BD` | `reg` in `--ops` | `0x7301` = CreateKey `0x1000`, OpenKey `0x2000`, DeleteKey `0x4000`, SetValueKey `0x100`, DeleteValueKey `0x200`, CloseKey `0x1` (no Query/Enumerate bits) | 1 CreateKey, 2 OpenKey, 3 DeleteKey, 5 SetValueKey, 6 DeleteValueKey, 13 CloseKey |
| Microsoft-Windows-Kernel-Network | `7DD42A49-5329-4832-8DFD-43D979153A88` | post-MVP | IPV4 `0x10`, IPV6 `0x20` | TCP/UDP |

`FILEIO` (0x20) is the only keyword that carries Kernel-File `Close` and `OperationEnd`. Without a filter it
floods the session, so it is NEVER enabled without the event-id filter (`Provider.event_ids`, a unit test
enforces it). ETW applies the filter at the source, before any copy.

Enable each provider with `EnableTraceEx2(..., EVENT_CONTROL_CODE_ENABLE_PROVIDER, level, MatchAnyKeyword,
0, 0, &ENABLE_TRACE_PARAMETERS)`; `ENABLE_TRACE_PARAMETERS` carries the `EVENT_FILTER_TYPE_EVENT_ID` descriptor
(filter-in, at most 64 ids). Level is 4 (information); `Provider.level` exists for experiments.

### 5.3 Consumer and threading

```
[ETW buffers] -> ProcessTrace thread (callback)
                    | copy -> OwnedEvent (header + Vec<u8> user data)
                    v
           bounded crossbeam channel (or lock-free ring)   <- count drops here
                    v
           decode/normalize thread(s): TDH (cached) -> model::Event
                    v
           correlate (state maps) -> filter -> sink (JSONL / pretty / TUI)
```

- `OpenTraceW` with `PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD`.
  Do **not** set `PROCESS_TRACE_MODE_RAW_TIMESTAMP`, so `TimeStamp` comes back as
  a FILETIME and is simple to convert.
- `ProcessTrace` blocks, so run it on its own `std::thread`. Stop it by stopping
  the session; `CloseTrace` then lets `ProcessTrace` return.
- **The callback must be minimal:** copy the event, push it, return. No TDH, no
  allocation-heavy work, no locks shared with slow code. If the channel is full,
  increment an `AtomicU64` drop counter and discard the event; never block the
  callback.
- Callback context: pass a pointer to a leaked or `Arc`-owned state through
  `EVENT_TRACE_LOGFILEW.Context`. Read it back from `EVENT_RECORD.UserContext`.
  Document the lifetime clearly (`// SAFETY:`).
- **Lost-event stats:**
  - ETW-side: `ControlTraceW(EVENT_TRACE_CONTROL_QUERY)` → `EventsLost`,
    `RealTimeBuffersLost`.
  - Our side: the channel drop counter.
  - Show both in `--stats`.

### 5.4 Verifying providers on the machine

```
logman query providers "Microsoft-Windows-Kernel-File"
wevtutil gp Microsoft-Windows-Kernel-File /ge /gm:true
```

Record what you confirm in `docs/ETW-NOTES.md`. If a value differs from the
table above, update the table in this file too.

### 5.5 TDH decoding

- `TdhGetEventInformation` → `TRACE_EVENT_INFO`, then walk
  `EventPropertyInfoArray`.
- **Cache the schema** by `(provider GUID, event id, version, opcode)`. Calling
  TDH for every event is too slow.
- Decode the property types we actually see: `UInt8/16/32/64`, `Pointer` (its
  size depends on `EVENT_HEADER_FLAG_32_BIT_HEADER` / `64_BIT_HEADER`),
  `UnicodeString` (null-terminated UTF-16), `AnsiString`, `GUID`, `FILETIME`,
  `SID`, `Boolean`, `HexInt32/64`.
- Start with a hand-written, offset-walking decoder over the cached property
  list. Use `TdhFormatProperty` only as a fallback or for debugging.
- Get provider, task and opcode names from `TRACE_EVENT_INFO` offsets. Use them
  in `--raw` debug output, which helps when verifying IDs.

- **Retry the two-call protocol.** `TdhGetEventInformation`/`TdhEnumerateManifestProviderEvents` can answer
  `ERROR_INSUFFICIENT_BUFFER` again on the second call (the size changed in between). Loop (8 attempts).
- **Negative schema caching only for `ERROR_NOT_FOUND`;** any other error is retried on the next event.
- Property names come from the manifest and are matched by NAME, never by position (v0 and v1 of an event differ).
- The decoder stops at the first unknown type or truncation instead of guessing offsets; `Decoded.consumed`
  lets tests assert that every payload byte was accounted for.

### 5.6 Correlation (the hard part)

**Processes** (done, M1)
- Seed from a Toolhelp snapshot taken AFTER the session is live; update from Kernel-Process Start/Stop/Rundown.
- Keyed by `(pid, creation time)`; exited processes stay resolvable for 10 s.
- For ProcessStart the HEADER pid is the creator: always use the payload `ProcessID`.

**Files** (done, M2)
- `FileObject -> path` from Create (12) (`FileName` is a full NT path), plus `FileKey -> path` from NameCreate and
  from resolved I/O. Close (14) evicts. Both maps are capped (50 000, oldest first), paths are interned (`Arc<str>`).
- Failed creates (NT_ERROR status) drop their entry at once (no Close will come).
- Out-of-order delivery: a Close for an unknown object leaves a 10 s tombstone with its timestamp, so a later-arriving
  OLDER Create cannot resurrect it; an OperationEnd older than the pending Create is not theirs (Irp addresses are reused).
- Unresolved Read/Write: `path: null`, `unresolved: true`, `detail.file_object`. Never guessed.
- NT -> DOS: `\Device\HarddiskVolumeN` via `QueryDosDeviceW`, `\??\`, `\SystemRoot\`, `\Device\Mup\` -> UNC. Directory
  paths have no trailing backslash (drive roots keep it).

**Registry** (done, M3)
- `KeyObject -> path` (capped, interned, tombstones). `\REGISTRY\MACHINE` -> `HKLM`; the current user's SID (from the
  token) -> `HKCU`; `<SID>_Classes` -> `HKCU\Software\Classes`; other SIDs -> `HKU\<SID>`; app hives unchanged.
- `KeyName`/`BaseName` are empty in practice; only a relative open (`BaseObject` + `RelativeName`) names a key and later
  events resolve by `KeyObject`. A process' HKCU root appears as an absolute open of `\REGISTRY\USER\<SID>` the first time
  it is used; a base opened before the trace is never named, so opens relative to it are `unresolved` (honest, not guessed).
  A registry rundown (backlog, top priority) would fix this.
- Opens through registry symlinks show `REPARSE`/`REPARSE_GLOBAL` statuses with `KeyObject = 0`.

**Self-exclusion**
- Always drop events from our own PID (in the callback, counted). Writing output to a file would otherwise feed back.

### 5.7 Output model (JSONL, one event per line, stable schema)

```json
{"ts":"2026-12-13T11:31:02.123456Z","pid":1234,"tid":5678,"proc":"Discord.exe",
 "kind":"file","op":"Write","path":"C:\\Users\\x\\AppData\\Roaming\\discord\\Local State",
 "detail":{"offset":0,"size":4096,"flags":"0x60a00"},"unresolved":false}
```

- `--json` prints a header line first: `{"schema_version":1,"tool":"spyglass","version":"..."}`.
- `kind`: `process | image | file | registry | network`.
- `op` (as implemented): process/image `Start Stop Load Unload`; file `Open Create Read Write Delete Rename Link`;
  registry `CreateKey OpenKey DeleteKey SetValue DeleteValue`.
- Every `Open`/`Create` and every registry event carries `detail.status` (hex NTSTATUS, `null` only for a timed-out
  file create) and `detail.status_name` for the common ones. Failed operations are reported, not hidden.
- Rename: `path` is the NEW path, `detail.old_path` the old one. Registry: `detail.value` ("(Default)" for the unnamed
  value), `detail.value_type`, `detail.size`, `detail.disposition` on CreateKey.
- **The stream is not ordered by `ts`** (file creates are emitted at their End, or after a 5 s timeout, with the start
  timestamp). Sort if you need an order.
- Serialization uses `serde`; names are as written above (`kind` snake_case, `op` as listed).
- **Pretty mode (the default on a TTY):** one aligned line per event. (Colors/layout polish belongs to M4/M6.)

### 5.8 CLI (as implemented; `clap` derive)

```
spyglass [OPTIONS]
  -p, --proc <NAME|PID>      repeatable; process name match is case-insensitive
      --children             also the descendants of the selected processes
  -o, --ops <LIST>           proc,image,file,reg (alias registry); default all four.
                             A provider is enabled in the session only if its op is listed
                             (Kernel-Process is always on, see section 0)
      --path <SUBSTR>        only events whose path (or old_path) contains SUBSTR, case-insensitive
      --json                 JSONL output (default when stdout is not a TTY)
      --output <FILE>        JSONL to a file (opened before the session starts; bad path = exit 1)
      --all                  pretty mode only: also show successful OpenKey (hidden by default)
      --raw                  debug: dump every event with its decoded TDH properties
  -d, --duration <SECS>      stop automatically
      --stats                counters at exit: ETW lost, queue peak, decode us/event, tables, memory
      --cleanup              stop leftover Spyglass-Trace-<pid> sessions of dead processes, report, exit 0 (also when none)
      --tui                  live terminal view (needs a TTY; conflicts with --json/--raw/--output), see README
  hidden: --tui-store <MB>, --debug-stall <SECS>, --debug-panic, --file-filter <full|no-status|none>, --channel-capacity <MB>, --stop-file <FILE>, --reg-data
```

A filter expression language is post-MVP.

- Exit codes: 0 ok, 1 error (also when the session is stopped by someone else), 2 not elevated, 101 panic.
- Closing stdout (`| head`, jq exits) is detected on write and turns into a normal shutdown with exit 0.
- Pretty output: colored by kind (process magenta, image blue, file green, registry yellow), failures in red with their
  status name, paths shortened in the middle to the terminal width, `NO_COLOR`/pipes respected via `anstream`.
- `--reg-data` is HIDDEN: the kernel supplies no value data on this Windows build, so using it prints one warning
  (`registry value data is not provided by this Windows build`). The decoding code and its unit tests are kept.

### 5.9 Elevation

Check `TokenElevation` at startup. If the process is not elevated, print a clear
one-line error ("Spyglass needs an elevated (Administrator) terminal to start
kernel ETW providers") and exit with code 2. Do not auto-relaunch for the MVP.

## 6. Dependencies (latest versions via `cargo add`)

- `windows` with features, at minimum:
  - `Win32_Foundation`
  - `Win32_System_Diagnostics_Etw`
  - `Win32_Security`
  - `Win32_System_Threading`
  - `Win32_System_Console`
  - `Win32_System_Diagnostics_ToolHelp`
  - `Win32_System_ProcessStatus`
  - `Win32_Storage_FileSystem`
  - `Win32_System_Time`

  Add features only as needed.
- `crossbeam-channel`, `serde`, `serde_json`, `clap` (derive), `anyhow` (bin),
  `thiserror` (libs), `tracing` + `tracing-subscriber` (our own diagnostics, to
  stderr), `owo-colors` or `anstream`/`anstyle` for pretty output, `time` or
  `chrono` for timestamps.
- Later: `ratatui` + `crossterm` (TUI), `hdrhistogram` (benchmarks).

Release profile:
```toml
[profile.release]
lto = "fat"
codegen-units = 1
strip = true
# panic stays "unwind": see 5.1
```

## 7. Milestones (stop after each one)

**M0 - Scaffold and session lifecycle: DONE** (`7e87cb5`). Session RAII stopped on normal exit, Ctrl+C, panic and
external stop; stale sessions recovered; elevation check (exit 2); per-provider counters.

**M1 - TDH decoder and processes: DONE** (`9cd783f`). Schema cache, hand-written decoder, `--raw`, process table with
snapshot seeding, Start/Stop/Load/Unload with correct names and paths.

**M2 - Files: DONE.** Kernel-File normalization with NTSTATUS, bounded FileObject/FileKey tables, event-id filter,
out-of-order tolerance, delete-on-close approximation. Acceptance: admin test creates/writes/renames/deletes a temp
file and finds every operation with the right drive-letter path, filtered to its own PID.

**M3 - Registry: DONE.** Kernel-Registry normalization, `KeyObject` table, HKLM/HKCU mapping, WOW64 observed,
value type/size. Acceptance: admin test creates `HKCU\Software\SpyglassTest\Run1`, sets values, deletes a value and
the key, all with `HKCU\...` paths. Value data is not available on this build (section 0).

**M4 - CLI: DONE.** Byte-budget queue (0 drops in the registry stress), process filter before decoding, `--children`,
`--path`, `--output`, pretty output with colors and `--all`, `--stats` with decode us/event and memory, closed-pipe exit 0.
Acceptance: `spyglass -p notepad.exe -o file --json | jq .` works end to end (verified literally, Windows PowerShell 5.1).

**M5 - Benchmark and README: DONE.** `bench/` driver, `docs/BENCHMARKS.md` (method, machine, commands, all numbers from retained
logs, what was not measured), README with the Procmon comparison (qualitative: Procmon is not installed here) and the limitations, a
demo-GIF placeholder (OBS or ScreenToGif), `--stats` startup stages, synthetic decode ceiling (442k/390k events/s release), CI release
build step. Findings and open items: section 0. RAM is reported as two numbers and the 15 MB target was NOT tuned to fit.

**M5.1 - Memory bounds: DONE with one open gate (see section 0 and BENCHMARKS section 11).** Investigate-first plan (instruments, then measurements, then fixes) done; see section 0 for what
changed, what was found and what is still open. **Gate status: flat soak MET (60 min); 64 MB budget burst NOT met (88-96 MB against 82.5); ~100-150 MB of non-heap private memory during a 2M events/s external burst is unexplained.**
`/code-review medium` was run and its six findings are fixed.

**M6 - Live TUI ("the reel view"): DONE (owner review pending).** Two crates. Everything that is not drawing code goes into a new crate,
`crates/tracer-view`, shared with the desktop GUI (M7):
- a bounded event store (byte budget, like the queue);
- live filters (process, ops, path substring, failures only);
- aggregates (top processes, top paths, events/s history);
- pause/scroll state;
- the color/kind/status styling decisions as data.

`crates/tracer-tui` (this milestone) is a thin ratatui renderer over it: a live stream with color per kind, a "top
processes / top paths" side panel, events/sec sparkline, pause/scroll, an inline filter box, and keyboard-first
controls. It must stay smooth at more than 10k events/sec. `tracer-tui` and `tracer-gui` (M7) both render at a fixed
rate (about 30 fps) from snapshots of `tracer-view` and never redraw once per event.

**M7 - Desktop GUI (`crates/tracer-gui`, binary `spyglass-gui`): after M6.** A normal Windows window for people who
do not use terminals: same engine, same honesty rules, a thin renderer over `tracer-view`; it should look good in
screen recordings (dark theme, clear colors).

*Step 0: framework spike, decided by numbers, not by opinion.*
- Build two throwaway prototypes, egui (eframe, glow backend) and slint. Each one is a virtualized table with
  1,000,000 synthetic rows plus a live feed at 10k events/s.
- Measure: idle RAM, RAM while streaming, CPU, cold start, release binary size, scroll smoothness.
- Check the licenses: Slint's royalty-free license has attribution terms, so state exactly what we would have to do.
  egui is MIT/Apache.
- Report a table, recommend one, and STOP for the owner's choice.
- Set the GUI's RAM target from the measured baseline, separately from the CLI's <15 MB target. Never tune a target
  to fit a result.

*MVP features.*
1. Live virtualized event table: time, process (pid), kind, op, path, result, detail. Same colors as pretty mode;
   failures in red, unresolved dimmed.
2. Filter bar: process name/PID (+ children), op checkboxes (proc/image/file/reg), path contains, "failures only",
   "show successful OpenKey" (off by default).
3. Start/Stop capture, Pause (keeps capturing, freezes the view), Clear.
4. Process picker: list of running processes (name, pid, path) to pick a target.
5. Details panel: the selected event as pretty JSON, with copy.
6. Side panel: top processes, top paths, events/s sparkline, drops/ETW lost, RAM.
7. Export the current filtered view or the full capture to JSONL (same schema as the CLI).
8. Status bar: session state, elevation, event counts, queue usage.

*Windows specifics and pitfalls.*
- Elevation (owner decision 2026-12-14): the manifest is **`asInvoker`**, not `requireAdministrator` (check the current way to
  embed a manifest, do not guess). The window opens instantly without admin; `--synthetic`, `--preload` and (later) opening a
  saved JSONL work unelevated. "Start capture" relaunches the GUI elevated (`ShellExecuteExW` with the `runas` verb) with a flag
  that auto-starts the capture. If UAC is declined, say so clearly in the window and stay usable.
- "Launch a program and trace it" is NOT in the MVP: an elevated GUI would start the child elevated, which changes its
  behaviour and is a security issue. It is in the backlog, to be launched non-elevated (e.g. via the shell's token)
  only if that can be done cleanly.
- Session lifecycle: closing the window, a crash or a panic must stop the ETW session, exactly like the CLI (same
  guards, panic hook, `logman query -ets` check in the acceptance).
- The UI thread never touches ETW or decoding; it only reads `tracer-view` snapshots.

*Acceptance (done when):*
- Tracing notepad.exe in the GUI shows its file and registry operations live, with the correct paths and statuses.
- 10 minutes at a normal desktop load: flat memory once warm, no UI stalls, 0 drops.
- At 50k events/s, scrolling and filtering stay responsive.
- Export matches the CLI's JSONL schema.
- No leaked session after a graceful close (window close button, taskbar "Close window") or a debug panic. A hard kill
  ("End task", `taskkill /f`) skips every `Drop` and leaves the session running until the next start of spyglass or
  spyglass-gui (stale-session recovery) or `spyglass --cleanup` (new command: stops `Spyglass-Trace` by name); document
  this in the README. No watchdog process (owner decision 2026-12-14).
- RAM and CPU are measured and reported in `docs/BENCHMARKS.md`.

*Speed targets (added 2026-12-14; SPEED is the top priority of M7; release build, every number measured and
written to `docs/BENCHMARKS.md`, none claimed otherwise):*
- **Idle:** about 0 % CPU when paused or when no events arrive. Repaint only on new data or input, capped at 60 fps
  (`request_repaint_after`); never repaint continuously.
- **Window visible fast:** the first frame never waits for the ETW session or the process snapshot; both start in a
  background thread and the UI shows a "starting..." state. Measure the time to the first frame and the time to the first event.
- **Frame time:** p99 under 8 ms at 10k events/s, and smooth at 50k events/s.
- **Filter change on 1M stored events applies in under 50 ms.** Filtering runs off the UI thread (in `tracer-view`)
  and the UI shows the result when it is ready.
- **No per-frame allocations in the table hot path:** only visible rows are formatted, and formatted cells are cached.
- **RAM:** measure idle and with 1M events stored; set the GUI's target from the measured baseline, separately from the
  CLI target (never tuned to fit a result).
- **Looks good in a screen recording:** dark theme, the same colors as the TUI.

*Backlog after M7:* launch-and-trace (non-elevated), saved filter presets, open a saved JSONL in the GUI, a
Kernel-Network column, an installer (winget/MSI).

**M8 - Behavior alerts (planned 2026-12-14; start ONLY after M7 is complete; the owner wants to see the plan and STOP before any code).**
Goal: flag behavior a normal program shouldn't do, in plain words. Suspicious does not mean malicious; the UI must say so
(wording like "unusual", never "malware"). Only events we already capture are used; each rule maps to a MITRE ATT&CK id.
*Detections:*
- Persistence: SetValue in Run/RunOnce (HKCU/HKLM, incl. WOW6432Node) T1547.001; file created in a Startup folder T1547.001; Winlogon Shell/Userinit T1547.004; IFEO Debugger / SilentProcessExit T1546.012; new service key or ImagePath change T1543.003; file in System32\Tasks T1053.005; AppInit_DLLs T1546.010; HKCU CLSID InprocServer32 (COM hijack) T1546.015.
- Credential access: a non-browser process reading browser credential/cookie stores (Chrome/Edge "Login Data", "Cookies", "Local State"; Firefox logins.json, key4.db) T1555.003; access to SAM/SECURITY/SYSTEM hive files T1003.002.
- Masquerading / execution: a system binary name (svchost.exe, lsass.exe, ...) running outside System32 T1036.005; an .exe/.dll created in Temp/Downloads/AppData and then started or loaded within a short window T1204.
- Defense evasion: writes (or ACCESS_DENIED attempts) to Windows Defender exclusion or policy keys T1562.001; a DLL loaded from a user-writable folder by a process in Program Files/System32 T1574.002.
- Impact: ransomware-like rate (many writes/renames in user document folders, extension changes) within a short window T1486; mass deletes.
- Suspicious process chains: Office apps or browsers spawning cmd/powershell/wscript/mshta T1059.
- Self-protection: our own ETW session stopped or altered externally -> high-severity alert (the ETW-blinding attack, Black Hat EU 2021).
*Design:*
- Rules are data (TOML in a `rules/` folder, user-editable), evaluated in `tracer-engine` on normalized events, with small time windows/counters for rate rules. Sigma compatibility is backlog.
- Severity (info/low/medium/high) is adjusted by the Authenticode signer of the acting process (WinVerifyTrust incl. catalog signatures, cached per image path): Microsoft or a trusted vendor lowers it, unsigned raises it. Per-user allowlist (process + rule).
- An alert = rule id, ATT&CK id, severity, plain-language "what happened and why it matters", process + signer, links to the evidence events.
- GUI: alert badge in the toolbar, an Alerts view, red markers on the thermal strip at alert times, evidence rows highlighted in the table, explanation in the details drawer. CLI: `--alerts` (alert JSONL lines with `"kind":"alert"`) and `--alerts-only`.
- Performance: rule evaluation cost measured (us/event) and must not cause drops at the stress gate.
*Testing rules (strict):*
- NEVER modify Windows Defender or any security setting, and never read the owner's real browser profiles or credential files. Credential rules are tested with fake profile folders under %TEMP% (rule roots configurable for tests). Defender/SAM rules are tested with synthetic events only.
- Live tests only with harmless actions under `HKCU\Software\SpyglassTest` or %TEMP% (e.g. a Run value named SpyglassTest, created and removed; a renamed copy of a harmless exe run from %TEMP% with an immediate exit). Clean everything up.
- False-positive check: a 10-minute normal desktop session plus installing/updating a common app. Report every alert raised and tune the rules with the numbers.
*Acceptance:* every rule has a synthetic-event test (positive and negative); live tests for the harmless Run-value and renamed-exe cases; 0 drops at the stress gate with rules on; the false-positive report; `/code-review` (touches the pipeline).

**Post-MVP backlog (priority order):**
1. **Registry key rundown** (top priority): name keys that were opened before the trace started, so opens
   relative to them stop being `unresolved`.
2. File rundown (files opened before tracing).
3. Opt-in "read the current value after SetValue" mode for registry data, clearly labeled as racy (the value may
   change between the event and the read).
4. Kernel-Network.
5. Filter expression language.
6. Stack traces via `ENABLE_TRACE_PARAMETERS` + stack extended data.
7. Parquet sink; reusing `etw-core` for the DPC/ISR latency analyzer. (The GUI is milestone M7.)

## 8. Skills to use (if the `rust-cli-skills` plugin is available)

Load the matching skill **before** starting the work it covers. If the skills
aren't available in this session, say so once and continue without them.

| When | Skill |
|---|---|
| Workspace, Cargo features, toolchain, linker/MSVC errors (M0) | `rust-build` |
| Splitting crates or modules, deciding what goes in `etw-core` vs `tracer-engine` | `rust-design` |
| Consumer thread, bounded channel, drop counting, shutdown/cancellation (M0, M1, M4) | `rust-concurrency` |
| Error types, exit codes (elevation = 2), cleanup on failure | `rust-errors` |
| TDH decoder, record parsing, JSONL sink, byte fidelity of UTF-16 strings (M1–M4) | `rust-io` |
| clap flags, TTY vs pipe output, pretty vs JSON, `--stats` (M4) | `rust-cli-interface` |
| Unit tests, fixtures, property tests for the decoder and the filter | `rust-testing` |
| Exit status, Ctrl+C, real pipes, the `#[ignore]` admin integration tests | `rust-cli-testing` |
| Hangs, leaked sessions, wrong output, any defect whose cause is unclear | `rust-debugging` |
| Benchmarks, cold start, events/sec (M5) | `rust-performance` |
| RAM target (<15 MB), allocation churn in the hot path (M5) | `rust-memory` |
| Release binaries, installer or winget, GitHub Releases | `rust-distribution` |

### Other installed tooling

**ECC (Everything Claude Code), if installed:**
- **This file wins** over ECC rules whenever they conflict: milestones, the
  "no ETW crate" rule, the dependency policy, and the stop-after-each-milestone
  workflow.
- Use ECC's planner/architect only together with plan mode for a milestone. Do
  not let them re-plan the whole project.
- Use ECC's build-error resolver for MSVC/linker/windows-rs feature errors.
- Use ECC's security reviewer on every change to `etw-core` (unsafe, FFI,
  buffer lengths, lifetimes).
- Do not run two reviewers on the same diff. The end-of-milestone review is
  `/code-review` (the code-review plugin), unless the user says otherwise.

**Final check at the end of each milestone:** fmt, clippy and tests are green,
the milestone's acceptance criteria are demonstrated, then run `/code-review`.

## 9. Known pitfalls checklist

- [ ] The callback is too slow → dropped events. Keep it copy-and-push only.
- [ ] Leaked sessions after a crash → stop by name on startup and in the panic
      hook.
- [ ] Our own output creates a feedback loop → self-PID exclusion.
- [ ] PID reuse → key by sequence number or start time.
- [ ] Pointer size per event header flag → don't assume 8 bytes.
- [ ] Unresolved FileObjects for files opened before tracing → mark them, don't
      guess.
- [ ] `FILEIO` keyword floods → off by default.
- [ ] Wrong IDs or keywords from memory → verify against the manifest and record
      them in ETW-NOTES.md.
- [ ] Clock: FILETIME → UTC RFC 3339 with microseconds.
- [ ] ETW delivers events out of order across per-CPU buffers -> tombstones, never trust an older End, do not assume
      `ts`-ordered output.
- [ ] Irp addresses are reused constantly -> an Irp is only a short-lived correlation key.
- [ ] TDH size race -> retry loop; negative-cache only NOT_FOUND.
- [ ] Registry `KeyName`/`BaseName` are empty and value data is not captured on this build -> do not build features
      on them; check `docs/ETW-NOTES.md` before relying on a field.
- [ ] A relative registry open whose base was opened before the trace is unresolvable -> report it unresolved.
- [ ] Decode thread slower than ETW under registry/file load -> channel drops; measure with `--stats` and filter early.
