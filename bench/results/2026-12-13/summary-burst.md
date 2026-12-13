# Benchmark run 2026-12-13

- machine: AMD Ryzen 9 3900XT 12-Core Processor, 12 cores / 24 threads, 31.9 GB RAM, Microsoft Windows 11 Pro build 26300
- spyglass: commit 2246d81, release build, 1188 KB; rustc 1.98.1 (48a229cea 2026-09-01)
- sections: burst; command: `powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections burst`
- Windows Defender and other software were running as usual; nothing was stopped or excluded.

## Bursts: 8 parallel loops (registry reads, or file create/read/delete), several times the rate of one loop
| workload | variant | events/s (ETW) | decode us/event | forwarded | channel drops | drop % | peak queue MB | peak RAM MB (stats) | CPU s / 10 s | ETW lost |
|---|---|---|---|---|---|---|---|---|---|---|
| registry | -p __none__ #1 | 169339 | 0.21 | 1710424 | 0 | 0 | 9 | 43.5 | 1.31 | 0 |
| registry | -p __none__ #2 | 171455 | 0.21 | 1731677 | 0 | 0 | 12.7 | 49.1 | 1.42 | 0 |
| registry | prints everything #1 | 158142 | 3.52 | 1707924 | 0 | 0 | 35.5 | 58 | 6.94 | 0 |
| registry | prints everything #2 | 150755 | 3.54 | 1673351 | 0 | 0 | 62 | 84.5 | 6.75 | 0 |
| registry | prints everything, queue budget 256 MB #1 | 153974 | 3.48 | 1693693 | 0 | 0 | 42.4 | 61.2 | 6.8 | 0 |
| registry | prints everything, queue budget 256 MB #2 | 155407 | 3.33 | 1662836 | 0 | 0 | 39.4 | 62.1 | 6.67 | 0 |
| file | -p __none__ #1 | 11283 | 0.26 | 111636 | 0 | 0 | 2 | 12.3 | 0.2 | 0 |
| file | -p __none__ #2 | 8201 | 0.28 | 80788 | 0 | 0 | 1.8 | 12.1 | 0.25 | 0 |
| file | prints everything #1 | 8779 | 2.05 | 86281 | 0 | 0 | 1.5 | 12.3 | 0.48 | 0 |
| file | prints everything #2 | 20682 | 1.93 | 209334 | 0 | 0 | 10.5 | 23.7 | 0.53 | 0 |
| file | prints everything, queue budget 256 MB #1 | 8777 | 2.11 | 86228 | 0 | 0 | 2.1 | 12.9 | 0.44 | 0 |
| file | prints everything, queue budget 256 MB #2 | 8656 | 2.1 | 85062 | 0 | 0 | 3.3 | 14.8 | 0.38 | 0 |

_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._
