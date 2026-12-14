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
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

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

/// What [`relaunch_elevated`] achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relaunch {
    /// The elevated process was started (the user accepted the UAC prompt).
    Started,
    /// The user declined the UAC prompt.
    Declined,
}

/// Quotes one argument for a Windows command line (`CommandLineToArgvW` rules).
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Starts `exe` with `args` again through the shell's `runas` verb: Windows shows the UAC prompt
/// and, if accepted, runs the new process elevated. Does not wait for it.
pub fn relaunch_elevated(exe: &std::path::Path, args: &[String]) -> Result<Relaunch> {
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params = wide(
        &args
            .iter()
            .map(|a| quote_arg(a))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised with its true size; the three strings are NUL-terminated
    // UTF-16 buffers that live until the call returns (ShellExecuteExW copies what it needs).
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(Relaunch::Started),
        // ERROR_CANCELLED (1223): the UAC prompt was declined.
        Err(e) if e.code().0 as u32 & 0xFFFF == 1223 => Ok(Relaunch::Declined),
        Err(e) => Err(win32("ShellExecuteExW", &e)),
    }
}

#[cfg(test)]
mod quote_tests {
    use super::quote_arg;

    #[test]
    fn plain_arguments_are_left_alone() {
        assert_eq!(quote_arg("--proc"), "--proc");
        assert_eq!(quote_arg("notepad.exe"), "notepad.exe");
    }

    #[test]
    fn spaces_quotes_and_trailing_backslashes_are_quoted() {
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote_arg("C:\\My Dir\\"), "\"C:\\My Dir\\\\\"");
    }
}
