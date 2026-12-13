# Spyglass

A driverless ETW system tracer for Windows, written in Rust. Observation only.
Status: **M3** (process, image, file and registry events). See `CLAUDE.md` for the roadmap.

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
