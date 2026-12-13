# Spyglass

A driverless ETW system tracer for Windows, written in Rust. Observation only.
Status: **M0** (session lifecycle + per-provider event counters). See `CLAUDE.md` for the roadmap.

```powershell
# elevated (Administrator) terminal
cargo run -p tracer-cli -- --duration 10 --stats
```
