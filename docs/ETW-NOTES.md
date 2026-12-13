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
