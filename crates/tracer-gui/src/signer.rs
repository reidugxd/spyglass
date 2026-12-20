//! The Authenticode signer of a program's file (M7.1 step 3, "Program details").
//!
//! Windows signs most of its own files in a CATALOG (a separate signed list of hashes), not inside
//! the file, so a plain `WinVerifyTrust` on the file says "not signed" for notepad.exe. The check
//! therefore tries the embedded signature first and then looks the file's hash up in the catalogs.
//! No revocation check and no UI (`WTD_REVOKE_NONE`); URL retrieval is cache-only
//! (`WTD_CACHE_ONLY_URL_RETRIEVAL`), so an offline machine does not wait for a network timeout. The
//! answer is "who signed it and does the signature verify", not a security verdict.
//! Runs on a worker thread only (it reads the file and talks to the crypto services).
//!
//! This is the second small unsafe module of the GUI crate (the first is `savedialog`): every call
//! is a Win32 API with a documented contract, wrapped in RAII where it opens something.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::Catalog::{
    CATALOG_INFO, CryptCATAdminAcquireContext, CryptCATAdminCalcHashFromFileHandle,
    CryptCATAdminEnumCatalogFromHash, CryptCATAdminReleaseCatalogContext,
    CryptCATAdminReleaseContext, CryptCATCatalogInfoFromContext,
};
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_CATALOG_INFO, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_CATALOG, WTD_CHOICE_FILE,
    WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::core::PCWSTR;

/// "Microsoft Windows (catalog signed)", "Contoso Ltd", "Not signed" or a short reason.
pub fn describe(path: &Path) -> String {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    match verify_file(&wide) {
        Outcome::Signed(name) => format!("{name} (signature verified)"),
        Outcome::BadSignature(code) => format!("Signature present but not valid (0x{code:08X})"),
        Outcome::NotSigned => match verify_catalog(path, &wide) {
            Outcome::Signed(name) => format!("{name} (catalog signature verified)"),
            Outcome::BadSignature(code) => {
                format!("Catalog signature not valid (0x{code:08X})")
            }
            Outcome::NotSigned => "Not signed".to_owned(),
        },
    }
}

enum Outcome {
    Signed(String),
    BadSignature(u32),
    NotSigned,
}

// HRESULTs `WinVerifyTrust` gives for "there is nothing to verify" (as opposed to a bad signature).
const TRUST_E_NOSIGNATURE: u32 = 0x800B_0100;
const TRUST_E_SUBJECT_FORM_UNKNOWN: u32 = 0x800B_0003;
const TRUST_E_PROVIDER_UNKNOWN: u32 = 0x800B_0001;

fn signer_name(data: &WINTRUST_DATA) -> Option<String> {
    // SAFETY: `hWVTStateData` came from a successful WTD_STATEACTION_VERIFY call that has not been
    // closed yet; the provider data and signer structures it points to live until the CLOSE call.
    unsafe {
        let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
        if prov.is_null() {
            return None;
        }
        let sgnr = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
        if sgnr.is_null() || (*sgnr).pasCertChain.is_null() {
            return None;
        }
        let cert = (*(*sgnr).pasCertChain).pCert;
        if cert.is_null() {
            return None;
        }
        let mut buf = [0u16; 256];
        let n = CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut buf));
        (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
    }
}

/// Runs one verification and closes the state: `fill` prepares the union choice.
fn run_trust(data: &mut WINTRUST_DATA) -> Outcome {
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    // SAFETY: `data` is fully initialised by the callers and points at live structures; the same
    // `data` is passed to the CLOSE call below, which releases the state.
    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            std::ptr::from_mut(data).cast(),
        )
    };
    let outcome = if status == 0 {
        Outcome::Signed(signer_name(data).unwrap_or_else(|| "Unknown signer".to_owned()))
    } else if matches!(
        status as u32,
        TRUST_E_NOSIGNATURE | TRUST_E_SUBJECT_FORM_UNKNOWN | TRUST_E_PROVIDER_UNKNOWN
    ) {
        Outcome::NotSigned
    } else {
        Outcome::BadSignature(status as u32)
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: closes the state opened above, with the same data block.
    unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            std::ptr::from_mut(data).cast(),
        );
    }
    outcome
}

fn base_data() -> WINTRUST_DATA {
    WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    }
}

fn verify_file(wide: &[u16]) -> Outcome {
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        ..Default::default()
    };
    let mut data = base_data();
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous = WINTRUST_DATA_0 { pFile: &mut file };
    run_trust(&mut data)
}

/// Closes a catalog admin context.
struct Admin(isize);
impl Drop for Admin {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful `CryptCATAdminAcquireContext`.
        unsafe {
            let _ = CryptCATAdminReleaseContext(self.0, 0);
        }
    }
}

fn verify_catalog(path: &Path, wide: &[u16]) -> Outcome {
    let Ok(file) = std::fs::File::open(path) else {
        return Outcome::NotSigned;
    };
    use std::os::windows::io::AsRawHandle;
    let handle = HANDLE(file.as_raw_handle());
    let mut admin_raw: isize = 0;
    // SAFETY: `admin_raw` is a valid out pointer; a null GUID selects the default subsystem.
    if unsafe { CryptCATAdminAcquireContext(&mut admin_raw, None, Some(0)) }.is_err() {
        return Outcome::NotSigned;
    }
    let admin = Admin(admin_raw);
    let mut hash = [0u8; 64];
    let mut hash_len = hash.len() as u32;
    // SAFETY: `handle` is an open file handle kept alive by `file`; `hash` has `hash_len` bytes.
    let ok = unsafe {
        CryptCATAdminCalcHashFromFileHandle(handle, &mut hash_len, Some(hash.as_mut_ptr()), Some(0))
    };
    if !ok.as_bool() || hash_len == 0 {
        return Outcome::NotSigned;
    }
    let hash = &hash[..hash_len as usize];
    // SAFETY: `admin` is live; `hash` is the file's hash; a null previous catalog starts the walk.
    let cat = unsafe { CryptCATAdminEnumCatalogFromHash(admin.0, hash, Some(0), None) };
    if cat == 0 {
        return Outcome::NotSigned;
    }
    let mut info = CATALOG_INFO {
        cbStruct: size_of::<CATALOG_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cat` is a catalog context from the call above; `info` is initialised with its size.
    let got = unsafe { CryptCATCatalogInfoFromContext(cat, &mut info, 0) };
    let outcome = if got.is_ok() {
        let tag: String = hash.iter().map(|b| format!("{b:02X}")).collect();
        let tag_w: Vec<u16> = tag.encode_utf16().chain(Some(0)).collect();
        let mut ci = WINTRUST_CATALOG_INFO {
            cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
            pcwszCatalogFilePath: PCWSTR(info.wszCatalogFile.as_ptr()),
            pcwszMemberTag: PCWSTR(tag_w.as_ptr()),
            pcwszMemberFilePath: PCWSTR(wide.as_ptr()),
            hMemberFile: handle,
            pbCalculatedFileHash: hash.as_ptr().cast_mut(),
            cbCalculatedFileHash: hash_len,
            ..Default::default()
        };
        let mut data = base_data();
        data.dwUnionChoice = WTD_CHOICE_CATALOG;
        data.Anonymous = WINTRUST_DATA_0 { pCatalog: &mut ci };
        run_trust(&mut data)
    } else {
        Outcome::NotSigned
    };
    // SAFETY: `cat` was returned by the enumeration and is released exactly once.
    unsafe {
        let _ = CryptCATAdminReleaseCatalogContext(admin.0, cat, 0);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_binary_is_reported_as_signed_by_microsoft() {
        // notepad.exe is catalog signed on every supported Windows; cmd.exe likewise.
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let s = describe(&Path::new(&sys).join("System32").join("cmd.exe"));
        assert!(s.contains("Microsoft"), "got: {s}");
        assert!(s.contains("verified"), "got: {s}");
    }

    #[test]
    fn an_unsigned_file_says_so() {
        let p = std::env::temp_dir().join(format!("spyglass-unsigned-{}.exe", std::process::id()));
        std::fs::write(&p, b"MZ not a real program").unwrap();
        let s = describe(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(s, "Not signed");
    }
}

/// What the alert engine needs to know about a signer, from [`describe`]'s text.
pub fn classify(desc: &str) -> tracer_engine::alerts::Signer {
    use tracer_engine::alerts::Signer;
    let d = desc.to_ascii_lowercase();
    if d.starts_with("not signed") || d.contains("not valid") {
        Signer::Unsigned
    } else if d.contains("verified") {
        // Microsoft's own files lower an alert's severity; any other valid signer leaves it alone.
        if d.starts_with("microsoft") {
            Signer::Trusted
        } else {
            Signer::Signed
        }
    } else {
        Signer::Unknown
    }
}

/// Answers "who signed this program" without ever blocking: a path not seen before is queued for a
/// worker thread and reads as `Unknown` until the answer is in (then it is cached for good).
pub struct SignerCache {
    done: std::sync::Mutex<std::collections::HashMap<String, tracer_engine::alerts::Signer>>,
    pending: std::sync::Mutex<std::collections::HashSet<String>>,
    tx: std::sync::mpsc::Sender<String>,
}

impl SignerCache {
    pub fn start() -> std::sync::Arc<SignerCache> {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let cache = std::sync::Arc::new(SignerCache {
            done: Default::default(),
            pending: Default::default(),
            tx,
        });
        let worker = std::sync::Arc::clone(&cache);
        let _ = std::thread::Builder::new()
            .name("signer-cache".into())
            .spawn(move || {
                while let Ok(path) = rx.recv() {
                    // A file that is gone (a self-deleting installer) tells nothing about its signer.
                    let s = if Path::new(&path).exists() {
                        classify(&describe(Path::new(&path)))
                    } else {
                        tracer_engine::alerts::Signer::Unknown
                    };
                    if let Ok(mut d) = worker.done.lock() {
                        d.insert(path.clone(), s);
                    }
                    if let Ok(mut p) = worker.pending.lock() {
                        p.remove(&path);
                    }
                }
            });
        cache
    }

    pub fn lookup(&self, path: &str) -> tracer_engine::alerts::Signer {
        if let Ok(d) = self.done.lock()
            && let Some(s) = d.get(path)
        {
            return *s;
        }
        if let Ok(mut p) = self.pending.lock()
            && p.insert(path.to_owned())
        {
            let _ = self.tx.send(path.to_owned());
        }
        tracer_engine::alerts::Signer::Unknown
    }
}

#[cfg(test)]
mod classify_tests {
    use super::classify;
    use tracer_engine::alerts::Signer;

    #[test]
    fn signer_text_maps_to_the_engine_classes() {
        assert_eq!(
            classify("Microsoft Windows (catalog signature verified)"),
            Signer::Trusted
        );
        assert_eq!(classify("Contoso Ltd (signature verified)"), Signer::Signed);
        assert_eq!(classify("Not signed"), Signer::Unsigned);
        assert_eq!(
            classify("Signature present but not valid (0x80096010)"),
            Signer::Unsigned
        );
        assert_eq!(classify("something unexpected"), Signer::Unknown);
    }
}
