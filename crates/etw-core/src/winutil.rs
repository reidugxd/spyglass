//! Small Win32 helpers the engine needs: process snapshot and NT-path -> DOS-path mapping.
//! They live here so that all FFI stays in `etw-core`.

use crate::error::{Error, Result};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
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

/// Memory of this process as `(current, peak)` working set in bytes.
pub fn working_set_bytes() -> Option<(u64, u64)> {
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..PROCESS_MEMORY_COUNTERS::default()
    };
    // SAFETY: `c.cb` is set and `c` outlives the call; GetCurrentProcess is a pseudo-handle.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) }.ok()?;
    Some((c.WorkingSetSize as u64, c.PeakWorkingSetSize as u64))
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
