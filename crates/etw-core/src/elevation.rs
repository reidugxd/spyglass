//! Elevation check: is this process running with an elevated (admin) token?

use crate::error::{Error, Result};
use crate::winutil::OwnedHandle;
use std::ffi::c_void;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation,
    TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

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
    let token = OwnedHandle(raw);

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

/// The user SID of this process' token, as `S-1-5-21-...` (used to recognise `HKCU` in registry paths).
pub fn current_user_sid() -> Result<String> {
    let mut raw = HANDLE::default();
    // SAFETY: GetCurrentProcess is a pseudo-handle; `raw` is a valid out-pointer.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }
        .map_err(|e| win32("OpenProcessToken", &e))?;
    let token = OwnedHandle(raw);

    let mut needed = 0u32;
    // SAFETY: size query with a null buffer; the expected failure only fills `needed`.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return Err(Error::Win32 {
            api: "GetTokenInformation(TokenUser)",
            code: 0,
        });
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` is 8-aligned and at least `needed` bytes long.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        )
    }
    .map_err(|e| win32("GetTokenInformation(TokenUser)", &e))?;
    // SAFETY: the call succeeded, so `buf` starts with an initialised TOKEN_USER.
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    // SAFETY: `Sid` points into `buf`, which outlives this block; GetLengthSid reads the header only.
    let len = unsafe { GetLengthSid(user.User.Sid) } as usize;
    // SAFETY: the SID occupies `len` bytes inside `buf`.
    let bytes = unsafe { std::slice::from_raw_parts(user.User.Sid.0.cast::<u8>(), len) };
    crate::tdh::format_sid(bytes).ok_or(Error::Win32 {
        api: "format_sid",
        code: 0,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn current_user_sid_looks_like_a_sid() {
        let sid = super::current_user_sid().unwrap();
        assert!(
            sid.starts_with("S-1-5-21-") || sid.starts_with("S-1-"),
            "{sid}"
        );
        assert!(sid.split('-').count() >= 4);
    }

    #[test]
    fn elevation_query_succeeds() {
        // Either answer is fine; the call itself must not fail.
        assert!(super::is_elevated().is_ok());
    }
}
