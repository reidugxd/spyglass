# Spyglass handoff (2026-12-20)

> Paste this file (or point Claude Code at it) to resume. It is a summary: `CLAUDE.md` is the authority, and its
> **M8 block (section 7)** holds the full brief of every remaining step. If this file and `CLAUDE.md` disagree, `CLAUDE.md` wins.

## 1. Read first, in this order

1. `CLAUDE.md` sections 0, 3 (ground rules), "Token efficiency", and the **M8** block in section 7.
2. `docs/PROJECT-STATE.md` only when you need the reason behind a past decision.
3. `docs/ETW-NOTES.md` before touching `etw-core`, providers or normalizers (section "M8 network" for step 1).
4. `docs/BENCHMARKS.md`: read only the section you need (27 = M8 step 1, 26 = M7.1, 25 = M7 acceptance).

## 2. Where the project stands

- Branch `master`, working tree clean, nothing pushed. Last commit: `7913d0e` (M8 step 1, 2026-12-16).
- **Done and committed:** M0-M6, M5.1, M7 (egui GUI, `spyglass-gui`), M7.1 (usability), M8 step 0 (fixes), M8 step 1 (network).
- Crates: `etw-core` (all FFI), `tracer-engine`, `tracer-capture`, `tracer-cli` (`spyglass`), `tracer-view`, `tracer-tui`, `tracer-gui`
  (`spyglass-gui`), `tracer-geo` (bundled DB-IP Lite country + ASN, CC BY 4.0).
- Stack: Rust 1.98.1 (pinned), `windows` 0.101.0, no ETW crate, GUI = egui (eframe, glow).
- The owner said on 2026-12-16 to stop after M8 step 1 and continue later: **resume at the M8 TODO list.**

## 3. What is left (in this order; commit after each step; update the M8 status block in `CLAUDE.md` after each step)

Per `CLAUDE.md`: implement the steps in order **without waiting between them**. If a step fails its gates and cannot be fixed, stop there and report.

1. **Step 1 leftovers.** Polish the plain sentence for network events in Simple mode. Check that the thermal strip counts network events
   (a visual check). Take a screenshot of the Internet view from our own build (`spyglass-gui --demo --screenshot <file.png>`), never of the
   owner's windows.
2. **Step 2: camera, microphone and location watcher.** Live: registry SetValue on
   `HK(CU|U\<sid>)\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{webcam,microphone,location}\...\LastUsedTimeStart/Stop`
   = "<app> started/stopped using the camera". The app path is in the subkey name; NonPackaged apps use `#` for `\`. At startup, read the
   history **read-only** (never modify these keys) and show "recent use". GUI: toolbar indicator ("Camera in use: Zoom") and a toast, labelled
   as Windows' own record. **Tests: synthetic events only; never touch the owner's real ConsentStore values.**
3. **Step 3: behavior alerts.** Rules are data (TOML in a `rules/` folder) evaluated in `tracer-engine`, each mapped to a MITRE ATT&CK id.
   Rules cover persistence (Run/RunOnce, Startup folder, Winlogon, IFEO, services, Tasks, AppInit_DLLs, COM hijack), credential stores,
   masquerading, defense evasion, ransomware-like rates, suspicious process chains, and ETW self-protection (our session stopped externally).
   Plus two network rules: credential-store read then internet connection (high), and an unsigned program from Temp/Downloads connecting out (medium).
   Severity is adjusted by the Authenticode signer (cached WinVerifyTrust). There is a per-user allowlist. Wording is "unusual", never "malware".
   Outputs: CLI `--alerts` / `--alerts-only`; GUI badge, Alerts view, strip markers, evidence rows.
   **Strict testing rules:** never modify Defender or any security setting; never read real browser profiles or credential files (use fake
   folders under `%TEMP%`); Defender/SAM rules get synthetic events only; live tests only under `HKCU\Software\SpyglassTest` or `%TEMP%`, cleaned up.
   Every rule gets a positive and a negative synthetic test. Measure the rule cost in us/event.
4. **Step 4: everyday-user features (Simple mode first).**
   - 4.1 "Check an app" wizard, with a report card (no safe/unsafe verdicts, only "Worth a look" items with reasons) and PNG export
     (1080x1920 and 1920x1080) plus JSONL export.
   - 4.2 Privacy mode (Ctrl+Shift+P): masks the user name, computer name, SIDs and private IPs everywhere, including exports. It is on by default
     in report exports.
   - 4.3 Activity feed: plain sentences, repeats collapsed.
   - 4.4 "Who is writing to my disk": the data is already in `Insights::written`.
   - 4.5 Presentation zoom (Ctrl+= / Ctrl+- / Ctrl+0), remembered.
   - 4.6 Toasts when minimized: throttled, configurable, off for info.
5. **Step 5: acceptance and review.**
   - Gates: idle about 0 % CPU; frame p99 under 8 ms at 10k and 50k events/s; the stress gate with 0 drops while network and alerts are on;
     a filter change on 1M events in under 50 ms. Note whether a remote session was open.
   - False-positive check: a 10-minute desktop session plus updating a common app; report every alert and tune the rules.
   - Screenshots: Simple mode with the activity feed, a portrait report PNG, the Internet view, an alert, privacy mode.
   - Run `/code-review`, write the final report (commits, PASS/FAIL per step with numbers, what to click), then **STOP**.

## 4. Known limits and open items (do not re-open them unless the owner asks)

- CLI idle RAM target (<15 MB): not met under ambient load (about 19 MB at 10k events/s). Reported, target not tuned.
- 64 MB burst memory gate: not met (88-96 MB against 82.5). About 100-150 MB of non-heap memory during a 2M events/s external burst is a
  KNOWN LIMITATION and is no longer chased. Default queue budget is 32 MB (owner decision 2026-12-14).
- A hard kill (`taskkill /f`, End task) leaves the ETW session until the next start or `spyglass --cleanup` (documented; no watchdog, owner decision).
- Backlog after M8: registry key rundown (top priority), file rundown, opt-in registry value read, filter language, stack traces,
  launch-and-trace (non-elevated), saved filter presets, opening a saved JSONL in the GUI, an installer.

## 5. Rules that bite

- Never enable Kernel-File FILEIO without the event-id filter (a test enforces it).
- Output is not ordered by `ts`; consumers sort.
- Registry value data and `KeyName` are empty on this Windows build: do not build features on them.
- PowerShell corrupts non-ASCII when piping (5.1 and 7); `--output FILE` is byte-exact.
- Raw bench JSONL must never be committed. `bench\bench.ps1` writes scrubbed summaries to `bench\results\<date>\`; stats files carry a
  `-HHmmss` run id and a repeated summary gets one too, so earlier results are never overwritten. Never delete earlier results.
- URLs, Explorer and programs are always launched through the **unelevated** desktop shell (verified Medium integrity), never elevated.
- Captured data is never stored in settings. Settings: `%APPDATA%\Spyglass\settings.toml`. Known programs: `%APPDATA%\Spyglass\known-programs.txt`.
- All FFI stays in `etw-core` (small, clearly marked modules elsewhere only if unavoidable). Every `unsafe` block gets `// SAFETY:`.
- Never claim a number you did not measure; numbers go to `docs/BENCHMARKS.md` with the command, machine and date.

## 6. Build, test, run

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -q --workspace            # run 3 times; show only failures and the summary line
cargo build --release --workspace
.\target\release\spyglass-gui.exe --demo            # screenshot scenario, no admin
.\target\release\spyglass-gui.exe --synthetic 10000 # synthetic feed, no admin
```

- **Elevation:** ETW capture, the stress gate and the live alert tests need an elevated shell. An agent session is usually NOT elevated:
  check first (`[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrator')`).
  `Start-Process -Verb RunAs` shows a UAC prompt that the owner must answer; a launch that blocks for minutes did NOT start anything.
  If not elevated, do the non-elevated parts and leave the exact elevated commands in the report.
- GUI benchmarks: `bench\gui-bench.ps1`. CLI benchmarks: `bench\bench.ps1` (see `bench\README.md`).

## 7. Working rules from the owner

- Reply in the language the owner writes in (Romanian or English); code, comments, commits and docs in English.
- Commits: author `reidugxd` (repo-local git config, GitHub noreply email). End every commit message with
  the model that did the work (e.g. `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`) or `Co-Authored-By: Claude <noreply@anthropic.com>`. `git push` only where the owner authorized it (one private backup repo, 2026-12-20).
- Follow "Token efficiency" in `CLAUDE.md`. `/code-review` at the end of milestones that touch `etw-core` or the pipeline.
- The owner `/clear`s between milestones, so update `CLAUDE.md` and `docs/` before calling a step done.
- If something is ambiguous, pick the safer option and write it down; do not stop to ask unless the brief says STOP.
