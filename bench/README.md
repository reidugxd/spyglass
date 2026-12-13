# bench/

Reproducible benchmark driver for Spyglass (`docs/BENCHMARKS.md` is written from its output).

```powershell
cargo build --release
# elevated Windows PowerShell:
powershell -ExecutionPolicy Bypass -File bench\bench.ps1                       # everything (about 45 minutes)
powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections cold,stress # quick parts
powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections build -SkipRipgrep
```

- Output: `bench\results\<date>\summary.md` (+ `summary.json`, `stats\*.txt`). Nothing is printed to the console.
- Raw JSONL traces are written to `%TEMP%\spyglass-bench` and deleted as soon as their numbers are extracted. They contain the paths of
  everything on the machine: **never commit them** (`bench/results/**/*.jsonl` is in `.gitignore`).
- Result files are scrubbed (`%USERPROFILE%` instead of the profile path, `<host>` instead of the host name) before they are written.
- The ripgrep workload clones the public source into the scratch folder and pre-fetches its dependencies; nothing of yours is sent.
- Needs an elevated terminal (kernel ETW providers), `git` on PATH for ripgrep, and the pinned toolchain (`rust-toolchain.toml`).
