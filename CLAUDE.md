# CLAUDE.md — Spyglass: a driverless ETW system tracer for Windows, in Rust

> "Spyglass" is only a working name; renaming it later is cheap. This file is the
> project brief for Claude Code, so read all of it before writing any code.

## Where to find things

- `docs/ETW-NOTES.md`: provider GUIDs, event IDs, keywords, ETW quirks. Read it before touching `etw-core` or the normalizers.
- `docs/BENCHMARKS.md`: all measurements and the latest morning/acceptance reports. Read only the section you need.
- `docs/ARCHITECTURE.md`: crates and data flow. Read it before structural changes.
- `docs/PROJECT-STATE.md`: full status history, decisions and where reality differed from the plan (read when you need the "why" of a past choice).
- `README.md`: user-facing docs. Update it when behavior or flags change.

## 0. Current state (read this first)

**M9 (backlog batch, section 7) is DONE (elevated gates passed 2026-12-22, BENCHMARKS 33). Open: the owner's manual checks listed in M8.**

M0-M7 are done and committed; **M7.1 is DONE (BENCHMARKS section 26); M8 (section 7) is DONE except the owner's elevated gates and manual checks: see its status line.** Stack: Rust 1.98.1, `windows` 0.101.0, no ETW crate; GUI is egui (eframe, glow).
Known limits: the CLI idle RAM target (<15 MB) is not met on this machine (two numbers reported in BENCHMARKS); the 64 MB burst memory gate is not met and the ~100-150 MB non-heap burst memory is a KNOWN LIMITATION, no longer chased.
Hard rules that bite: never enable Kernel-File FILEIO without the event-id filter; output is not ordered by `ts`; registry value data and `KeyName` are empty on this Windows build; PowerShell corrupts non-ASCII when piping; raw bench JSONL must never be committed.
Full history, numbers and per-milestone details: `docs/PROJECT-STATE.md`.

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
│   │            handles.rs (names of already-open keys/files) record.rs (OwnedEvent) tdh.rs (schema cache + decoder) time.rs (FILETIME -> RFC 3339)
│   │            provider.rs (GUIDs, keywords, id filters) winutil.rs (snapshot, NT->DOS paths)
│   ├── tracer-engine/         # normalization, correlation, filtering (no FFI)
│   │   ├── src/ model.rs filter.rs pipeline.rs (Worker, run)
│   │   │        state/{capped,process,file,registry,net,modules}.rs   # bounded tables, tombstones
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
  The M9 rundown names what a selected process already had open; bases opened by others stay unresolved.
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
      --filter <EXPR>        show only matching events: p: path: op: k: !fail, a|b, -term (README)
      --stacks               detail.stack on file/registry events (JSON only; reads and writes usually have none)
  -d, --duration <SECS>      stop automatically
      --alerts, --alerts-only  behavior alerts as {"kind":"alert"} lines (alone with --alerts-only)
      --stats                counters at exit: ETW lost, queue peak, decode us/event, tables, memory
      --rundown              name already-open keys/files without --proc too (with --proc it always runs)
      --cleanup              stop leftover Spyglass-Trace-<pid> sessions of dead processes, report, exit 0 (also when none)
      --tui                  live terminal view (needs a TTY; conflicts with --json/--raw/--output), see README
  hidden: --tui-store <MB>, --debug-stall <SECS>, --debug-panic, --file-filter <full|no-status|none>, --channel-capacity <MB>, --stop-file <FILE>, --reg-data
```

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

**M6 - Live TUI ("the reel view"): DONE (owner approved the TUI after review, 2026-12-14).** Two crates. Everything that is not drawing code goes into a new crate,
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

**M7.1 - Usability (added 2026-12-16; runs BEFORE M8; commit after each step, screenshots from our own build folder, never touch the owner's windows).**
Keeps every M7 speed target (idle 0 % CPU, frame p99 < 8 ms, no per-frame allocations in the table hot path); anything slow (hashing, signer checks, process info) runs off the UI thread. Full brief is in the owner's message of that date; summary:
1. *Responsive layout:* each toolbar row measures its content and moves overflowing controls into a "More" menu in a fixed priority order; never overlap or clip; path box shrinks to a minimum then wraps/overflows; minimum window size; layout test fails if two interactive rects intersect (widths 800-1920, DPI 100-200 %); screenshots at 800 and 1920.
2. *Simple / Advanced modes* (toolbar toggle, remembered; Simple default): Simple columns Time | Program | What happened | Where | Result with plain words (Write -> "Wrote to file" ... Load -> "Loaded library (DLL)"), plain results (OBJECT_NAME_NOT_FOUND -> "Not found", ACCESS_DENIED -> "Access denied", SHARING_VIOLATION -> "In use by another program", others raw), kind toggles + search + "Only problems", paging I/O/unresolved/successful key opens hidden, status bar "Recording - N events". Advanced = everything. Tooltips show plain words AND raw name.
3. *Context menus* (Procmon parity + extras): row menu (multi-select) with Include/Exclude/Highlight submenus (program, PID, operation, path, folder/key subtree, result), Only problems for this program, hide before/after this event, bookmarks (F3 / Shift+F3), Jump to (Show in Explorer; NO "open file"; Open key in Regedit via LastKey; File properties; program's folder), Program (details with cached WinVerifyTrust signer, watch, watch with children, stop), Copy, Search online, Check hash on VirusTotal (SHA-256 computed locally, ONLY the hash is sent, one-time confirmation), Show details. SECURITY: never start URLs/programs elevated (launch through the non-elevated shell, document how verified; otherwise show URL with a Copy button). Also column-header, thermal-strip and target-chip menus. Every filter is a removable chip + Clear all + Ctrl+Z undo; no hidden filter state.
4. *Shortcuts* (shown in menus/tooltips; none fire while typing): Ctrl+E capture, Space pause, Ctrl+F search, Ctrl+L filters, Ctrl+Z undo filter, Ctrl+B / F3 / Shift+F3 bookmarks, Ctrl+C copy, End latest, Enter details, Esc, Ctrl+X clear.
5. *First-run tour* (4 steps, skippable, Help menu) and empty states (no target: "Choose a program to watch" + Pick a window / Choose from list / Type a name / watch all; "Waiting for <program> to do something..."; plain-language errors with the fix).
6. *Settings* in `%APPDATA%\Spyglass\settings.toml` (mode, columns/widths, strip mode, store budget, tour done); captured data NEVER stored; corrupt/missing file = defaults.
*Finish:* fmt, clippy, tests x3, re-measure idle CPU and frame p99 (note remote session), /code-review, report with screenshots (Simple, Advanced, right-click menu, 800 px, tour), list of what to click, STOP; M8 waits for the owner.

**M8 - Fixes + Network + Privacy + Behavior alerts + Features for everyday users (scope set 2026-12-16; the owner said: implement in this order WITHOUT waiting between steps; commit after each step and keep THIS status current; if a step fails its gates and cannot be fixed, stop there and report; follow Token efficiency).**
*M8 status (update after every step):* **STEPS 0-4 DONE, STEP 5 PARTLY DONE (non-elevated gates PASS; elevated gates and owner checks listed below). M8 IS DONE EXCEPT THE OWNER ITEMS. Owner confirmed the glass look on the real window (2026-12-22). Same day, with the owner's approval, three desktop-capture screenshots were purged from local history (commits from `074d09d` on have new hashes). Private backup done by the owner on 2026-12-28: `origin` = github.com/reidugxd/spyglass (PRIVATE, verified). `git push` stays denied to the agent; the owner pushes new commits.**
Step 0 facts: picker rows never got the click (fixed + test); URLs/Explorer launch through the unelevated desktop shell (`--selftest-launch` from an elevated shell: helper Medium); columns draggable, saved; etw-core flake = heap-swinging test vs two-read `vm_summary` (serialized, cause by analysis).
Step 1 facts: providers Kernel-Network + DNS-Client in `etw-core/provider.rs` (ETW-NOTES "M8 network"), `OpKind::Net` (GUI default on, CLI opt-in `-o net`), `tracer-engine/normalize/network.rs` + `state/net.rs` (per-connection per-second buckets, IP->domain), `tracer-geo` crate (bundled DB-IP Lite country + ASN, gz in `data/`, CC BY 4.0, attribution in About/README), `tracer-engine/alerts.rs` (AlertEngine: first-internet-connection rule), `tracer-view/insights.rs` (Internet view data, bytes written per program, alerts), GUI `app/panels.rs` (Internet, Alerts, Settings "forget known programs", About), known programs in `%APPDATA%\Spyglass\known-programs.txt`, 14 new Phosphor icons in the font subset. One stress run: 0 drops, 0 ETW lost at 13.9k events/s (BENCHMARKS 27); the formal gate is in step 5.
**TODO (not started):**
- [ ] OWNER manual checks (cannot be done by the agent): the Internet and Alerts views on screen; a real URL launch and Explorer launch from the elevated window; the process picker during a capture and in a non-elevated window.
- [x] DECIDED: the DB-IP data (~9.5 MB) stays embedded in the binary.
- [x] STEP 1 leftovers DONE: Simple-mode network sentences already plain ("Connected to the internet", "Sent data"); strip counts network events automatically (heat records every event); Internet view screenshot `docs/screens/m8-internet.png` (`spyglass-gui --demo --open internet --screenshot FILE`; demo now carries made-up network events). `/code-review` is part of step 5.
- [x] STEP 2 DONE: `etw-core/regread.rs` (read-only registry), `tracer-engine/consent.rs` (parse + tracker + history, 6 tests), `Insights` consent API (+1 test), GUI toolbar indicator "Microphone in use: X", 8 s toast, "Camera, microphone and location" window (Help menu; `--demo --open privacy`), screenshot `docs/screens/m8-privacy.png`. Limit: live detection needs events not filtered to the app's PID (ETW-NOTES). Live check with a real camera app is an OWNER check.
- [x] STEP 3 DONE (not elevated, so live tests are written but NOT RUN): `tracer-engine/rules.rs` + `rules/default.toml` (16 declarative rules incl. persistence, credential stores, SAM, masquerade, Defender, shell chain, DLL from user folder), `alerts.rs` (stateful: ransomware rate, mass delete, dropped-then-run, credential-read-then-internet (high), unsigned-from-Temp-connecting (medium), ETW self-protection via `external_stop`, first internet use), signer adjustment (`Signer`, GUI `SignerCache`, Microsoft lowers, unsigned raises), allowlist (`alert-allowlist.txt`), user rules (`%APPDATA%\Spyglass\rules\*.toml`), CLI `--alerts`/`--alerts-only`, GUI Alerts window (ATT&CK id, evidence path, Allow button), session-watch thread. 17 alert tests (positive+negative per rule), cost 0.81 us/event (BENCHMARKS 28), screenshot `docs/screens/m8-alerts.png`. Done later (2026-12-21): red alert markers on the thermal strip and a "Show in the table" button per alert (scrolls to the moment and marks it on the strip); evidence rows are not individually highlighted. OWNER (elevated): `cargo test -p tracer-engine --test live_alerts -- --ignored --nocapture --test-threads=1` (Run value + renamed svchost in %TEMP%).
- [x] **STEP 3.5 Glass UI DONE (2026-12-21), REVISED the same day after the owner's feedback (frosted cards, Frosted glass Off/Mica/Acrylic/Strong default Strong, real-pixel readability rig, centered empty state, camera indicator only for LIVE use, Pause/Clear/Export disabled when they cannot act; BENCHMARKS 32, THEME.md), details in `docs/THEME.md`, numbers in BENCHMARKS 31.** Spike: Mica and Acrylic both work with eframe+glow (transparent viewport + DWM backdrop, read back from DWM), no measurable cost in our process, default Mica, GPU/DWM cost not measured. Tokens in `theme.rs` (L1 84 % / L2 90 % / table backing 96 % navy, rim + sheen + shadow, radii 12/10/8/pill, 150 ms input-driven motion), AA tested against pure white and black backdrops (glass text colours `dim()`/`alarm()`), Tools > Glass Auto/On/Off (Auto follows Windows transparency effects and battery saver; unsupported builds fall back to solid silently), `--backdrop`, `--faux-bg`, `--open details`. Step 4 windows restyled with the same frames. RustyFiles reference: its window was viewed once (owner allowed it; the screenshot stayed in the scratch folder, not committed) and only general principles were taken.
  - **A. Spike first (decide by numbers):** prove a real Windows 11 system backdrop works with eframe + glow here: transparent viewport (`with_transparent`) + `DwmSetWindowAttribute` `DWMWA_SYSTEMBACKDROP_TYPE`, both Mica (MAINWINDOW) and Acrylic (TRANSIENTWINDOW), plus `DWMWA_USE_IMMERSIVE_DARK_MODE` for the title bar. FFI in etw-core's Windows helpers or a small clearly marked module, with `// SAFETY:`. Measure none / Mica / Acrylic: idle CPU (must stay ~0 %), frame p99 at 10k and 50k events/s, first frame, GPU/DWM cost if readable. Recommend the default from the numbers; if the backdrop is not reliable, fall back to in-app "faux glass" (translucency over our own vivid layers) and say so.
  - **B. Tokens (theme.rs, data only; keep existing tests):** materials L0 = system backdrop (solid #0A1020 when off), L1 panels = navy tint (#111A2E at ~70-85 % alpha), L2 floating layers (menus, drawer, toasts, dialogs) = higher opacity + soft shadow; every glass surface gets a 1 px top highlight (white ~8-12 %) and a subtle darker 1 px bottom edge. Radii hierarchy: window content 12, panels 10, buttons 8, chips/segmented controls fully rounded. Pill/segmented buttons and toggles with translucent fill, gentle hover/pressed, a clear keyboard focus ring. The table stays crisp (near-opaque surface behind rows, translucency only around); the thermal strip stays vivid (the "light" behind the glass). Keep the fonts (Atkinson Hyperlegible Next + Iosevka), no Apple fonts. Motion: short transitions (120-180 ms) only in response to input (hover, drawer/menu open/close); NO idle or looping animation (idle stays 0 % CPU); respect Windows "show animations" off.
  - **C. Readability and fallbacks (tests):** WCAG AA for every text/surface pair computed against the WORST backdrop (pure white and pure black behind the tint); raise tint opacity until it passes. Respect Windows "Transparency effects" off (`HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency`, read-only) and battery saver: fall back to the solid navy theme. Settings toggle Glass: Auto / On / Off (Auto follows Windows). Windows 10 or an unsupported build: solid theme, no errors. Privacy mode, 100-200 % DPI and the responsive layout (overlap test) must still pass.
  - **D. Verify and document:** `--demo` screenshots over three wallpapers (dark, bright, busy photo), Simple and Advanced, plus an open menu and the drawer; re-run the perf gates (idle 0 %, frame p99 < 8 ms at 10k/50k, first frame; note whether a remote session was active); update theme docs and this file; commit.
- [x] STEP 4 DONE (with limits, see below): `tracer-view/privacy.rs` (global switch: user name -> %USERPROFILE%, computer name, SIDs, private IPs; 6 tests; applied in table cells, details, copy, feed, report; Ctrl+Shift+P; badge), `tracer-view/digest.rs` (Feed with collapsing, Digest -> Report with "Worth a look" + reasons and no verdicts; 5 tests), GUI `app/everyday.rs`: Tools menu, Activity feed window, "Who is writing to my disk" (bars from `Insights::written`), "Check an app" wizard (pick app, 30/60/120 s, start/stop capture, report card), Report export JSONL (names hidden by default) and PNG (crop of the report window, portrait 540x960 pt / landscape 960x540 pt), zoom Ctrl+= / Ctrl+- / Ctrl+0 (saved), toasts (alerts above Info, camera/mic; max 3; setting). Screenshots `docs/screens/m8-{feed,disk,report,privacy-mode,alerts,privacy,internet}.png`. LIMITS (honest): (a) report PNG is the window's own pixels: exactly 1080x1920 / 1920x1080 only at 200 % display scaling, not forced; (b) toasts: in-app while the window draws; while it is MINIMIZED a watcher thread (`notify.rs`, `Shell_NotifyIconW` balloon) sends alerts and camera/mic notices to Windows (rate limit 8 s; written and compiled but its on-screen result was not seen by the agent); (c) the feed is its own window, not a replacement of the table in Simple mode; (d) the wizard's elevated relaunch loses the wizard state (the user presses Start again); (e) not exercised live (not elevated): owner should run a real check of an app.
- [x] STEP 5 DONE (BENCHMARKS 28-30): non-elevated gates PASS (idle 0.00 %, frame p99 1.84 / 2.78 ms at 10k / 50k); elevated gates run on 2026-12-20: live suites pass, registry stress 0 drops, alerts-on all-ops run 0 drops in 2 of 3 runs (one 1.5 % burst drop at the 32 MB queue cap), 10-minute false-positive run tuned (rate rule counts distinct files, Defender/indexer excluded from credential rules, scheduled-task rule low). `/code-review` findings fixed. Still the owner's: the click-through list, a real "Check an app" run, an app-update false-positive run.
- **STEP 0 Fixes from the owner's click-through.** 0.1 "Choose from list" (process picker) does not work: reproduce first (list loads off the UI thread? search filters? click adds a target? before and during a capture, elevated and not), fix the root cause, add a test that drives the selection. 0.2 No Copy-only dialogs in normal use: verify whether `explorer /select` from an elevated process hands off to the non-elevated shell; URLs launch de-elevated via `IShellDispatch2::ShellExecute` through the desktop shell window; Regedit elevated is OK; file properties in-process; VERIFY by launching a harmless helper the same way from an elevated GUI and checking its token integrity (must be Medium); keep the Copy dialog only as a fallback. 0.3 Resizable columns (drag, double-click auto-fit, stored in settings.toml), table hot path stays allocation-free. 0.4 Fix the flaky `etw-core` test `the_address_space_summary_accounts_for_this_process` at its root cause (no retry).
- **STEP 1 Network visibility (metadata only, never packet contents).** Providers (verify GUIDs/IDs/fields on this machine, record in ETW-NOTES): Microsoft-Windows-Kernel-Network (TCP/UDP connect, accept, send, receive: PID, local/remote IP:port, sizes) and Microsoft-Windows-DNS-Client `{1C95126E-7EEA-49A9-A3FE-A378B03DDB4D}` event 3008 (QueryName, results, PID) -> per-process IP->domain map. Offline geo: bundle DB-IP "IP to Country Lite" (+ ASN Lite if size is reasonable) as MMDB, CC BY 4.0, attribution "IP Geolocation by DB-IP" (https://db-ip.com) in About and README; NO online lookups of IPs, ever; label "country where this IP is registered" (CDNs blur it). Events: kind `network`, ops Connect/Accept/Send/Recv (send/recv aggregated per connection per second), detail remote ip, port, domain, country, asn/org, bytes. GUI: network icon+color; per-program "Internet" view (domains/IPs, country, bytes up/down, first seen); strip counts network events. Alert "first time this program connected to the internet" (persistent known-programs list in %APPDATA%\Spyglass, clearable in settings). Measure cost; stress gate stays at 0 drops.
- **STEP 2 Camera/microphone/location watcher.** Live: registry SetValue on `HK(CU|U\<sid>)\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{webcam,microphone,location}\...\LastUsedTimeStart/Stop` = "<app> started/stopped using the camera/microphone/location" (app path in the subkey name, NonPackaged uses `#` for `\`). At startup read the history READ-ONLY (never modify these keys), show "recent use". GUI: toolbar privacy indicator ("Camera in use: Zoom") + toast; labelled as Windows' own record. Tests: synthetic events only, never touch the owner's real ConsentStore values.
- **STEP 3 Behavior alerts** = the plan below (persistence, credential stores, masquerading, defense evasion, ransomware-like rates, suspicious chains, ETW self-protection, signer-adjusted severity, allowlist, TOML rules) PLUS network-aware rules: a program that reads browser credential/cookie stores and then connects to the internet within a short window (high); an unsigned program from Temp/Downloads making outbound connections (medium). Strict testing rules below stay (never touch Defender/security settings, never read real browser profiles or credential files, synthetic events and %TEMP% fakes, clean up).
- **STEP 4 Everyday-user features (Simple mode first).** 4.1 "Check an app" wizard (big button in Simple mode): pick app (crosshair/list/name), watch 30/60/120 s while the user starts the app, then a plain-words Report card (files read/written counts + top folders, registry settings changed, programs started, DLLs from unusual places, internet domains/countries/MB, camera/mic use, startup changes, alerts with explanations); NO safe/unsafe verdicts, only "Worth a look" items with reasons; export PNG (1080x1920 portrait and 1920x1080 landscape) and JSONL. 4.2 Privacy mode (toggle + Ctrl+Shift+P): user name in paths -> %USERPROFILE%, hide computer name and SIDs, mask local/private IPs; applies to table, details, reports, PNG export, copy actions; small "Privacy mode" badge; on by default in the report export. 4.3 Activity feed (Simple alternative to the table): plain sentences, repeats collapsed, newest first, same icons/colors, click shows raw events. 4.4 "Who's writing to my disk": MB written per program per session from Write sizes, sortable with bars. 4.5 Presentation zoom Ctrl+= / Ctrl+- / Ctrl+0, remembered. 4.6 Toast notifications when minimized (alerts, camera/mic use, first internet connection), throttled, configurable, off for info.
- **STEP 5 Performance, acceptance, review.** Re-run idle CPU 0 %, frame p99 < 8 ms at 10k and 50k events/s, stress gate 0 drops (network + alerts on), filter change on 1M events < 50 ms (note remote-session state); false-positive check (10-minute desktop session + updating a common app; report every alert and network alert, tune with the numbers); screenshots from our own build (Simple + activity feed, portrait report PNG, Internet view, an alert, privacy mode); /code-review; final report (commits, PASS/FAIL per step with numbers, what to click, backlog); STOP.

*Original M8 alert plan (Step 3 detail):*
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

**M9 - Backlog batch (owner asked on 2026-12-22 for all of it; one commit per item; keep the status here).**
Gate for items touching `etw-core` or the pipeline: live `--ignored` test + 0-drop stress gate + `/code-review`, all needing an elevated terminal. Until they ran, say "written, not run live", never "done".
- [x] 1. "Check an app" keeps its app and duration across the elevated relaunch.
- [x] 2. Rows that raised an alert are marked in the table.
- [x] 3. Filter expression (`--filter`, GUI search): one parser, no dependency, bad expression fails before the session.
- [x] 4. Registry and file rundown (`etw-core/handles.rs`, `State::seed_open_objects`, `tracer-capture`): live test and stress passed, `KeyObject`/`FileObject` = handle object address. ON when a process is selected; off otherwise (+362 ms and a hung name query in 4 of 5 starts), hidden `--rundown` forces it. Limit: targets added during a capture are not seeded. OWNER: try it in the GUI with a chosen program.
- [x] 5. Stack traces (`--stacks`, CLI only; file + reg events; `state/modules.rs` names frames): live test and stress passed (queue budget at least 128 MB with stacks). LIMIT: Read/Write (and some SetValue) carry no user stack; joining the separate half is backlog (ETW-NOTES "Stack traces").
- [x] 6. Installer: `installer/package.ps1` builds the zip (+ `install.ps1`), the Inno Setup 6 wizard `dist/spyglass-<ver>-setup-x64.exe` (`installer/spyglass.iss`, assets in `installer/assets/`: icon, wizard images; dark "polar" style; optional PATH task removed on uninstall; uninstall runs `spyglass --cleanup`; post-install launch de-elevated) and `SHA256SUMS.txt`. Tested 2026-12-28: silent install into a scratch folder + uninstall, PATH restored byte-for-byte. No MSI, no winget, binaries unsigned. The exe itself has no embedded icon yet (shortcuts use `spyglass.ico`).

**Post-MVP backlog (priority order):** (rundown, filter language and stack traces were done in M9; Kernel-Network in M8)
1. Join the Read/Write user stacks to their events by match id (ETW-NOTES "Stack traces").
2. Seed the rundown for programs added during a capture.
3. Opt-in "read the current value after SetValue" mode for registry data, clearly labeled as racy (the value may
   change between the event and the read).
4. Parquet sink; reusing `etw-core` for the DPC/ISR latency analyzer.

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
