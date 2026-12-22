//! Small Win32 helpers the engine needs: process snapshot and NT-path -> DOS-path mapping.
//! They live here so that all FFI stays in `etw-core`.

use crate::error::{Error, Result};
use windows::Win32::Foundation::{CloseHandle, ERROR_BAD_LENGTH, FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, PROCESSENTRY32W,
    Process32FirstW, Process32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{
    GetProcessHeap, GetProcessHeaps, HEAP_FLAGS, HEAP_SUMMARY, HeapCompact, HeapSummary,
    MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, VirtualQuery,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{PCWSTR, PWSTR};

/// RAII wrapper: closes the handle on drop.
pub(crate) struct OwnedHandle(pub(crate) HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the wrapped handle is valid, owned by this value and closed exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn win32(api: &'static str, e: &windows::core::Error) -> Error {
    Error::Win32 {
        api,
        code: e.code().0 as u32,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub ppid: u32,
    /// Image file name, e.g. `notepad.exe`.
    pub name: String,
    /// Full Win32 path, if the process could be opened.
    pub path: Option<String>,
    /// Creation time as FILETIME ticks (0 if unknown).
    pub create_time: u64,
}

fn open_limited(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: plain FFI call; the returned handle is wrapped for closing.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .ok()
        .map(OwnedHandle)
}

/// Full Win32 image path of a process, if it can be queried.
pub fn process_image_path(pid: u32) -> Option<String> {
    let h = open_limited(pid)?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has `len` writable u16s and `h.0` is a live query-limited handle.
    unsafe {
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Creation time of a process as FILETIME ticks.
pub fn process_create_time(pid: u32) -> Option<u64> {
    let h = open_limited(pid)?;
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all four out-pointers are valid locals; `h.0` is a live handle.
    unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) }.ok()?;
    Some((u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
}

/// Snapshot of every running process (Toolhelp), with path and creation time when readable.
pub fn snapshot_processes() -> Result<Vec<ProcessEntry>> {
    // SAFETY: plain FFI call; the handle is wrapped for closing.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map(OwnedHandle)
        .map_err(|e| win32("CreateToolhelp32Snapshot", &e))?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..PROCESSENTRY32W::default()
    };
    let mut out = Vec::new();
    // SAFETY: `entry.dwSize` is set and `snap.0` is a live snapshot handle.
    let mut more = unsafe { Process32FirstW(snap.0, &mut entry) }.is_ok();
    while more {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let pid = entry.th32ProcessID;
        out.push(ProcessEntry {
            pid,
            ppid: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            path: process_image_path(pid),
            create_time: process_create_time(pid).unwrap_or(0),
        });
        // SAFETY: same invariants as for Process32FirstW.
        more = unsafe { Process32NextW(snap.0, &mut entry) }.is_ok();
    }
    Ok(out)
}

/// The modules loaded in `pid` as `(base, size, file name)`; empty if the process cannot be read.
pub fn snapshot_modules(pid: u32) -> Vec<(u64, u64, String)> {
    // ERROR_BAD_LENGTH means the module list changed under the snapshot: documented as "retry".
    let mut attempts = 0;
    let snap = loop {
        attempts += 1;
        // SAFETY: plain FFI call; the handle is wrapped for closing.
        let snap =
            unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
        match snap {
            Err(e) if attempts < 4 && e.code() == ERROR_BAD_LENGTH.to_hresult() => continue,
            other => break other,
        }
    };
    let Ok(snap) = snap.map(OwnedHandle) else {
        return Vec::new();
    };
    let mut entry = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..MODULEENTRY32W::default()
    };
    let mut out = Vec::new();
    // SAFETY: `entry.dwSize` is set and `snap.0` is a live snapshot handle.
    let mut more = unsafe { Module32FirstW(snap.0, &mut entry) }.is_ok();
    while more {
        let len = entry
            .szModule
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szModule.len());
        out.push((
            entry.modBaseAddr as u64,
            u64::from(entry.modBaseSize),
            String::from_utf16_lossy(&entry.szModule[..len]),
        ));
        // SAFETY: same invariants as for Module32FirstW.
        more = unsafe { Module32NextW(snap.0, &mut entry) }.is_ok();
    }
    out
}

/// Memory of this process, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemInfo {
    /// Pages resident right now.
    pub working_set: u64,
    /// Highest working set so far.
    pub peak_working_set: u64,
    /// Committed private memory (heap, stacks, ...): what the process holds even if paged out.
    /// Separates "memory we hold" from "memory that is merely resident".
    pub private_bytes: u64,
}

/// Working set (current and peak) and private bytes of this process.
pub fn memory_info() -> Option<MemInfo> {
    let mut c = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..PROCESS_MEMORY_COUNTERS_EX::default()
    };
    // SAFETY: `PROCESS_MEMORY_COUNTERS_EX` begins with a `PROCESS_MEMORY_COUNTERS` (the
    // documented way to ask for `PrivateUsage`); `c.cb` is the size of the larger struct, `c`
    // outlives the call and GetCurrentProcess is a pseudo-handle.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(),
            c.cb,
        )
    }
    .ok()?;
    Some(MemInfo {
        working_set: c.WorkingSetSize as u64,
        peak_working_set: c.PeakWorkingSetSize as u64,
        private_bytes: c.PrivateUsage as u64,
    })
}

/// `true` if a process with this PID exists and has not exited. A process we may not open (access
/// denied) counts as alive.
pub fn process_alive(pid: u32) -> bool {
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain query; a returned handle is owned by `OwnedHandle`, which closes it.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => {
            let h = OwnedHandle(h);
            let mut code = 0u32;
            // SAFETY: `h.0` is a valid process handle with query rights; `code` is a valid out-pointer.
            match unsafe { GetExitCodeProcess(h.0, &mut code) } {
                Ok(()) => code == STILL_ACTIVE,
                Err(_) => true,
            }
        }
        // ERROR_ACCESS_DENIED (5): it exists, we may not look. Anything else (87 = no such pid): gone.
        Err(e) => e.code().0 as u32 & 0xFFFF == 5,
    }
}

/// When this process was created and how much CPU it has used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessTimes {
    /// Creation time as FILETIME ticks (100 ns since 1601, UTC).
    pub created: i64,
    /// Kernel + user CPU time in 100 ns units.
    pub cpu_100ns: u64,
}

impl ProcessTimes {
    /// CPU seconds used so far.
    pub fn cpu_seconds(&self) -> f64 {
        self.cpu_100ns as f64 / 1e7
    }

    /// Wall-clock time since the process was created (the whole startup, loader included).
    pub fn age(&self) -> std::time::Duration {
        const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| (d.as_nanos() / 100) as i64)
            + UNIX_EPOCH_FILETIME;
        std::time::Duration::from_nanos(((now - self.created).max(0) as u64).saturating_mul(100))
    }
}

/// Creation time and CPU time of this process.
pub fn process_times() -> Option<ProcessTimes> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: GetCurrentProcess is a pseudo-handle; the four out-pointers are valid for the call.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Some(ProcessTimes {
        created: ticks(created) as i64,
        cpu_100ns: ticks(kernel) + ticks(user),
    })
}

/// The default process heap (the one Rust's system allocator uses on Windows), in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapInfo {
    /// Bytes handed out and not freed.
    pub allocated: u64,
    /// Bytes the heap has committed from the OS: `committed - allocated` is what the allocator
    /// holds for reuse (free blocks, fragmentation, headers) and has not returned.
    pub committed: u64,
    pub reserved: u64,
}

/// Allocated / committed / reserved bytes of the process heap (`HeapSummary`). It takes the heap
/// lock and walks the heap's segments, so call it about once a second, not per event.
pub fn process_heap_info() -> Option<HeapInfo> {
    // SAFETY: GetProcessHeap has no preconditions; the handle stays valid for the whole process
    // and is not ours to close.
    let heap = unsafe { GetProcessHeap() }.ok()?;
    let mut s = HEAP_SUMMARY {
        cb: size_of::<HEAP_SUMMARY>() as u32,
        ..HEAP_SUMMARY::default()
    };
    // SAFETY: `heap` is the live process heap, `s.cb` is set and `s` outlives the call.
    if !unsafe { HeapSummary(heap, 0, &mut s) }.as_bool() {
        return None;
    }
    Some(HeapInfo {
        allocated: s.cbAllocated as u64,
        committed: s.cbCommitted as u64,
        reserved: s.cbReserved as u64,
    })
}

/// Where the committed memory of this process sits, by VirtualQuery (M5.1: private bytes kept
/// growing while the default heap did not, so the next question is "which kind of memory").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VmSummary {
    /// Committed `MEM_PRIVATE` bytes (heaps, stacks, VirtualAlloc): the private-bytes number.
    pub private: u64,
    /// Committed `MEM_MAPPED` bytes (shared sections; ETW buffers would show here).
    pub mapped: u64,
    /// Committed `MEM_IMAGE` bytes (the exe and DLLs).
    pub image: u64,
    /// Heaps in the process and their summed committed / allocated bytes.
    pub heaps: u32,
    pub heaps_committed: u64,
    pub heaps_allocated: u64,
    /// Largest single committed private region (a big VirtualAlloc shows up here).
    pub largest_private_region: u64,
}

/// Walks the address space with `VirtualQuery` and sums every heap with `HeapSummary`. A few
/// thousand regions: about a millisecond, call it once a second at most.
pub fn vm_summary() -> Option<VmSummary> {
    let mut v = VmSummary::default();
    let mut addr: usize = 0;
    loop {
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: `mbi` is a correctly sized, writable MEMORY_BASIC_INFORMATION that outlives the
        // call; querying an unmapped address is allowed and reports a free region.
        let got = unsafe {
            VirtualQuery(
                Some(addr as *const core::ffi::c_void),
                &mut mbi,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if got == 0 {
            break;
        }
        if mbi.State == MEM_COMMIT {
            let size = mbi.RegionSize as u64;
            if mbi.Type == MEM_PRIVATE {
                v.private += size;
                v.largest_private_region = v.largest_private_region.max(size);
            } else if mbi.Type == MEM_MAPPED {
                v.mapped += size;
            } else if mbi.Type == MEM_IMAGE {
                v.image += size;
            }
        }
        let next = (mbi.BaseAddress as usize).checked_add(mbi.RegionSize);
        match next {
            Some(n) if n > addr => addr = n,
            _ => break,
        }
    }
    let mut handles = [HANDLE::default(); 128];
    // SAFETY: the slice is writable for its whole length; the call fills at most that many handles.
    let n = unsafe { GetProcessHeaps(&mut handles) } as usize;
    v.heaps = n as u32;
    for h in handles.iter().take(n.min(handles.len())) {
        let mut s = HEAP_SUMMARY {
            cb: size_of::<HEAP_SUMMARY>() as u32,
            ..HEAP_SUMMARY::default()
        };
        // SAFETY: `h` came from GetProcessHeaps a moment ago, `s.cb` is set and `s` outlives the call.
        if unsafe { HeapSummary(*h, 0, &mut s) }.as_bool() {
            v.heaps_allocated += s.cbAllocated as u64;
            v.heaps_committed += s.cbCommitted as u64;
        }
    }
    Some(v)
}

/// Asks the process heap to coalesce adjacent free blocks and decommit large free ranges
/// (`HeapCompact`), returning the size of the largest free block. M5.1 measured the heap holding
/// 8-11 MB committed for 0.2-1.5 MB allocated after event bursts: the allocator does not give a
/// burst's memory back by itself. It takes the heap lock for the duration of the call, so call it
/// about once a second at most.
pub fn compact_process_heap() -> Option<usize> {
    // SAFETY: GetProcessHeap has no preconditions; the handle stays valid for the whole process
    // and is not ours to close.
    let heap = unsafe { GetProcessHeap() }.ok()?;
    // SAFETY: `heap` is the live process heap; flags 0 is the documented default.
    let largest = unsafe { HeapCompact(heap, HEAP_FLAGS(0)) };
    (largest != 0).then_some(largest)
}

/// Memory of this process as `(current, peak)` working set in bytes.
pub fn working_set_bytes() -> Option<(u64, u64)> {
    memory_info().map(|m| (m.working_set, m.peak_working_set))
}

/// Maps kernel NT paths (`\Device\HarddiskVolume3\...`) to DOS paths (`C:\...`).
#[derive(Debug, Clone, Default)]
pub struct DosDevices {
    /// `(nt device path, "C:")`, longest device path first.
    devices: Vec<(String, String)>,
    system_root: Option<String>,
}

impl DosDevices {
    /// Builds the table with `QueryDosDeviceW` for A: to Z:.
    pub fn load() -> Self {
        let mut pairs = Vec::new();
        for letter in b'A'..=b'Z' {
            let drive = format!("{}:", char::from(letter));
            let wide: Vec<u16> = drive.encode_utf16().chain(std::iter::once(0)).collect();
            let mut buf = vec![0u16; 1024];
            // SAFETY: `wide` is NUL-terminated and `buf` is a writable slice for the call.
            let n = unsafe { QueryDosDeviceW(PCWSTR(wide.as_ptr()), Some(&mut buf)) } as usize;
            if n == 0 {
                continue;
            }
            // The result is a multi-string; the first entry is the current mapping.
            let first = buf[..n].split(|&c| c == 0).next().unwrap_or(&[]);
            if !first.is_empty() {
                pairs.push((String::from_utf16_lossy(first), drive));
            }
        }
        Self::from_pairs(pairs, std::env::var("SystemRoot").ok())
    }

    pub fn from_pairs(mut pairs: Vec<(String, String)>, system_root: Option<String>) -> Self {
        pairs.sort_by_key(|(dev, _)| std::cmp::Reverse(dev.len()));
        Self {
            devices: pairs,
            system_root,
        }
    }

    /// Rewrites an NT path to a DOS/UNC path; returns the input unchanged if nothing matches.
    pub fn to_dos_path(&self, nt: &str) -> String {
        if let Some(rest) = nt.strip_prefix(r"\??\") {
            return match strip_prefix_ci(rest, r"UNC\") {
                Some(unc) => format!(r"\\{unc}"),
                None => rest.to_owned(),
            };
        }
        if let (Some(rest), Some(root)) = (
            strip_prefix_ci(nt, r"\SystemRoot"),
            self.system_root.as_deref(),
        ) && (rest.is_empty() || rest.starts_with('\\'))
        {
            return format!("{root}{rest}");
        }
        for (dev, drive) in &self.devices {
            if let Some(rest) = strip_prefix_ci(nt, dev)
                && (rest.is_empty() || rest.starts_with('\\'))
            {
                return format!("{drive}{rest}");
            }
        }
        if let Some(rest) = strip_prefix_ci(nt, r"\Device\Mup\") {
            return format!(r"\\{rest}");
        }
        nt.to_owned()
    }
}

/// ASCII-case-insensitive `strip_prefix` that never slices inside a UTF-8 character.
pub fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> DosDevices {
        DosDevices::from_pairs(
            vec![
                (r"\Device\HarddiskVolume1".into(), "C:".into()),
                (r"\Device\HarddiskVolume10".into(), "D:".into()),
                (
                    r"\Device\LanmanRedirector\;Z:0000000000012345\srv\share".into(),
                    "Z:".into(),
                ),
            ],
            Some(r"C:\Windows".into()),
        )
    }

    #[test]
    fn maps_drive_letters() {
        let t = table();
        assert_eq!(
            t.to_dos_path(r"\Device\HarddiskVolume1\Windows\notepad.exe"),
            r"C:\Windows\notepad.exe"
        );
        assert_eq!(t.to_dos_path(r"\Device\HarddiskVolume1"), "C:");
    }

    #[test]
    fn volume_10_is_not_confused_with_volume_1() {
        let t = table();
        assert_eq!(
            t.to_dos_path(r"\Device\HarddiskVolume10\x.txt"),
            r"D:\x.txt"
        );
        assert_eq!(
            t.to_dos_path(r"\Device\HarddiskVolume100\x.txt"),
            r"\Device\HarddiskVolume100\x.txt"
        );
    }

    #[test]
    fn match_is_case_insensitive() {
        assert_eq!(table().to_dos_path(r"\device\harddiskvolume1\A"), r"C:\A");
    }

    #[test]
    fn nt_object_manager_prefixes() {
        let t = table();
        assert_eq!(t.to_dos_path(r"\??\C:\Users\x"), r"C:\Users\x");
        assert_eq!(
            t.to_dos_path(r"\??\UNC\srv\share\f.txt"),
            r"\\srv\share\f.txt"
        );
        assert_eq!(
            t.to_dos_path(r"\SystemRoot\System32\ntdll.dll"),
            r"C:\Windows\System32\ntdll.dll"
        );
        assert_eq!(t.to_dos_path(r"\SystemRootX\a"), r"\SystemRootX\a");
    }

    #[test]
    fn network_paths() {
        let t = table();
        assert_eq!(
            t.to_dos_path(r"\Device\Mup\srv\share\f.txt"),
            r"\\srv\share\f.txt"
        );
        assert_eq!(
            t.to_dos_path(r"\Device\LanmanRedirector\;Z:0000000000012345\srv\share\a.txt"),
            r"Z:\a.txt"
        );
    }

    #[test]
    fn unknown_and_odd_input_is_returned_unchanged_without_panicking() {
        let t = table();
        for p in [
            "",
            r"\",
            "C:\\already\\dos",
            r"\Device\Unknown\x",
            "日本語パス",
            "é",
        ] {
            assert_eq!(t.to_dos_path(p), p);
        }
    }

    #[test]
    fn working_set_reports_plausible_numbers() {
        let (now, peak) = working_set_bytes().unwrap();
        assert!(now > 1024 * 1024 && peak >= now, "now={now} peak={peak}");
    }

    /// `vm_summary` reads the address space and then the heaps: two reads, not one instant. A test
    /// that grows and shrinks the heap by megabytes in between (the compaction test) can make the
    /// later heap number exceed the earlier private-memory number, which is a property of sampling a
    /// live, concurrently allocating process, not a bug in the sums. Tests that swing the heap hold
    /// this lock, and so does the test that compares the two readings.
    static HEAP_SWINGS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_process_heap_can_be_summarized_and_compacted() {
        let _quiet = HEAP_SWINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The process heap is shared by every test thread, so only properties that other threads
        // cannot change are asserted (no comparisons of sizes before and after).
        let info = process_heap_info().unwrap();
        assert!(info.allocated > 0 && info.committed >= info.allocated);
        assert!(info.reserved >= info.committed);
        let garbage: Vec<Vec<u8>> = (0..20_000).map(|i| vec![i as u8; 200]).collect();
        drop(garbage);
        assert!(compact_process_heap().is_some(), "compaction must work");
        assert!(process_heap_info().is_some());
    }

    #[test]
    fn the_address_space_summary_accounts_for_this_process() {
        let _quiet = HEAP_SWINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let v = vm_summary().unwrap();
        assert!(v.private > 0 && v.image > 0 && v.heaps >= 1);
        assert!(
            v.heaps_committed <= v.private,
            "heap segments are private memory: {v:?}"
        );
        assert!(v.largest_private_region <= v.private);
    }

    #[test]
    fn live_table_has_the_system_drive() {
        let live = DosDevices::load();
        let windir = std::env::var("SystemRoot").unwrap();
        let drive = &windir[..2];
        assert!(
            live.devices
                .iter()
                .any(|(_, d)| d.eq_ignore_ascii_case(drive)),
            "{:?}",
            live.devices
        );
    }

    #[test]
    fn snapshot_contains_this_process_with_path_and_time() {
        let me = std::process::id();
        let snap = snapshot_processes().unwrap();
        let mine = snap
            .iter()
            .find(|p| p.pid == me)
            .expect("own pid in snapshot");
        assert!(
            mine.path
                .as_deref()
                .is_some_and(|p| p.to_lowercase().ends_with(&mine.name.to_lowercase()))
        );
        assert!(mine.create_time > 0);
    }
}
