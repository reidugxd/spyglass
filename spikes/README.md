# M7 Step 0: framework spike (throwaway)

**Reference only.** The owner chose egui on 2026-12-14; the slint spike was deleted (its numbers stay in `docs/BENCHMARKS.md` section 13 and
`results/`; the code is in git history at `13aa15d`). `egui-spike` is a standalone prototype (NOT a workspace member, its dependencies never
enter the main build) using eframe with the glow backend. It shows a virtualized table of 1,000,000 synthetic rows plus a live feed of 10,000 events/s, and measures itself.
`measure.ps1` runs it in two modes and writes `results/`. Results and the comparison table: `docs/BENCHMARKS.md` section 13.

    cargo build --release --manifest-path spikes\egui-spike\Cargo.toml
    powershell -ExecutionPolicy Bypass -File spikes\measure.ps1

Modes: `live` (follow the newest row, repaint at about 30 fps: the RAM/CPU case) and `scroll` (after 6 s the view sweeps through the 1M rows
at 25,000 rows/s with repaint as fast as the toolkit allows: the smoothness case; frame-time p50/p95/max are printed).
