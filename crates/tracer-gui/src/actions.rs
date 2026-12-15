//! Things a context menu does besides filtering (M7.1 step 3): show a file in Explorer, open a key
//! in Regedit, open the shell's properties dialog, search the web, check a hash on VirusTotal.
//!
//! SECURITY RULE: nothing here is ever started elevated. The window may run as administrator (a
//! capture needs it), and a program or web page started from it would inherit that. So every launch
//! goes through [`Launcher`], which REFUSES when this process is elevated and hands the caller the
//! text to show with a Copy button instead. When the process is not elevated, `ShellExecuteExW`
//! runs the target with the same (limited) token we have. There is deliberately no "open file":
//! opening a suspicious file is the one thing this tool must never do for you.
//!
//! Everything that is pure (URL building, hex, regedit path mapping) is tested below; the launches
//! themselves are checked by hand (they open real windows), see the M7.1 report.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

/// What happened to a launch request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launched {
    Started,
    /// Not started; show `text` with a Copy button. `why` is a sentence for the user.
    Refused {
        text: String,
        why: &'static str,
    },
}

pub const ELEVATED_WHY: &str = "Spyglass is running as administrator, so it will not start other programs or web pages for you (they would also run as administrator). Copy this and open it yourself.";

/// The only way to start anything. Remembers whether this process is elevated.
#[derive(Debug, Clone, Copy)]
pub struct Launcher {
    pub elevated: bool,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn shell_execute(verb: &str, file: &str, params: Option<&str>, mask: u32) -> bool {
    let verb = wide(verb);
    let file = wide(file);
    let params = params.map(wide);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: mask,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params
            .as_ref()
            .map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised, its string pointers point into `verb`, `file` and
    // `params`, which outlive the call, and `cbSize` matches the struct.
    unsafe { ShellExecuteExW(&mut info).is_ok() }
}

impl Launcher {
    fn guard(&self, text: &str) -> Option<Launched> {
        self.elevated.then(|| Launched::Refused {
            text: text.to_owned(),
            why: ELEVATED_WHY,
        })
    }

    /// Opens a web page in the default browser.
    pub fn open_url(&self, url: &str) -> Launched {
        if let Some(r) = self.guard(url) {
            return r;
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Launched::Refused {
                text: url.to_owned(),
                why: "Only web addresses are opened from here.",
            };
        }
        if shell_execute("open", url, None, SEE_MASK_NOASYNC) {
            Launched::Started
        } else {
            Launched::Refused {
                text: url.to_owned(),
                why: "Windows could not open the browser.",
            }
        }
    }

    /// Explorer with the file selected (`explorer /select,path`): shows it, never opens it.
    pub fn show_in_explorer(&self, path: &str) -> Launched {
        if let Some(r) = self.guard(path) {
            return r;
        }
        let args = format!("/select,\"{path}\"");
        if shell_execute("open", "explorer.exe", Some(&args), SEE_MASK_NOASYNC) {
            Launched::Started
        } else {
            Launched::Refused {
                text: path.to_owned(),
                why: "Windows could not start Explorer.",
            }
        }
    }

    /// Explorer showing a folder's contents.
    pub fn open_folder(&self, folder: &str) -> Launched {
        if let Some(r) = self.guard(folder) {
            return r;
        }
        let args = format!("\"{folder}\"");
        if shell_execute("open", "explorer.exe", Some(&args), SEE_MASK_NOASYNC) {
            Launched::Started
        } else {
            Launched::Refused {
                text: folder.to_owned(),
                why: "Windows could not start Explorer.",
            }
        }
    }

    /// The shell's own Properties dialog for a file or folder.
    pub fn properties(&self, path: &str) -> Launched {
        if let Some(r) = self.guard(path) {
            return r;
        }
        // The properties verb needs COM on the calling thread and the dialog lives on that thread:
        // this runs on a dedicated worker, which stays parked for 30 s so the dialog is not torn
        // down the moment `ShellExecuteExW` returns.
        // SAFETY: initialises COM on this worker thread only; balanced by `CoUninitialize` below.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let started = shell_execute(
            "properties",
            path,
            None,
            SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
        );
        if started {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
        if com {
            // SAFETY: pairs with the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
        if started {
            Launched::Started
        } else {
            Launched::Refused {
                text: path.to_owned(),
                why: "Windows could not show the properties of this item.",
            }
        }
    }

    /// Regedit on `key` (a "HKLM\..." style path as the table shows it). Regedit opens on the key it
    /// last showed, which it reads from ONE value, `HKCU\Software\Microsoft\Windows\CurrentVersion\
    /// Applets\Regedit\LastKey`; this writes that value (the only registry write Spyglass makes)
    /// and then starts regedit, which asks for administrator rights by itself.
    pub fn open_in_regedit(&self, key: &str) -> Launched {
        if let Some(r) = self.guard(key) {
            return r;
        }
        let Some(last) = regedit_last_key(key) else {
            return Launched::Refused {
                text: key.to_owned(),
                why: "Regedit cannot open this kind of key directly.",
            };
        };
        if !set_regedit_last_key(&last) {
            return Launched::Refused {
                text: key.to_owned(),
                why: "Could not tell Regedit which key to open.",
            };
        }
        if shell_execute("open", "regedit.exe", None, SEE_MASK_NOASYNC) {
            Launched::Started
        } else {
            Launched::Refused {
                text: key.to_owned(),
                why: "Windows could not start Regedit.",
            }
        }
    }
}

fn set_regedit_last_key(value: &str) -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let sub = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Regedit");
    let name = wide("LastKey");
    let data = wide(value);
    // SAFETY: all pointers refer to NUL-terminated UTF-16 buffers alive for the call; the size is
    // the byte length of `data` including its terminator.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
        .is_ok()
    }
}

/// "HKLM\SOFTWARE\x" -> "Computer\HKEY_LOCAL_MACHINE\SOFTWARE\x" (what Regedit's address bar shows).
pub fn regedit_last_key(view_path: &str) -> Option<String> {
    let (root, rest) = view_path.split_once('\\').unwrap_or((view_path, ""));
    let full = match root.to_ascii_uppercase().as_str() {
        "HKLM" => "HKEY_LOCAL_MACHINE",
        "HKCU" => "HKEY_CURRENT_USER",
        "HKU" => "HKEY_USERS",
        "HKCR" => "HKEY_CLASSES_ROOT",
        _ => return None,
    };
    Some(if rest.is_empty() {
        format!("Computer\\{full}")
    } else {
        format!("Computer\\{full}\\{rest}")
    })
}

/// Percent-encodes `s` for a URL query value.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn search_url(text: &str) -> String {
    format!("https://www.google.com/search?q={}", url_encode(text))
}

pub fn virustotal_url(sha256_hex: &str) -> String {
    format!("https://www.virustotal.com/gui/file/{sha256_hex}")
}

/// SHA-256 of a file, streamed (a program can be large). Run it off the UI thread.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The folder part of a path ("C:\a\b.txt" -> "C:\a").
pub fn parent_folder(path: &str) -> Option<&str> {
    path.rsplit_once('\\')
        .map(|(d, _)| d)
        .filter(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regedit_paths_map_roots() {
        assert_eq!(
            regedit_last_key("HKLM\\SOFTWARE\\Microsoft").unwrap(),
            "Computer\\HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft"
        );
        assert_eq!(
            regedit_last_key("HKCU\\Software\\A").unwrap(),
            "Computer\\HKEY_CURRENT_USER\\Software\\A"
        );
        assert_eq!(regedit_last_key("HKU").unwrap(), "Computer\\HKEY_USERS");
        assert!(regedit_last_key("\\REGISTRY\\A\\B").is_none());
    }

    #[test]
    fn urls_are_encoded_and_the_hash_is_the_only_thing_in_the_virustotal_one() {
        assert_eq!(url_encode("a b&c"), "a%20b%26c");
        assert_eq!(url_encode("é"), "%C3%A9");
        assert_eq!(
            virustotal_url("abc"),
            "https://www.virustotal.com/gui/file/abc"
        );
        assert!(search_url("C:\\x y").starts_with("https://www.google.com/search?q=C%3A%5Cx%20y"));
    }

    #[test]
    fn sha256_matches_the_known_vector() {
        let dir = std::env::temp_dir().join(format!("spyglass-hash-{}", std::process::id()));
        std::fs::write(&dir, b"abc").unwrap();
        let h = sha256_file(&dir).unwrap();
        let _ = std::fs::remove_file(&dir);
        assert_eq!(
            h,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn an_elevated_launcher_refuses_everything_and_returns_the_text_to_copy() {
        let l = Launcher { elevated: true };
        for r in [
            l.open_url("https://example.com"),
            l.show_in_explorer("C:\\a.txt"),
            l.open_folder("C:\\"),
            l.properties("C:\\a.txt"),
            l.open_in_regedit("HKCU\\Software"),
        ] {
            assert!(matches!(r, Launched::Refused { why, .. } if why == ELEVATED_WHY));
        }
    }

    #[test]
    fn a_non_elevated_launcher_still_refuses_anything_that_is_not_a_web_address() {
        let l = Launcher { elevated: false };
        assert!(matches!(
            l.open_url("file:///C:/Windows/System32/calc.exe"),
            Launched::Refused { .. }
        ));
    }

    #[test]
    fn parent_folders() {
        assert_eq!(parent_folder("C:\\a\\b.txt"), Some("C:\\a"));
        assert_eq!(parent_folder("b.txt"), None);
    }
}
