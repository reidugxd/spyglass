# Spyglass

A driverless ETW system tracer for Windows, written in Rust. Observation only.
Status: **M2** (process, image and file events with drive-letter paths and NTSTATUS). See `CLAUDE.md` for the roadmap.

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
