# bench/

Reproducible benchmark driver for Spyglass (`docs/BENCHMARKS.md` is written from its output).

```powershell
cargo build --release
# elevated Windows PowerShell:
powershell -ExecutionPolicy Bypass -File bench\bench.ps1                       # everything (about 45 minutes)
powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections cold,stress # quick parts
powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections build -SkipRipgrep
```

- Sections: `cold`, `stress`, `build`, `burst`, `rest`, `soak` and (M5.1) `burstfile`. Default is `cold,stress,build,soak`.
- **Memory investigation (M5.1).** `-MemLog` adds the hidden `--mem-log` to the `soak` and `rest` runs; `burstfile` always uses it. The
  `burstfile` section builds `crates\tracer-cli\examples\burstgen.rs` (8 threads creating/writing/reading/deleting files for 11 s) and traces
  it with all ops and no `-p` (the conditions of the soak-1 burst) at a queue budget of 8 MB (forces drops) and 64 MB (default).
  For heap columns, build with the optional counting allocator first: `cargo build --release --features mem-profile` (off by default;
  the published numbers come from the default build). `-MemLog` also enables per-event attribution, so do not use it for runs that are
  compared with older binaries or with the published rest numbers.
- Other M5.1 sections and switches: `ab` (two binaries interleaved, `-ExeA`/`-ExeB`; runs end by `-d`, so a pre-M5 binary works), `idle60`
  (60 s idle with `--mem-log` and a per-second timeline CSV), `build -BuildOnly a,b -BuildReps N`, and `-SpyArgs` (extra spyglass arguments
  for every run, e.g. `--no-heap-compact` for a compaction A/B). Sections in a different ORDER (`idle60,burstfile`) get a different summary name;
  a repeat of the same sections on the same day gets the run id in its summary name instead of overwriting the earlier one.
- The soak is sampled every second and reports the least-squares working-set slope between minutes 5 and 10 (the M5.1 gate is
  within +-0.2 MB/min).
- Output: `bench\results\<date>\summary-<sections>.md` (+ `.json`, `stats\<name>-<HHmmss>.txt`; the time suffix keeps two runs of the same
  section on one day from overwriting each other). `stats\memlog-*.txt` are SUMMARIES of the `--mem-log` files (peak lines, biggest
  containers, busiest second and its top processes); the raw per-second logs stay in `%TEMP%\spyglass-bench` and are deleted. Nothing is
  printed to the console.
- Raw JSONL traces are written to `%TEMP%\spyglass-bench` and deleted as soon as their numbers are extracted. They contain the paths of
  everything on the machine: **never commit them** (`bench/results/**/*.jsonl` is in `.gitignore`).
- Result files are scrubbed (`%USERPROFILE%` instead of the profile path, `<host>` instead of the host name) before they are written.
- The ripgrep workload clones the public source into the scratch folder and pre-fetches its dependencies; nothing of yours is sent.
- Needs an elevated terminal (kernel ETW providers), `git` on PATH for ripgrep, and the pinned toolchain (`rust-toolchain.toml`).
