# Changelog

## 0.1.0 - 2026-12-28

First public release.

**Download:** `spyglass-0.1.0-setup-x64.exe` (setup wizard, recommended) or `spyglass-0.1.0-x64.zip` (portable, with `install.ps1`). Check them against `SHA256SUMS.txt`. The binaries are not code-signed, so SmartScreen may warn ("More info" > "Run anyway").

**Needs:** 64-bit Windows; an Administrator account to capture (the window opens without admin rights and asks when you press Start). Tested on Windows 11 build 26300 only.

### What it does
- Live view of what a program does: files (open, create, read, write, rename, delete, with NTSTATUS), registry (create, open, set, delete), processes, DLL loads and network connections (domain, country, bytes; metadata only). No kernel driver: one private ETW session, stopped on every exit path.
- `spyglass` CLI: JSONL for `jq`, scripts and CI; colored lines on a terminal; `--proc` with `--children`; a `--filter` language (`p:`, `path:`, `op:`, `k:`, `!fail`, `a|b`, `-term`); `--output`, `--duration`, `--stats`; `--stacks` (user-mode frames as `module+offset`); `--alerts`; `--tui` live terminal view.
- `spyglass-gui` window: Simple mode in plain words and Advanced mode, a heat strip per program, filter chips with undo, context menus, details, export to JSONL.
- Behavior alerts mapped to MITRE ATT&CK (persistence, credential stores, masquerading, Defender tampering, ransomware-like rates, shell chains, ETW tampering), adjusted by the program's signer, with an allowlist and user rules in TOML.
- Internet view per program, a camera, microphone and location watcher (Windows' own record), a "Check an app" report without safe or unsafe verdicts, privacy mode, "Who is writing to my disk".
- Keys and files a selected program already had open are named from a handle snapshot.

### Measured (one machine, Ryzen 9 3900XT; details in docs/BENCHMARKS.md)
- CLI run start to exit: 92 ms median.
- Registry stress at about 60k events/s: 0 dropped events, 0 lost by ETW.
- Window: 0 % CPU when idle; frame CPU p99 5 ms at 50k events/s with the default look.

### Known limits
- Observation only: ETW cannot block anything.
- Registry value data is not provided by ETW on this Windows build (type and size only).
- Reads and writes carry no call stack; there are no symbols.
- Things opened before the trace by programs that are not selected are reported `unresolved`, never guessed.
- A force-killed spyglass leaves its session running until the next start or `spyglass --cleanup`.
