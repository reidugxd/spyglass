//! Elevation check: is this process running with an elevated (admin) token?

use crate::error::{Error, Result};
use std::ffi::c_void;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// RAII wrapper: closes the token handle on drop.
struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid token handle obtained from OpenProcessToken and is
        // closed exactly once, here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn win32(api: &'static str, e: &windows::core::Error) -> Error {
    Error::Win32 {
        api,
        code: e.code().0 as u32,
    }
}

/// Returns `true` if the current process token has `TokenElevation` set.
pub fn is_elevated() -> Result<bool> {
    let mut raw = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing, and `raw`
    // is a valid out-pointer for the duration of the call.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }
        .map_err(|e| win32("OpenProcessToken", &e))?;
    let token = Token(raw);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: the buffer pointer/length describe `elevation`, which outlives the call, and
    // `token.0` is a valid TOKEN_QUERY handle.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    }
    .map_err(|e| win32("GetTokenInformation", &e))?;
    Ok(elevation.TokenIsElevated != 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn elevation_query_succeeds() {
        // Either answer is fine; the call itself must not fail.
        assert!(super::is_elevated().is_ok());
    }
}
