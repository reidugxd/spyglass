//! Read-only registry access (M8 step 2: the Windows camera/microphone/location history).
//! Only `KEY_READ` is ever requested, so nothing here can modify a key.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD,
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR};

/// Which hive to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by RegOpenKeyExW and is closed exactly once here.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open(hive: Hive, path: &str) -> Option<Key> {
    let root = match hive {
        Hive::CurrentUser => HKEY_CURRENT_USER,
        Hive::LocalMachine => HKEY_LOCAL_MACHINE,
    };
    let w = wide(path);
    let mut k = HKEY::default();
    // SAFETY: `w` is NUL-terminated and outlives the call; `k` is a valid out-pointer; read-only access.
    let rc = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut k) };
    (rc == ERROR_SUCCESS).then_some(Key(k))
}

/// Names of the subkeys of `path` (empty when the key does not exist).
pub fn subkeys(hive: Hive, path: &str) -> Vec<String> {
    let Some(key) = open(hive, path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for index in 0u32.. {
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        // SAFETY: `buf`/`len` describe a valid writable buffer; the other pointers are optional (None).
        let rc = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    out
}

/// A REG_QWORD value, `None` when the key or value is missing or of another type.
pub fn qword(hive: Hive, path: &str, name: &str) -> Option<u64> {
    let key = open(hive, path)?;
    let n = wide(name);
    let mut data = 0u64;
    let mut size = 8u32;
    // SAFETY: `data`/`size` describe an 8-byte writable buffer; `n` is NUL-terminated.
    let rc = unsafe {
        RegGetValueW(
            key.0,
            PCWSTR::null(),
            PCWSTR(n.as_ptr()),
            RRF_RT_REG_QWORD,
            None,
            Some(&mut data as *mut u64 as *mut _),
            Some(&mut size),
        )
    };
    (rc == ERROR_SUCCESS).then_some(data)
}

/// A REG_DWORD value, `None` when the key or value is missing or of another type.
pub fn dword(hive: Hive, path: &str, name: &str) -> Option<u32> {
    let key = open(hive, path)?;
    let n = wide(name);
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: `data`/`size` describe a 4-byte writable buffer; `n` is NUL-terminated.
    let rc = unsafe {
        RegGetValueW(
            key.0,
            PCWSTR::null(),
            PCWSTR(n.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    (rc == ERROR_SUCCESS).then_some(data)
}
