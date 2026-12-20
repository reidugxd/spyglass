# Spyglass handoff (2026-12-20, end of M8)

> `CLAUDE.md` is the authority (M8 status block in section 7). This file is a short bookmark.

## State
- Branch `master`, everything committed, **nothing pushed** (the one authorized private backup push is pending: `gh` is not installed on this machine).
- M0-M8 are done in code. M8 = fixes, network + geo, camera/mic/location watcher, behavior alerts (TOML rules), everyday features
  (privacy mode, activity feed, disk writers, Check an app + report, zoom, toasts). Tests: 463 pass (x3), clippy and fmt clean.
- Measured without elevation: idle 0.00 % CPU, frame p99 1.84 ms (10k/s) and 2.78 ms (50k/s), rule cost 0.81 us/event (BENCHMARKS 28, 29).

## What only the owner can do (elevated terminal / eyes on screen)
1. Stress gate with network + alerts: `bench\bench.ps1` stress section; expect 0 drops, 0 ETW lost.
2. `cargo test -p tracer-engine --test live_alerts -- --ignored --nocapture --test-threads=1` (harmless Run value + renamed svchost in %TEMP%).
3. `cargo test --workspace -- --ignored --test-threads=1` (the other live suites).
4. False-positive run: 10 minutes of normal use + updating an app; list every alert; tune `crates/tracer-engine/rules/default.toml`.
5. Click-through: Internet and Alerts windows, a real URL and Explorer launch from the elevated window, the process picker during a capture and
   in a non-elevated window, Tools > Check an app on a real app, Privacy mode (Ctrl+Shift+P), zoom (Ctrl+= / - / 0), camera/mic indicator with a real camera app.

## Known gaps (backlog)
- Report PNG is the window's own pixels (1080x1920 only at 200 % display scaling); no Windows toast when minimized (in-app toasts only);
  no alert markers on the thermal strip, no evidence-row highlighting; CLI alerts have no signer lookup; the feed is a window, not a table replacement.
- Registry key rundown (top of the old backlog), file rundown, filter language, stack traces, launch-and-trace, saved presets, open saved JSONL, installer.

## Rules that bite
See `CLAUDE.md` sections 0, 3 and 9. Commit trailer: the model that did the work, or `Co-Authored-By: Claude <noreply@anthropic.com>`. No push except where authorized.
