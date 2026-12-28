<div align="center">

# Spyglass

**See what any Windows program does, live: files, registry, processes, DLLs and network. No kernel driver.**

A driverless Process Monitor alternative for Windows, written in Rust. A scriptable CLI that streams JSONL, a live terminal view and a desktop window, all built on ETW (Event Tracing for Windows).

[![CI](https://github.com/reidugxd/spyglass/actions/workflows/ci.yml/badge.svg)](https://github.com/reidugxd/spyglass/actions/workflows/ci.yml)
![Platform: Windows](https://img.shields.io/badge/platform-Windows-0078D4)
![Language: Rust](https://img.shields.io/badge/language-Rust-B7410E)
![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)

<img src="docs/images/hero.png" alt="The Spyglass window tracing two programs: a heat strip of activity per program over the last minute, then a live table of file, registry, process and DLL events with their results" width="900">

<sub>Demo data. The user name in every path is "someone".</sub>

</div>

## Why Spyglass

- **No driver.** It uses ETW real-time sessions that Windows already has. There is nothing to install in the kernel and nothing to sign, so it cannot break HVCI. It runs its own private session, not the shared NT Kernel Logger that other tools compete for.
- **Filtered at the source.** Providers, keywords and event IDs are set in the ETW session, and other processes are dropped before decoding. You pay only for what you watch.
- **Built for scripts.** One JSON object per line, so it pipes into `jq`, CI logs or a file for long hunts. Exit codes are documented.
- **Honest output.** Failed operations are shown with their NTSTATUS. A path that cannot be known is marked `unresolved`, never guessed.
- **Fast, and measured.** A full CLI run starts and stops in about 92 ms (median of 30 runs). The registry stress test had 0 dropped events at about 60k events/s. The window idles at 0 % CPU, and its 99th-percentile frame CPU time is 5 ms at 50k events/s with the default glass look (the target is 8 ms). Method and raw numbers are in [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md).
- **Readable for non-experts.** Simple mode uses plain sentences ("Wrote to file", "Not found"). It also has behavior alerts mapped to MITRE ATT&CK, a per-program Internet view, and a camera and microphone watcher. A "Check an app" report lists what is worth a look, without safe or unsafe verdicts.

Observation only: ETW cannot block anything, and Spyglass does not pretend it can.

## What people use it for

- What did this installer change? `spyglass -p setup.exe --children --output install.jsonl`
- Why does this app fail to start? `spyglass -p app.exe --filter "!fail"` shows every failed open, with its status.
- Which program keeps writing to my disk, and which servers does it talk to?
- Malware triage and threat hunting in a VM: process trees, Run keys, Defender exclusions, DLLs loaded from user folders.
- Teaching Windows internals: watch what a program really does, live.

## Gallery

| Simple mode | Internet, per program |
|---|---|
| <img src="docs/images/simple.png" alt="Simple mode: plain sentences such as Wrote to file and Loaded library, with Not found results" width="440"> | <img src="docs/images/internet.png" alt="Internet window: domain, country, network owner, bytes sent and received per program" width="440"> |
| **Behavior alerts (MITRE ATT&CK)** | **"Check an app" report** |
| <img src="docs/images/alerts.png" alt="Alerts window: a high alert for a Defender exclusion change, a medium one for a new Run key, a low one for a first internet connection" width="440"> | <img src="docs/images/report.png" alt="Report card: Worth a look items, files read and written by folder, settings changed, programs started" width="440"> |

Terminal output (`--json`):

```json
{"ts":"2026-12-13T11:31:02.123456Z","pid":1234,"tid":5678,"proc":"Discord.exe","kind":"file","op":"Write","path":"C:\\Users\\x\\AppData\\Roaming\\discord\\Local State","detail":{"offset":0,"size":4096},"unresolved":false}
```

Download the setup wizard from [Releases](https://github.com/reidugxd/spyglass/releases) (what changed: [`CHANGELOG.md`](CHANGELOG.md)). Full docs for every flag, the window and the terminal view follow below. The project brief and design notes are in [`CLAUDE.md`](CLAUDE.md) and [`docs/`](docs/).

## Quick start

```powershell
cargo build --release
# from an ELEVATED (Administrator) terminal - kernel ETW providers need it:
.\target\release\spyglass.exe -p notepad.exe -o file --json | jq .      # JSONL (default when stdout is not a terminal)
.\target\release\spyglass.exe -p cmd.exe --children -o proc,file        # also the child processes
.\target\release\spyglass.exe -o file --path discord                    # only events whose path contains "discord"
.\target\release\spyglass.exe --filter "op:write|delete path:appdata -p:chrome"   # see "Filter expressions"
.\target\release\spyglass.exe -o reg,file --output trace.jsonl -d 60    # JSONL to a file for 60 s
.\target\release\spyglass.exe --stats -d 10                             # counters at exit (events/s, drops, decode us/event, memory)
.\target\release\spyglass.exe --alerts-only --json -o proc,image,file,reg,net   # behavior alerts only, as {"kind":"alert"} JSONL
```

- On a terminal the output is aligned and colored by kind; failures show their status name. Successful `OpenKey` events are hidden there
  (they are most of the registry traffic): `--all` shows them. JSON output is always complete.
- `-p` (a name, case-insensitive, or a PID) is applied BEFORE decoding: events of other, known processes cost almost nothing.
- A provider is enabled in the ETW session only if its op is listed in `-o` (`proc,image,file,reg`; Kernel-Process is always on because its
  Start events name the process of every other event).
- Exit codes: 0 ok, 1 error (also when the session is stopped by someone else, or an output write fails), 2 not elevated, 101 panic.
  Closing stdout (`| head`, `jq` exits) is a normal stop.
- The ETW session (`Spyglass-Trace-<pid>`) is always stopped on exit, Ctrl+C, console close and panic. `logman query -ets` shows nothing afterwards.

## Install

**Setup wizard (recommended):** download `spyglass-<version>-setup-x64.exe` from [Releases](https://github.com/reidugxd/spyglass/releases) and run it. It installs both programs to `C:\Program Files\Spyglass`, adds a Start menu entry and, if you leave the box ticked, puts `spyglass` on PATH for every terminal. Uninstall it from Settings > Apps; that also stops a capture session left behind by a killed spyglass. Your settings in `%APPDATA%\Spyglass` stay. Silent install: `setup.exe /VERYSILENT /TASKS=addtopath`.

**Portable zip:** `spyglass-<version>-x64.zip` holds the same two programs and `install.ps1` (in an Administrator PowerShell: `powershell -ExecutionPolicy Bypass -File .\install.ps1`, `-Uninstall` to remove). Check either download against `SHA256SUMS.txt`.

The binaries are not code-signed, so SmartScreen may warn about a downloaded copy ("More info" > "Run anyway"). Build both yourself with `installer\package.ps1` (the setup needs Inno Setup 6: `winget install JRSoftware.InnoSetup`). There is no winget package yet.

## Call stacks

`--stacks` (JSON output only) adds `detail.stack` to file and registry events: the user-mode frames, innermost first, as `module.dll+0x1234`, or a bare address when no loaded module holds it. No symbol files are read or downloaded, so there are no function names. Kernel frames are left out. **Reads and writes usually have no stack** (Windows delivers their user frames separately, and Spyglass does not join them yet), and neither do some `SetValue` events; opens, creates, deletes and renames do. It costs much more per event (about 10-15 us of decoding against 3-5), so leave it off unless you need it.

## Filter expressions

`--filter` on the command line and the search box of the window and of `--tui` take the same language. Terms are separated by spaces and all must match (several `p:` terms are alternatives).

| Term | Matches |
|---|---|
| `p:chrome`, `p:1234` | process name contains, or exact PID |
| `path:temp` or just `temp` | path contains |
| `op:write` | operation (`read`, `write`, `delete`, `setvalue`, `connect`, ...) |
| `k:reg` | kind: `file`, `reg`, `proc`, `image`, `net` |
| `!fail` | failures only |
| `a\|b` inside a value | either one: `op:write\|delete` |
| `-` before a term | excludes it: `-path:temp` |

Matching ignores ASCII case; quotes group words (`p:"My App.exe"`). The command line rejects a term it does not know before the capture starts. `--filter` narrows what is written, while `-p` and `--path` narrow what is processed; alerts see every captured event.

## Desktop window (`spyglass-gui`)

```
.\target\release\spyglass-gui.exe --demo                    # a screenshot-ready scenario, no admin (see below)
.\target\release\spyglass-gui.exe --synthetic 10000         # a synthetic feed of 10k events/s, no admin
.\target\release\spyglass-gui.exe --preload 1000000         # 1M synthetic events in the background, to test scrolling
.\target\release\spyglass-gui.exe                           # real: "Start capture" asks for administrator rights (UAC), reopens elevated and captures
.\target\release\spyglass-gui.exe -p discord.exe -p steam.exe --autostart    # (elevated shell) capture those two right away
```

The window opens at once and without admin rights; capture starts in the background. From the top: the **target bar** (pick or type the processes to watch, Pause, Stop), the **thermal strip** (one lane per target, the last 60 seconds, colour = the true events per second over the last second, on a logarithmic heat scale, from each event's own timestamp; the newest second and a half is hatched while ETW is still delivering it, and time when nothing was recording has no track; the small "Smooth (1 s)" / "Detail (250 ms)" switch under the lane names shows either the one-second average or each cell's own rate, where a service that wakes once a second appears as a pulse; hover for a cell's rate, click to jump the table to that moment), the **filter row** (event kinds, path contains, failures only, successful key opens, paging I/O, which is hidden by default, and "Hide unresolved" for rows whose path could not be resolved), the **event table** (every row has an icon that shows what happened: a pencil for a write, a trash can for a delete, a key for a registry open, ... hover it for the words or press the "?" button for the legend; click a row to select it; "Details" shows the selected event as JSON with a Copy button) and the **status bar** (events/s, dropped, ETW lost, event store size with presets of 64 / 150 / 512 MB, elevated). "Export…" writes the filtered view or everything stored as JSONL in the CLI's schema.

Changing the targets while recording takes effect at once on the running capture: the session is never restarted, so no event is missed in a gap (files and keys a newly added target opened *before* that moment show as unresolved, like for any process that started before the trace).

**Simple and Advanced (M7.1).** The window starts in *Simple* mode: columns Time, Program, What happened, Where, Result, in plain words ("Wrote to file", "Not found"); paging I/O, unresolved events and successful key opens are hidden and the status bar only says "Recording · N events". *Advanced* shows everything (raw operation and status names, PID, all toggles, store presets, ETW counters). Tooltips always show the plain words and the raw name. The choice is remembered.

**Right-click a row** for Include / Exclude / Highlight (program, PID, operation, path, folder, result), "Only problems for this program", hide events before/after, bookmarks, Jump to (Show in Explorer, Open key in Registry Editor, File properties, program's folder), Program (details with the Authenticode signer, watch, stop watching), Copy, Search online and "Check hash on VirusTotal" (the SHA-256 is computed on your PC and only the hash is sent; a one-time confirmation explains it). **Every filter is a chip under the toolbar** with a ✕, plus "Clear all"; Ctrl+Z undoes the last filter change. Right-click also works on the column header, the thermal strip and a target.

**Nothing is ever started as administrator.** When the window runs elevated (a capture needs it) it will not open web pages, Explorer, Regedit or the properties dialog for you; it shows the text with a Copy button instead. There is no "open file" action on purpose. Regedit is opened by writing one value, `HKCU\Software\Microsoft\Windows\CurrentVersion\Applets\Regedit\LastKey`, which tells it which key to show.

**Keyboard:** Ctrl+E start/stop, Space pause, Ctrl+F search, Ctrl+L filters, Ctrl+Z undo filter, Ctrl+B / F3 / Shift+F3 bookmarks, Ctrl+C copy, End newest, Enter details, Esc, Ctrl+X clear (Help menu lists them; none fire while you type in a box).

**Settings** live in `%APPDATA%\Spyglass\settings.toml` (mode, hidden columns, strip mode, store size, tour done); captured data and bookmarks are never stored. A missing or corrupt file means defaults. Demos, screenshots and benchmark runs never read or write it (`--no-settings` does the same on purpose). Hidden helpers: `--screenshot FILE` (writes a PNG of the window and quits), `--window-size WxH`, `--ppp 1.5`, `--advanced`, `--tour`, `--demo-menu`, `--settings-file FILE`.

**The screenshot/recording scenario:** `spyglass-gui.exe --demo` watches `discord.exe` and `steam.exe` (the targets are editable) with the last minute already on the strip: a long burst on the first lane about 33 seconds ago and a shorter one on the second about 12 seconds ago, then a new burst on each lane every 40 seconds, so something hot is always on the strip. The data is synthetic; the status bar says "demo data". The window opens at 1280x760.

All colours, glyphs and sizes of the window live in `crates/tracer-gui/src/theme.rs` (one palette, tests enforce WCAG AA contrast and that the kind hues stay away from the heat ramp).

### Fonts

The window embeds four font files (full license texts and the exact changes in `crates/tracer-gui/assets/fonts/`): **Phosphor Icons** (MIT, a 16-glyph subset) for the event icons, and, under the SIL Open Font License 1.1, **Atkinson Hyperlegible Next** (Regular, Bold) for interface text, and **Iosevka** Regular (subset to Latin, Greek, Cyrillic, punctuation and a few symbols: 11.7 MB -> 101 KB) for paths, PIDs, times and numbers.

## A killed spyglass leaves its session running

Every spyglass process owns one ETW session named `Spyglass-Trace-<pid>`, so the CLI and the GUI can capture at the same time. A normal exit, Ctrl+C, closing the console or the window and a panic all stop it. A hard kill (Task Manager "End task", `taskkill /f`) skips every cleanup, so the session keeps running (and keeps costing a little CPU and memory) until the next start of spyglass, which stops leftover sessions of processes that no longer exist, or until you run:

```
spyglass --cleanup      # elevated; stops leftover sessions of dead processes, says what it did, exits 0 (also when there was nothing to clean)
```

Sessions of running spyglass processes are never touched. (Older versions used one fixed session name, `Spyglass-Trace`; it is treated as leftover.)

## Live terminal view (`--tui`)

```powershell
.\target\release\spyglass.exe --tui                    # everything, live (elevated terminal)
.\target\release\spyglass.exe --tui -p Discord.exe -o file,reg
```

A ratatui screen redrawn at 30 fps from snapshots (never once per event): a colored stream (process magenta, image blue, file green, registry yellow, failures red with their
status name, unresolved paths dimmed), a side panel with events/s sparkline, top processes and top paths, and a status line (events, events/s, queue drops, ETW lost, queue use, RAM).
Keys: `space` pause (capture continues), `/` filter box (live while typing: `p:name|pid`, `path:text` or a bare word, `k:file|reg|proc|image`, `op:Write`, `!fail`), `f` failures only,
`o` successful OpenKey, `1-4` toggle kinds, arrows/PgUp/PgDn/Home/End scroll (End follows), `c` clear, `Tab` side panel, `?` help, `q` or Ctrl+C quit (the ETW session is stopped).
The view keeps the last 32 MB of events (hidden `--tui-store <MB>`); the live filters work on that window, `-p/-o/--path` still filter at capture time. `cargo run -p tracer-tui --example preview`
renders one frame as plain text without a terminal. All visual constants are in `crates/tracer-tui/src/theme.rs`.

## What it is compared with Procmon (honest)

Sysinternals Process Monitor is the reference tool and does things Spyglass does not. Procmon is NOT installed on the development machine, so
nothing below about Procmon is a measurement; it is a description of design differences.

| | Spyglass | Process Monitor |
|---|---|---|
| mechanism | ETW real-time session, no driver | its own signed minifilter/registry-callback driver |
| output | headless-first JSONL, pipes to `jq`, CI-friendly; aligned colored lines on a TTY | GUI, rich filtering, saved logs |
| filtering | at capture: provider/keyword/event-id at the source, process filter before decoding | in the tool |
| blocking | no (observation only) | no (observation only) |
| size | a ~12 MB CLI (the offline IP-to-country data is embedded) and a ~20 MB window | GUI application |
| file / registry coverage | a narrow set: open/create (with NTSTATUS), read, write, rename, delete; registry create/open/set/delete (no queries, no enumeration) | a much wider set of operations, with a result for each |
| registry data | **not available on this Windows build** (the kernel supplies none through ETW); only value type and size | shows value data |
| call stacks | user-mode frames as `module+offset` (`--stacks`), but not for reads and writes; no symbols | yes, with symbols |
| network | connections and bytes per program, with domain and country (metadata only) | yes |
| thread profiling, boot logging | not implemented | yes |
| objects opened before tracing | with `--proc`, the keys and files the program already had open are named from a handle snapshot; otherwise, or for anything it has no name for, reported `unresolved` | names resolved by the driver |

Choose Procmon for deep interactive investigation; choose Spyglass when you want a scriptable, driverless, low-overhead stream
of what a program touches. Numbers for Spyglass are in `docs/BENCHMARKS.md` (one machine, one workload shape).

## Limitations

- **Observation only.** ETW cannot block or modify operations.
- **ETW latency and ordering.** ETW delivers events in batches (flush timer 1 s; the first event arrives about 1-2 s after start) and can
  deliver events from different CPU buffers out of order. File creates are completed when their `OperationEnd` arrives (or after 5 s with
  `status: null`), so the stream is NOT strictly ordered by `ts`: sort if you need an order.
- **Objects opened before the trace.** With `--proc` (the window takes the same path for a chosen program, not yet tried there), Spyglass first reads which keys and files that program already
  has open and names them (about 0.1 s more at start). Without a selection this is off: it takes about 0.4 s for some 20,000 names, and a name query
  often hangs, which leaves a copy of another program's handle open until Spyglass exits. `--rundown` turns it on anyway. Not covered: programs added
  while recording, registry base keys opened by another process, and whatever the snapshot cannot name. Those events show `unresolved: true` with the raw
  object, never a guessed path.
- **No registry value data** on the Windows build this was developed on (also not at verbose level); a hidden `--reg-data` exists for builds
  that supply it and prints a warning here.
- **Bursts beyond the queue budget** (32 MB of copied events in flight by default; hidden `--channel-capacity <MB>` raises it) are dropped and counted (`--stats`), never silently. In the measured
  workloads no event was dropped (see BENCHMARKS.md).
- **Windows build specific.** The decoder follows the provider manifests of this machine (Windows 11 build 26300); other builds can differ.
- **Scope.** At most 64 concurrent ETW sessions on Windows; no network provider, no stacks yet.
- **Can be blinded.** Like any ETW-based tool it can be defeated by admin-level malware that tampers with ETW (shown at Black Hat EU 2021).
- **Pretty mode** is covered by unit tests; how it looks on a live console is being reviewed by the project owner and it is not part of the automated benchmarks.

## Non-ASCII paths through a PowerShell pipe

Spyglass writes UTF-8. PowerShell decodes the output of a native command with `[Console]::OutputEncoding` (the console code page, e.g.
ibm850) and re-encodes it for the next command with `$OutputEncoding`, so BOTH versions corrupt non-ASCII by default. Measured with
`C:\Temp\încercare-ș.txt | jq`:

| | defaults | only `[Console]::OutputEncoding` = UTF-8 | both = UTF-8 |
|---|---|---|---|
| PowerShell 7.7.1 | corrupted (`├«ncercare-╚Ö`) | **correct** | correct |
| Windows PowerShell 5.1 | corrupted (`??ncercare-??`) | still corrupted (`?ncercare-?`) | **correct** |

Run `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` first in PowerShell 7, and
`[Console]::OutputEncoding = $OutputEncoding = [Text.UTF8Encoding]::new($false)` in 5.1. `--output FILE` is byte-exact UTF-8 and needs none
of this. `jq` is not installed by Spyglass (`winget install jqlang.jq`).

## Registry value data

`-o reg` shows keys and values (name, type, size) but not the data written: on this Windows build the kernel does not supply the data
bytes. Data would be opt-in anyway: traces, saved `.jsonl` files and screen recordings can leak secrets (passwords, tokens, license keys
written to the registry). Never commit or share a raw trace.

## Development

```powershell
cargo test -q                      # no elevation needed (unit tests and end-to-end tests through the real TDH)
cargo clippy --workspace --all-targets -- -D warnings
# elevated (Administrator) terminal - live ETW tests are #[ignore]d:
cargo test -q -p tracer-engine --test live_admin --test live_files --test live_registry -- --ignored --test-threads=1
# synthetic decode ceiling (release):
cargo test -q --release -p tracer-engine --test decode_ceiling -- --ignored --nocapture
# benchmarks (elevated): see bench\README.md
```

Documents: `CLAUDE.md` (brief and current state), `docs/ARCHITECTURE.md`, `docs/ETW-NOTES.md` (what was observed on this machine, with
numbers), `docs/BENCHMARKS.md`.

## Network (metadata only) and credits

`-o net` (on by default in the window, opt-in in the CLI) adds kind `network` events: Connect, Accept and Send/Recv summed per connection per second, with remote IP, port, the domain the program looked up (from the DNS client), country, network owner and byte counts. Packet contents are never seen. Country and network owner come from bundled offline databases; **no IP address is ever sent anywhere**. The country is where the address block is *registered*: CDNs and clouds blur it.

**IP Geolocation by DB-IP** (https://db-ip.com): IP to Country Lite and IP to ASN Lite, licensed CC BY 4.0.


## Behavior alerts (M8)

`--alerts` adds `{"kind":"alert", ...}` lines (rule, MITRE ATT&CK id, severity, a plain explanation, the evidence path)
next to the events; `--alerts-only` prints just those. The same rules run in the GUI (Alerts window, with a per-program
"Allow for this rule" button). An alert means **unusual**, not harmful: Spyglass never says "malware" or "safe".
Rules are TOML data: the built-in set is `crates/tracer-engine/rules/default.toml`; copy a file to
`%APPDATA%\Spyglass\rules\` to add rules or replace one by id. In the GUI, severity is also adjusted by the program's
Authenticode signer (Microsoft lowers it one level, unsigned raises it); the CLI has no signer lookup yet.

## Look (glass)

On Windows 11 the window uses a system backdrop (Mica by default) behind translucent navy panels. Tools > Glass: Auto follows
Windows ("Transparency effects" and battery saver), On forces it, Off uses the solid navy theme (applies at the next start). Older
Windows builds fall back to the solid theme silently. Details and the contrast rules: `docs/THEME.md`.

## Feedback and contributing

Bug reports, Windows builds where an event looks wrong, and ideas are welcome as [issues](https://github.com/reidugxd/spyglass/issues). Before a larger change, open an issue first; `docs/ARCHITECTURE.md` explains the crates. CI runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.

If Spyglass saved you a trip to Procmon, a star helps other people find it.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option. The bundled DB-IP Lite data is CC BY 4.0 (see "Network" above).
