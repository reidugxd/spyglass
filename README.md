# Spyglass

A driverless ETW system tracer for Windows, written in Rust. Observation only.
Status: **M4** (process, image, file and registry events; filters before decoding; `--children`, `--path`, `--output`). See `CLAUDE.md` for the roadmap.

```powershell
# elevated (Administrator) terminal
cargo build
.\target\debug\spyglass.exe -p notepad.exe -o proc,image --json | jq .
.\target\debug\spyglass.exe -o file -p setup.exe --json | jq .
.\target\debug\spyglass.exe --duration 10 --stats
.\target\debug\spyglass.exe --raw -o proc -p notepad.exe     # debug: decoded TDH properties
```

Tests that need no elevation run with `cargo test --workspace`. The live ETW tests need an admin terminal:

```powershell
cargo test -p tracer-engine --test live_admin --test live_files -- --ignored --nocapture --test-threads=1
```

## Registry value data

`-o reg` shows registry keys and values (name, type and size) but not the data written: on the Windows build this was developed on the
kernel does not supply the data bytes at all (see `docs/ETW-NOTES.md`). A hidden `--reg-data` flag exists for builds that do; using it
here prints a warning. Data would be opt-in anyway, because traces, saved `.jsonl` files and screen recordings can leak secrets.

## Usage notes

```powershell
spyglass -p notepad.exe -o file --json | jq .          # JSONL (default when stdout is not a terminal)
spyglass -p cmd.exe --children -o proc,file            # also the child processes
spyglass -o file --path discord                        # only events whose path contains "discord"
spyglass -o reg,file --output trace.jsonl -d 60        # JSONL to a file
spyglass --stats                                       # counters at exit (events/s, drops, decode us/event, memory)
```

- On a terminal the output is aligned and colored by kind; failures show their status name. Successful `OpenKey` events are hidden there
  (they are most of the registry traffic): `--all` shows them. JSON output is always complete.
- `-p` is applied BEFORE decoding: events of other (known) processes cost almost nothing.
- **Non-ASCII paths through a PowerShell pipe (both versions corrupt them by default).** Spyglass writes UTF-8. PowerShell decodes the
  output of a native command with `[Console]::OutputEncoding` (the console code page, e.g. ibm850) and re-encodes it for the next command
  with `$OutputEncoding`. Measured with `C:\Temp\încercare-ș.txt | jq`:

  | | defaults | only `[Console]::OutputEncoding` = UTF-8 | both = UTF-8 |
  |---|---|---|---|
  | PowerShell 7.7.1 | corrupted (`├«ncercare-╚Ö`) | **correct** | correct |
  | Windows PowerShell 5.1 | corrupted (`??ncercare-??`) | still corrupted (`?ncercare-?`) | **correct** |

  So run `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` first in PowerShell 7, and
  `[Console]::OutputEncoding = $OutputEncoding = [Text.UTF8Encoding]::new($false)` in 5.1 (in 5.1 `$OutputEncoding` defaults to ASCII).
  `--output FILE` is byte-exact UTF-8 and needs none of this.
- `jq` is not installed by Spyglass (`winget install jqlang.jq`).
