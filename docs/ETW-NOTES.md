# ETW notes — what we verified on this machine

Machine: Windows 11 Pro 10.0.26300 (26H2). Date: 2026-12-13.
Sources: `logman query providers <name>` and `wevtutil gp <name> /ge:true /gm:true`.
(In Git Bash set `MSYS_NO_PATHCONV=1` or `/ge` gets mangled into a path.)

## Summary vs CLAUDE.md section 5.2

All three GUIDs and all keyword masks in the table are **confirmed**. Corrections and
additions are marked below.

## Microsoft-Windows-Kernel-Process `{22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716}`

Keywords: PROCESS 0x10, THREAD 0x20, IMAGE 0x40, CPU_PRIORITY 0x80, OTHER_PRIORITY 0x100,
PROCESS_FREEZE 0x200, JOB 0x400, ENABLE_PROCESS_TRACING_CALLBACKS 0x800, JOB_IO 0x1000,
WORK_ON_BEHALF 0x2000, JOB_SILO 0x4000. (Confirmed: PROCESS=0x10, IMAGE=0x40.)

Events (all carry the Analytic bit 0x8000000000000000 plus the keyword):
| ID | Task | Keyword | Versions seen |
|---|---|---|---|
| 1 | ProcessStart | 0x10 | v0-v4 |
| 2 | ProcessStop | 0x10 | v0-v2 |
| 5 | ImageLoad | 0x40 | v0 |
| 6 | ImageUnload | 0x40 | v0 |
| 15 | ProcessRundown | 0x10 | v0-v2 |

NEW: ProcessRundown (15) exists with the PROCESS keyword, useful for seeding the process table.
Schemas are versioned, so the TDH cache key must include the version.

## Microsoft-Windows-Kernel-File `{EDD08927-9CC4-4E65-B970-C2560FB5C289}`

Keywords: FILENAME 0x10, FILEIO 0x20, OP_END 0x40, CREATE 0x80, READ 0x100, WRITE 0x200,
DELETE_PATH 0x400, RENAME_SETLINK_PATH 0x800, CREATE_NEW_FILE 0x1000. (All confirmed.)

| ID | Task | Event keyword mask |
|---|---|---|
| 10 | NameCreate | 0x10 |
| 11 | NameDelete | 0x10 |
| 12 | Create | 0xA0 (CREATE+FILEIO) |
| 13 | Cleanup | 0x20 (FILEIO only) |
| 14 | Close | 0x20 (FILEIO only) |
| 15 | Read | 0x120 (READ+FILEIO) |
| 16 | Write | 0x220 (WRITE+FILEIO) |
| 17 | SetInformation | 0x20 |
| 18 | SetDelete | 0x20 |
| 19 | Rename | 0x20 |
| 24 | OperationEnd | 0x60 |
| 26 | DeletePath | 0x400 |
| 27 | RenamePath | 0x800 |
| 28 | SetLinkPath | 0x800 |
| 30 | CreateNewFile | 0x1000 |

**M2 TODO (evaluate, do not implement in M0):** try enabling FILEIO (0x20) together with an
`EVENT_FILTER_TYPE_EVENT_ID` filter admitting only the IDs we need (12 Create, 14 Close, 15, 16, ...)
so we receive Close without the flood. Also put a size cap on the FileObject map so a missed Close
cannot grow it without bound.

**Important finding (affects M2):** `Close` (14) is tagged *only* with FILEIO (0x20), not with
CREATE/READ/WRITE. CLAUDE.md plans "Close removes the FileObject entry", and 5.2 says not to enable
FILEIO by default. Both cannot hold literally. Options for M2: enable 0x20 together with an
`EVENT_FILTER_TYPE_EVENT_ID` filter admitting only the IDs we need (12, 14, 15, 16, ...), or
evict FileObject entries by LRU/age instead of Close. To be decided in M2.

## Microsoft-Windows-Kernel-Registry `{70EB4F03-C1DE-4F73-A051-33D13D5413BD}`

Keywords (confirmed by logman, now with values): CloseKey 0x1, QuerySecurityKey 0x2, SetSecurityKey 0x4,
EnumerateValueKey 0x10, QueryMultipleValueKey 0x20, SetInformationKey 0x40, FlushKey 0x80,
SetValueKey 0x100, DeleteValueKey 0x200, QueryValueKey 0x400, EnumerateKey 0x800,
CreateKey 0x1000, OpenKey 0x2000, DeleteKey 0x4000, QueryKey 0x8000, plus Performance 0x4000000000000000.

Event IDs 1-15 each map to exactly one keyword. **Confirmed in M1** from the manifest opcode names
(`TdhGetManifestEventInformation`); the Registry events have no task name, the op name is the opcode:
1 CreateKey, 2 OpenKey, 3 DeleteKey, 4 QueryKey, 5 SetValueKey, 6 DeleteValueKey, 7 QueryValueKey,
8 EnumerateKey, 9 EnumerateValueKey, 10 QueryMultipleValueKey, 11 SetInformationKey, 12 FlushKey,
13 CloseKey, 14 QuerySecurityKey, 15 SetSecurityKey. IDs 16+ are Performance (0x4000...), ignore.

For the MVP enable mask **0x7301**, made of exactly these six bits:
| Bit | Keyword |
|---|---|
| 0x1000 | CreateKey |
| 0x2000 | OpenKey |
| 0x4000 | DeleteKey |
| 0x0100 | SetValueKey |
| 0x0200 | DeleteValueKey |
| 0x0001 | CloseKey |

0x1000+0x2000+0x4000+0x0100+0x0200+0x0001 = 0x7301. Confirmed that NO Query*/Enumerate* bits
(0x2, 0x10, 0x20, 0x400, 0x800, 0x8000) and no SetInformation/Flush/Security bits are included;
those are the high-volume ones.

## Microsoft-Windows-Kernel-Network `{7DD42A49-5329-4832-8DFD-43D979153A88}` (post-MVP)
Keywords: IPV4 0x10, IPV6 0x20. Confirmed GUID.

## Environment checks
- rustup has toolchain `1.98.1-x86_64-pc-windows-msvc` but **no default** set, so `rustc`/`cargo` fail until `rustup default stable` (or a `rust-toolchain.toml`).
- MSVC Build Tools 2022 with the x64 C++ tools are present (`link.exe`/`cl.exe` under `H:\Vcode`).
- Terminal is **not elevated**; M0 needs an admin terminal.


## Schemas confirmed in M1 (from `TdhGetManifestEventInformation`, no elevation needed)

`docs`-level facts the normalizers rely on. Property names are case-sensitive.

**Kernel-Process** (IDs/versions seen on this machine: 1 v0-v4, 2 v0-v2, 5 v0, 6 v0, 15 v0-v2)
- `ProcessStart` (1, v4): ProcessID u32, ProcessSequenceNumber u64, CreateTime FILETIME, ParentProcessID u32,
  ParentProcessSequenceNumber u64, SessionID u32, Flags u32, ProcessTokenElevationType u32,
  ProcessTokenIsElevated u32, MandatoryLabel SID, ImageName UnicodeString, ImageChecksum u32,
  TimeDateStamp u32, PackageFullName, PackageRelativeAppId, SecurityMitigations u32.
  Older versions lack the sequence numbers / token fields: the normalizer reads by name, never by position.
- `ProcessStop` (2, v2): ProcessID, ProcessSequenceNumber, CreateTime, ExitTime, ExitCode, TokenElevationType,
  HandleCount, CommitCharge, CommitPeak, CPUCycleCount, Read/WriteOperationCount, Read/WriteTransferKiloBytes,
  HardFaultCount, **ImageName as AnsiString** (the only ANSI string among them).
- `ImageLoad` / `ImageUnload` (5 / 6, v0): ImageBase **Pointer**, ImageSize **Pointer**, ProcessID u32, ImageCheckSum,
  TimeDateStamp, DefaultBase Pointer, ImageName UnicodeString. Pointer width comes from the header flags.
- `ProcessRundown` (15, v2) has the same layout as ProcessStart v4 (used to seed the process table).
- **The header `ProcessId` of a ProcessStart is the creator, not the new process.** Normalization always uses the
  payload `ProcessID`. Any pre-decode PID filter must account for this.
- `ImageName` values are NT device paths (`\Device\HarddiskVolumeN\...`); `DosDevices` rewrites them.

**Kernel-File / Kernel-Registry**: all schemas parse and every in-type is supported by the walker
(test `every_manifest_schema_of_our_providers_is_decodable_by_type`). Registry events carry
`KeyObject`/`BaseObject` (Pointer), `Status`, `BaseName`/`RelativeName` or `KeyName`/`ValueName` (UnicodeString).

## TDH facts
- `TDH_IN_TYPE` numbering is NOT dense: the "counted"/"non-null-terminated"/"UnicodeChar"/"SizeT"/"HexDump"/"WbemSid"
  types are 300-310 (e.g. WBEMSID = 310). Always use the `TDH_INTYPE_*` constants, never remembered numbers.
- TDH needs a correct `EventDescriptor.Task` and `Opcode` in the header to produce task/opcode names; id+version
  alone are enough to find the schema.
- `TdhGetEventInformation` works on a rebuilt `EVENT_RECORD` (header copy + `UserData` pointing at our copy);
  extended data is not needed for manifest providers.
- Strings: UTF-16 is decoded lossily (an unpaired surrogate becomes U+FFFD); ANSI strings are decoded as UTF-8
  lossy (exact for ASCII; the code page is not carried in the event).


## M2: Kernel-File (measured and observed on this machine, 2026-12-13)

**Provider setup.** Kernel-File is enabled with FILENAME|FILEIO|OP_END|CREATE|READ|WRITE|DELETE_PATH|RENAME_SETLINK_PATH|
CREATE_NEW_FILE (0x1ff0) **plus an `EVENT_FILTER_TYPE_EVENT_ID` filter-in of ids 10, 11, 12, 14, 15, 16, 24, 26, 27, 28, 30**
(`FILE_EVENT_IDS`). FILEIO (0x20) is the only keyword that carries Close (14) and OperationEnd (24); the id filter is what makes
it affordable. This deliberately changes the table in CLAUDE.md 5.2 ("do not enable FILEIO by default"): FILEIO is never enabled
without the filter (a unit test enforces it).

**Observed event order of a new file (same Irp throughout):** `Create(12)`, `OperationEnd(24)`, `CreateNewFile(30)`,
`OperationEnd(24)`, then Read/Write..., `Close(14)`. CreateNewFile therefore comes AFTER the first End. "New file" is taken from
`IoStatus.Information == FILE_CREATED (2)` on the first End (what 30 would tell us). The Irp address is reused constantly by one
thread, so Irp is only a short-lived correlation key.

**OperationEnd (24).** `Irp` is its first property (a pointer), so the worker peeks at it and drops Ends with no pending Create
before any TDH work (a test checks the layout assumption against the manifest). `Status` is an NTSTATUS; error severity
(top two bits set) also means no Close will come for that FileObject, so the table entry is dropped at once.

**Paths.** `FileName` of Create is a full NT path; `FilePath` of RenamePath is the NEW path (old path comes from the FileObject
table); `FilePath` of DeletePath is the file being deleted. Directory opens carry a trailing backslash.

**IOFlags** is `IRP.Flags` (wdm.h): a plain cached `WriteFile` showed 0x60a00 (WRITE_OPERATION|DEFER_IO_COMPLETION|0x60000),
a `FlushFileBuffers` write showed 0x60043 (NOCACHE 0x1 | PAGING_IO 0x2 | SYNCHRONOUS_PAGING_IO 0x40), a read 0x60900. We report
`paging` for 0x2 and `no_cache` for 0x1. Own-process application writes ARE visible (they are not only lazy-writer paging I/O).

**Cost of the filter (debug build, 10 s runs, wall-clock-looped file workload, 2 runs each, nothing printed, `-p __none__`):**

| variant | ETW file events / 10 s | share that is OperationEnd | CPU of spyglass | peak working set | lost / dropped |
|---|---|---|---|---|---|
| `full` (ids incl. 24) | 40 564 - 44 585 | 48 % (all dropped before TDH) | 0.28 - 0.34 s | 18.6 - 18.9 MB | 0 / 0 |
| `no-status` (ids without 24) | 15 643 - 51 434 | 0 % | 0.23 - 0.81 s | 18.8 - 19.0 MB | 0 / 0 |
| `none` (FILEIO, no id filter) | 52 514 - 67 351 | 36 - 37 % | 0.23 - 0.34 s | 18.6 - 18.7 MB | 0 / 0 |

Caveats: the workload is a time-boxed loop, so event counts differ between runs (a faster run does more iterations); two runs per
variant are not statistics; this is the debug build (the 15 MB RAM goal is measured on release in M5). What the numbers do support:
OperationEnd is about half of the delivered file events, the pre-decode drop keeps TDH work to the other half, spyglass used about
3 % of one core in the `full` variant, and no run lost events or dropped from the channel. How much the id filter itself removes
versus `none` is NOT quantified: the workload varies between runs more than the effect (44.6k/40.6k vs 52.5k/67.4k events), so
a controlled comparison (fixed-size workload, e.g. a replayed file list) is left for the M5 benchmark. No flag was needed for
the status.

**Tables.** `FileObject` and `FileKey` maps are capped at 50 000 entries each (oldest first), paths are interned (`Arc<str>`),
tombstones (Close for an unknown object, 10 s TTL, cap 10 000) stop a late-delivered older Create from resurrecting a closed
object, pending creates time out after 5 s (`status: null`). `--stats` prints all table sizes. The table holds the open files of EVERY process (the process filter applies only when printing), so the object count at the end of
a run is the number of files opened during the run that are still open, not zero. Bookkeeping is verified on live data: in the
300-file test, `added 23 719 = closed 15 683 + forgotten 7 709 (failed creates) + 327 still open`, with 0 cap evictions
(`--stats` prints `added/closed/forgotten` for this check).

**Known limits.** Real-time ETW can reorder events across per-CPU buffers: a Read/Write that arrives before its Create is
reported `unresolved` (never guessed); an OperationEnd that arrives before its Create is dropped and the Create is then reported
with `status: null` after the timeout. Directory enumeration, QueryInformation, SetInformation and FSCTL are not delivered.

**Emission order.** A Create is emitted when its OperationEnd arrives (or after the 5 s timeout) but carries the timestamp of the
operation's start, so the stream is NOT strictly ordered by `ts`; consumers that need an order must sort. Deletes through
`FILE_DELETE_ON_CLOSE` (cmd's `del`, `DeleteFile`) produce no DeletePath event: they are reported as `Delete` with
`detail.via = "delete_on_close"` when that FileObject is closed (the file is really gone only if no other handle keeps it).

**TDH robustness (found by a flaky test).** `TdhEnumerateManifestProviderEvents` and `TdhGetEventInformation` can answer
`ERROR_INSUFFICIENT_BUFFER` again on the second call when the required size changed in between (provider manifests are loaded
lazily and other threads may do the same). The two-call protocol is therefore a retry loop (8 attempts), and the schema cache
stores a failure only for a definitive `ERROR_NOT_FOUND`; any other error is retried on the next event of that kind.


## M3: Kernel-Registry (observed and measured on this machine, 2026-12-13)

**Setup.** Mask 0x7301 (CreateKey, OpenKey, DeleteKey, SetValueKey, DeleteValueKey, CloseKey), level 4, no id filter. The provider is
enabled only when `reg` is in `--ops` (likewise `file`); Kernel-Process (PROCESS keyword) is always on because its Start events name the
processes of every other event.

**What the raw events really contain** (diagnostic test `dump_raw_registry_sequence`):
- Every event carries its own `Status`; no OperationEnd correlation is needed.
- `BaseName` and `KeyName` are EMPTY in practice (Close, DeleteKey, SetValue, DeleteValue, even Open). A key is named only by the
  relative open that created its `KeyObject`; every later event resolves through a `KeyObject -> path` table.
- `CapturedData` / `PreviousData` are EMPTY (`CapturedDataSize = 0` although `DataSize` is 4, 24, 402...), at level 4 and at level 5
  (verbose). `PreviousDataType/Size` are 0 too. So on this build value data and the previous value are NOT available from ETW;
  `--reg-data` decodes whatever the kernel supplies and otherwise reports `data: null, truncated: true`. Only type and size are real.
- One `RegCreateKeyEx(HKCU, "Software\SpyglassTest\Run1")` on a missing path produces: a failed CreateKey of the whole relative path
  (`KeyObject = 0`, `OBJECT_NAME_NOT_FOUND`), then one CreateKey per component (`Software` opened_existing, `SpyglassTest` created, `Run1`
  created). All are reported; the final one carries the success.
- Registry symbolic links (`CurrentControlSet`) show as opens with `Status 0x104` (REPARSE) or `0x368` (REPARSE_GLOBAL) and
  `KeyObject = 0`, followed by the real open. They are reported with those names (0x104 is STATUS_REPARSE; 0x368 is read as
  STATUS_REPARSE_GLOBAL from ntstatus.h, not independently verified).
- A process' `HKCU` root appears as an absolute open of `\REGISTRY\USER\<SID>` the first time that process uses it; later relative
  opens chain from that `KeyObject`. Absolute opens use `BaseObject = \REGISTRY` (a global object) and a name that may be spelled
  `\Registry\Machine\...` or `\REGISTRY\MACHINE\...`; matching is case-insensitive.

**Paths.** `\REGISTRY\MACHINE\X -> HKLM\X`; the current user's SID (from the process token) -> `HKCU`; `<SID>_Classes ->
HKCU\Software\Classes`; other SIDs -> `HKU\<SID>`; app hives (`\REGISTRY\A\...`) unchanged.

**Limit (honest).** A key opened BEFORE the trace started is never named by any later event, so opens relative to it are reported
`unresolved` with `detail.relative_name` and `detail.base_object` (never guessed), and so are later SetValue/DeleteKey on keys opened
that way. Fresh short-lived processes (reg.exe) are mostly resolvable (14 of 518 events unresolved in the CLI test); long-lived
processes with cached `HKCU`/`HKLM` handles are the worst case. A registry rundown (post-MVP backlog) would fix it.

**WOW64 (observed).** `C:\Windows\SysWOW64\reg.exe add HKLM\Software\SpyglassTest` is reported as
`HKLM\SOFTWARE\WOW6432Node\SpyglassTest`: the kernel already carries the redirected path, nothing to translate. The key name casing
comes from the kernel (`SOFTWARE`), not from the caller; compare case-insensitively.

**Cost (debug build, 10 s runs, 2 runs each, nothing printed, `-p __none__`, workload = a PowerShell loop reading the registry as fast
as it can, which is an extreme case):**

| `--ops` | registry events / 10 s | spyglass CPU | peak working set | channel drops (of forwarded) | ETW lost |
|---|---|---|---|---|---|
| `proc` (registry provider OFF) | 0 | 0.08 - 0.09 s | 17.7 MB | 0 | 0 |
| `proc,reg` | 595 186 - 605 224 | 6.22 - 6.92 s | 39.0 - 40.7 MB | 60 207 and 81 813 | 0 |
| `reg` | 553 731 - 592 437 | 5.75 - 6.13 s | 37.4 - 38.7 MB | 35 488 and 100 665 | 0 |

So enabling the registry provider costs about 60 000 events/s under this workload; the decode thread (about 12 us per event in the debug
build) cannot keep up and the bounded channel drops 6-17 % of the forwarded events (counted in `--stats`, never silent), while ETW itself
lost nothing. Everything is decoded even when `-p` matches nothing, because the process filter currently runs after normalization.
**Pushing the process filter before decoding (CLAUDE.md 5.8, milestone M4) is the fix**: registry and file events of other processes need
no table state. Release-build numbers belong to M5; none of this is a claim about the release build.


## M3 follow-up: release-build registry stress (2026-12-13)

Same workload as the debug table above (a PowerShell loop reading the registry as fast as it can, an extreme case), release build
(`cargo build --release`, fat LTO), 10 s per run, 2 runs per row; "decode" is the measured time inside `Worker::handle` per event
(TDH decode + normalize + filter), CPU is the whole spyglass process (callback + decode + output).

| variant | registry events/s | decode us/event | CPU / 10 s | peak RAM | channel drops (of forwarded) | peak queue |
|---|---|---|---|---|---|---|
| `-o reg` (prints JSON, ~75-99 MB out) cap 65 536 | 58 328 / 55 258 | 3.87 / 3.90 | 2.00 / 2.06 s | 37.8 / 40.2 MB | 104 190 (17.3 %) / 75 336 (13.2 %) | n/a |
| `-o reg -p __none__` cap 65 536 | 58 707 / 60 588 | 2.01 / 1.99 | 1.13 / 1.23 s | 36.7 / 41.7 MB | 39 265 (6.6 %) / 126 763 (20.5 %) | n/a |
| `-o reg -p __none__` cap 65 536 (second set) | 60 154 / 65 393 | 2.13 / 1.73 | 1.39 / 1.13 s | 37.2 / 41.7 MB | 74 540 (12.1 %) / 78 988 (12.0 %) | 65 537 (= cap) |
| `-o reg -p __none__` cap 1 048 576 | 64 866 / 57 173 | 1.74 / 1.94 | 1.25 / 1.33 s | 149.2 / 145.0 MB | 0 / 0 | 137 311 / 111 555 |
| `-o reg` (prints) cap 1 048 576 | 62 864 / 54 536 | 2.91 / 3.94 | 2.13 / 2.42 s | 148.1 / 143.5 MB | 0 / 0 | 141 838 / 105 073 |

ETW itself lost 0 events in every run.

What this shows (and what it does not):
- The decode thread is NOT the bottleneck: it is busy 1.0-2.3 s of 10 s (10-23 %), i.e. it could handle roughly 250-500k events/s
  in the release build against the observed 55-65k/s. The debug build needed about 12 us/event; release needs 2-4.
- The drops come from BURSTS: ETW hands events to the consumer in clumps (per-CPU buffers are merged in timestamp order), the queue
  peaks at 105k-142k events (about twice the 65 536-slot channel) and the `try_send` of the callback fails during the burst even
  though the consumer is mostly idle. With capacity 1 048 576 there were 0 drops in 4 of 4 runs.
- A big `bounded` crossbeam channel is not free: it allocates its slots up front, so RAM went from about 40 MB to about 145-149 MB
  with 1 048 576 slots. The capacity must therefore come from a structure that allocates on demand (unbounded queue with an
  in-flight budget), not from a larger bounded channel.
- Printing costs about 2 us/event more (JSON serialization + output) and 0.7-1 s of CPU per 10 s at this rate.
- Not measured: a real `cargo build` workload (M5), other event mixes, longer runs.


## M4: byte-budget queue, filters before decoding, output (2026-12-13)

**Queue.** The bounded crossbeam channel is replaced by `etw_core::queue`: an UNBOUNDED channel plus a BYTE budget (default 64 MB,
hidden `--channel-capacity <MB>`). The callback adds the footprint of each copied event (struct + payload) to an atomic counter before
sending and drops the event, counting it, when the budget would be exceeded; the receiver subtracts on receive. Nothing is allocated
for the queue except what is in flight. `--stats` prints `peak_queue_mb`.

**Process filter before decoding.** On the decode thread, an event whose header PID belongs to a KNOWN process that is not selected
by `-p` (or, with `--children`, not a descendant of a selected one) is skipped before any TDH work. Kernel-Process events are never
skipped (they feed the process table and the tracking set); an unknown PID is decoded (cannot tell). Consequence, documented and
accepted: the file/registry tables learn only from selected processes, so a `FileKey` first named by an unselected process resolves
less often in a selected one (reported `unresolved`, never guessed).

**Release-build stress gate** (the same registry-read loop as before, 10 s runs, 2 runs per row, default 64 MB budget; numbers
of the FINAL binary, after the code-review fixes):

| variant | registry events/s | decode us/event | skipped before decode | CPU / 10 s | peak RAM | peak queue | drops |
|---|---|---|---|---|---|---|---|
| `-o reg -p __none__` | 68 697 / 69 348 | 0.14 / 0.14 (24 / 30 events decoded) | 693 777 / 700 359 | 0.44 / 0.39 s | 35.0 / 34.7 MB | 8.4 / 10.3 MB | **0 / 0** |
| `-o reg -p <the workload's pid>` (prints ~94 MB) | 64 918 / 64 640 | 2.98 / 3.01 | 44 379 / 49 474 | 2.30 / 1.88 s | 41.4 / 44.1 MB | 22.2 / 26.1 MB | **0 / 0** |
| `-o reg` (prints everything, ~101 MB) | 64 616 / 63 986 | 3.17 / 3.17 | 0 | 2.13 / 2.22 s | 44.0 / 42.7 MB | 25.3 / 21.7 MB | **0 / 0** |

(An earlier round on the same code before the review fixes: also 0 drops, 55-61k events/s, 28.7-41.8 MB peak.) Before M4 (65 536-slot
bounded channel, same workload): 7-21 % drops, CPU 1.1-2.1 s, RAM about 40 MB; with a 1 048 576-slot bounded channel: 0 drops but about
145 MB. The byte-budget queue keeps the zero drops at 35-44 MB. ETW lost 0 events in every run. Not measured: a real `cargo build`
workload, runs longer than 10 s, other machines (M5).

**RAM, two numbers (CLAUDE.md M5 note: do not tune the target to fit).** Peak working set of the release build (sampled, 10 s runs):
- idle (all ops enabled, nothing printed, `-p __none__`, desktop at rest, about 4 500 registry events/s): 14.1 / 12.6 MB
  (the working set at exit was 7.5-7.6 MB);
- typical (all ops, JSON printed, desktop at rest, about 4 700-6 000 registry events/s): 16.1 / 15.4 MB (first round: 19.5 / 16.7 MB),
  which is AT or ABOVE the 15 MB target;
- stress peak: 35-44 MB (table above).

**Literal acceptance check:** `spyglass -p notepad.exe -o file --json -d 12 | jq -c .` in Windows PowerShell 5.1: jq exited 0 on all
7 173 lines, the header had `schema_version` 1, Notepad's opens of the temp file were reported with their status. `--children`
(cmd.exe -> ping.exe) shows ping.exe's Start only with the flag; `--path` keeps only matching events; `--output` writes the same
JSONL to a file with no feedback loop and a bad path fails in 68 ms with exit 1 before any session starts.

**Closed pipe.** `spyglass -o proc --json -d 60 | jq -n 'first(inputs)'`: jq exits after one event, spyglass notices the failed write,
runs its normal shutdown (stats printed, exit path Ok), the session is gone, no panic; the pipeline ended in 6 s of a 60 s duration.

**Non-ASCII output through a PowerShell pipe (observed, both versions).** Spyglass writes UTF-8. PowerShell decodes native output with
`[Console]::OutputEncoding` and re-encodes it for the next command with `$OutputEncoding`.

| `spyglass ... \| jq -r .path` with `încercare-ș.txt` | defaults | only `[Console]::OutputEncoding` = UTF-8 | both UTF-8 |
|---|---|---|---|
| PowerShell 7.7.1 (`[Console]::OutputEncoding` ibm850, `$OutputEncoding` utf-8) | corrupted (`├«ncercare-╚Ö`) | correct | correct |
| Windows PowerShell 5.1 (ibm850, `$OutputEncoding` us-ascii) | corrupted (`??ncercare-??`) | corrupted (`?ncercare-?`) | correct |

An earlier note here and in the README claimed PowerShell 7 was fine by default; that was an assumption and the measurement disproves it.
`--output FILE` is byte-exact UTF-8 regardless. Pretty mode on a live console was not tested by me (my runs have redirected output); it is
covered by unit tests (alignment, colors, truncation, unicode, `NO_COLOR` via `anstream`), and Rust's console writer uses `WriteConsoleW`.

**Close/CloseKey logged under another PID (found by a review question, fixed).** With the process filter before decoding, a Kernel-File
`Close` or Kernel-Registry `CloseKey` logged under an unselected PID (System, the cache manager) was skipped, so the selected process'
entry was never evicted. Same file workload (300 files created, read and deleted by a PowerShell script, `-o file`, release build):

| | added | closed | forgotten (failed creates) | still in the table at the end |
|---|---|---|---|---|
| `-p <pid>`, BEFORE the fix (2 runs) | 10 414 / 10 430 | 7 979 / 7 989 | 2 161 / 2 132 | **274 / 309** |
| `-p <pid>`, AFTER the fix (2 runs) | 10 014 / 10 481 | 7 980 / 8 322 | 2 034 / 2 159 | **0 / 0** (15 629 / 8 452 closes evicted without decoding) |
| no `-p`, whole system, BEFORE | 68 151 / 59 002 | 54 480 / 39 824 | 12 431 / 18 785 | 1 240 / 393 |
| no `-p`, whole system, AFTER | 42 477 / 19 898 | 27 438 / 15 180 | 13 576 / 4 700 | 1 463 / 18 |

The invariant `added = closed + forgotten + evictions + remaining` held in every run. The no-`-p` rows vary with what the machine was doing;
they show that the unfiltered path (every Close decoded) was never affected. The fix: a Close/CloseKey of an unselected process is NOT
decoded with TDH but evicted from a raw peek at the object pointer (a test checks the fixed offset against the manifest: `FileObject` is the
2nd pointer of Close v1 and the 3rd of v0, `KeyObject` the 1st of CloseKey); it leaves no tombstone. Known remaining edge: a Close logged
under another PID for an object whose Create has not arrived yet (out-of-order) leaves no tombstone, so a late Create could add it back
until the cap evicts it; and a delete-on-close Delete caused by such a Close is not reported.

**Final binary, same stress runs after the Close fast path** (release, 10 runs: 6 stress + 2 idle + 2 typical): 0 channel drops in all of
them. `-o reg -p __none__`: 63.4-63.9k events/s, CPU 0.27-0.52 s, peak RAM 31.5-32.1 MB, 236 449 CloseKey events evicted without
decoding; `-o reg -p <pid>` and `-o reg`: 57.8-59.6k events/s, CPU 2.5-2.8 s, peak RAM 37.6-40.7 MB. RAM at rest: idle 13.6-13.9 MB peak,
typical (JSON printed) 16.1-17.8 MB peak (the M5 report keeps these two numbers separate from the stress peak and does not adjust the
15 MB target).

## M5.1: FileKey, NameDelete and the process heap (2026-12-13/14; numbers in docs/BENCHMARKS.md sections 9-10)

- **`Create` (12) has no `FileKey`** (checked against the manifest by a test): `FileObject` is its only identity. A key is learned from `NameCreate` (10), or from the first
  Read/Write/DeletePath/RenamePath/SetLinkPath of an object that already resolves. So `FileKey` cannot be reference-counted from the open.
- **`NameDelete` (11): `FileKey` is the first property, a pointer** (manifest test). Under `-p` the events of unselected processes are not decoded; `NameDelete` is handled like `Close`
  (raw peek, eviction), because a key learned by a followed process may be deleted under any PID.
- **Under create/delete churn `NameDelete` rarely finds its key** (burstgen: 13-27 hits against 4,388-7,637 misses, while `NameCreate` adds 11-13k keys in 12 s); at rest it mostly does
  (873 of 898). Keys are then removed only by the cap, hence the smaller cap (16,384; none of 3,207 fallback hits was 16k inserts old).
- **The fallback is a minor path and the real loss is elsewhere**: 0.02-1.6 % of lookups resolve by key, 19-36 % resolve by neither map (files opened before the trace or by processes
  whose names were never seen). Only a file rundown would help.
- **Process heap**: `HeapSummary` showed 8-11 MB committed for 0.2-1.5 MB allocated at idle and after bursts (the allocator keeps freed memory committed). `HeapCompact` once a
  second (queue nearly empty) takes about 14 us per call and lowered the idle commit in one unmatched A/B; it did not change the soak's growth. The remaining growth (+0.16 MB/min of
  private bytes) is outside the process heap and not identified (the ETW session's buffer count was not recorded).
- **`--stats` and `--mem-log` fields**: `process heap (OS view)`, `heap compaction`, `filekey:` counters, the container table (len/cap/estimated bytes) and the busiest second with its
  top processes. `--mem-log` lines are described in `crates/tracer-cli/src/memlog.rs`.

## M8 network (2026-12-16, verified live on this machine with `spyglass -o net --raw`)

**Microsoft-Windows-Kernel-Network** `{7DD42A49-5329-4832-8DFD-43D979153A88}`, keywords IPV4 0x10 / IPV6 0x20. Event ids: TCPv4 10 send, 11 recv, 12 connect attempt, 13 disconnect, 14 retransmit, 15 established (opcode ACCEPT), 16 reconnect, 17 connect failed, 18 copied; TCPv6 = +16 (26,27,28,29,30,31,32,34); UDPv4 42 send / 43 recv, 49 failed; UDPv6 58 / 59. Enabled with an event-id filter {10,11,12,13,15,17,26,27,28,29,31,42,43,58,59} (retransmit and "copied" left out).
Fields (v4 TCP send/recv): `PID size daddr saddr dport sport startime endtime seqnum connid`; UDP has no startime/endtime.
- The HEADER pid is usually System (4): the owner is the payload `PID` (first property, UInt32). The process filter therefore peeks it before decoding.
- IPv4 `daddr/saddr` = UInt32 whose little-endian bytes are the octets; IPv6 = 16 bytes in network order. `dport/sport` are UInt16 in NETWORK byte order (443 appears as 47873): swap.
- For send AND receive, `daddr:dport` is the REMOTE end, `saddr:sport` the local one (seen: recv rows with saddr = 192.168.x.x).
- Connect/close events are rare compared with send/recv (1 each per short curl); a UDP app (Discord) produced ~1000 send + ~1000 recv events in 8 s, hence the per-connection per-second aggregation.
- Only sizes and addresses exist; no payload.

**Microsoft-Windows-DNS-Client** `{1C95126E-7EEA-49A9-A3FE-A378B03DDB4D}`, event 3008 (keywords 0x8000000000000000): `QueryName, QueryType, QueryOptions, QueryStatus, QueryResults`, logged under the ASKING process (header pid). `QueryResults` = `;`-separated, CNAMEs prefixed `type: 5 name`, e.g. `type: 5 www.microsoft.com-c-3.edgekey.net;2.17.117.222;`. Spyglass builds (pid, ip) -> QueryName from it.

## M8 step 2: camera / microphone / location (ConsentStore)

- Windows records the last use per app under `HK(CU|U\<sid>)\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{webcam,microphone,location}\[NonPackaged\]<app>`; values `LastUsedTimeStart` / `LastUsedTimeStop` (REG_QWORD FILETIME). Non-packaged apps carry their path with `#` for `\`; packaged ones are `Publisher.App_hash`.
- Live: a Kernel-Registry `SetValue` of those value names. Value DATA is not provided on this build, so an event only says "started" (Start written) or "stopped" (Stop written). The writes are made by a Windows service (not the app), so they appear only when the capture is not filtered to the app's own PID (watch-all or `reg` ops without a process filter).
- Start-up history: read READ-ONLY (`KEY_READ`, `etw-core/regread.rs`), in use = Start > Stop. Tests use synthetic events and closures only; real values are never touched.

## Names for objects opened before the trace (M9, 2026-12-22)

- Neither the Kernel-Registry nor the Kernel-File manifest (`wevtutil gp ... /ge /gm:true`) has a rundown event or keyword that would list open keys or files. Registry events 16-45 are hive performance events (keyword `0x4000000000000000`).
- The approach written instead (`etw-core/handles.rs`): `NtQuerySystemInformation` class 64 gives every handle with its object address; names come from `NtQueryObject` on a duplicate. Verified without elevation on this machine: entry layout, object type numbers learned from our own handles, NT names of files. Object addresses are zero without `SeDebugPrivilege`.
- VERIFIED elevated on build 26300 (2026-12-22): `KeyObject` and `FileObject` in the events equal those addresses (`tracer-capture/tests/live_rundown.rs`; with the rundown off the same test names nothing).
- Without a process selection a name query usually hangs on some handle (4 of 5 starts), so the rundown runs by default only with `--proc` (BENCHMARKS 33).
- Accepted, not tested: an event older than the snapshot that is delivered after the seed was applied could, only if the object address was reused in between, get or replace the seeded name. The window is ETW's delivery skew.

## Stack traces (M9, verified 2026-12-22)

- `EVENT_ENABLE_PROPERTY_STACK_TRACE` on Kernel-File and Kernel-Registry gives `EVENT_HEADER_EXT_TYPE_STACK_TRACE64` extended data: an 8-byte match id, then return addresses.
- Create/Open, CreateKey, OpenKey, DeleteKey, Delete and Rename came with user frames. Read (15) and Write (16) came with kernel frames only and a non-zero match id (358 of 359 reads, 36 of 47 writes), so they get no `detail.stack`. SetValue got user frames only sometimes (1 of 3).
- In the same run the session also received 63,608 events from Microsoft-Windows-Kernel-EventTracing `{B675EC37-BDB6-4648-BC92-F3FDC74D3CA2}` (opcode 24). Probably they carry the other half of those stacks; not decoded, not verified.
