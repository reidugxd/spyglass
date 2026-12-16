//! Starting things WITHOUT administrator rights from an elevated window (M8 step 0.2).
//!
//! The technique (Raymond Chen's "How can I launch an unelevated process from my elevated
//! process"): the desktop's shell (explorer.exe) runs as the normal user. Ask it, through its own
//! COM object (`IShellDispatch2::ShellExecute`, reached through the desktop's shell view), to start
//! the target. The new process is then a child of the unelevated shell and carries ITS token, not
//! ours. Nothing is injected and no token is duplicated.
//!
//! VERIFIED how: `spyglass-gui --selftest-launch` (run from an elevated terminal) starts a harmless
//! helper this way and reads the helper's token integrity level; it must be Medium (see
//! [`integrity_of`]). The result of the last run is in docs/BENCHMARKS.md.
//! Small unsafe module like `savedialog`, `signer` and `crosshair`.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IDispatch, IServiceProvider,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser,
    SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::core::{BSTR, Interface};

/// Starts `file` (a program, a document or an https URL) with the desktop shell's token.
/// `args` are its command-line arguments. Blocks briefly; call it from a worker thread.
pub fn shell_execute_unelevated(file: &str, args: Option<&str>) -> Result<(), String> {
    // SAFETY: COM is initialised for this thread and uninitialised again on every path; the
    // interfaces are owned smart pointers released on drop.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = run(file, args);
        if com {
            CoUninitialize();
        }
        r
    }
}

/// # Safety
/// COM must be initialised on the calling thread.
unsafe fn run(file: &str, args: Option<&str>) -> Result<(), String> {
    let e = |what: &str, err: windows::core::Error| format!("{what}: {err}");
    // SAFETY: plain COM calls on interfaces we created; pointers passed are to live locals.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
            .map_err(|x| e("ShellWindows", x))?;
        let mut hwnd = 0i32;
        let disp: IDispatch = windows
            .FindWindowSW(
                &VARIANT::from(0i32), // CSIDL_DESKTOP
                &VARIANT::default(),
                SWC_DESKTOP,
                &mut hwnd,
                SWFO_NEEDDISPATCH,
            )
            .map_err(|x| e("FindWindowSW", x))?;
        let sp: IServiceProvider = disp.cast().map_err(|x| e("IServiceProvider", x))?;
        let browser: IShellBrowser = sp
            .QueryService(&SID_STopLevelBrowser)
            .map_err(|x| e("QueryService", x))?;
        let view = browser
            .QueryActiveShellView()
            .map_err(|x| e("QueryActiveShellView", x))?;
        let background: IDispatch = view
            .GetItemObject(SVGIO_BACKGROUND)
            .map_err(|x| e("GetItemObject", x))?;
        let folder: IShellFolderViewDual = background
            .cast()
            .map_err(|x| e("IShellFolderViewDual", x))?;
        let app = folder.Application().map_err(|x| e("Application", x))?;
        let shell: IShellDispatch2 = app.cast().map_err(|x| e("IShellDispatch2", x))?;
        let empty = VARIANT::default();
        let params = args.map_or_else(VARIANT::default, |a| VARIANT::from(BSTR::from(a)));
        shell
            .ShellExecute(&BSTR::from(file), &params, &empty, &empty, &empty)
            .map_err(|x| e("ShellExecute", x))
    }
}

/// The integrity level RID of a process (0x2000 = Medium, 0x3000 = High, 0x4000 = System).
pub fn integrity_of(pid: u32) -> Option<u32> {
    // SAFETY: opens the process and its token for query only; both handles are closed below; the
    // buffer is sized by the first call and holds a TOKEN_MANDATORY_LABEL followed by its SID.
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(proc, TOKEN_QUERY, &mut token).is_ok();
        let _ = CloseHandle(proc);
        if !opened {
            return None;
        }
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            len,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let label = &*(buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>());
        let sid = label.Label.Sid;
        let n = *GetSidSubAuthorityCount(sid);
        (n > 0).then(|| *GetSidSubAuthority(sid, u32::from(n) - 1))
    }
}

pub fn integrity_name(rid: u32) -> &'static str {
    match rid {
        0..0x2000 => "Low",
        0x2000..0x3000 => "Medium",
        0x3000..0x4000 => "High",
        _ => "System",
    }
}

/// `--selftest-launch`: starts a harmless helper (a 6 s ping to localhost) through the shell and
/// reports its integrity level. Exit 0 only when it is Medium or lower.
pub fn selftest() -> i32 {
    let me = integrity_of(std::process::id());
    println!(
        "this process: {}",
        me.map_or("unknown", |r| integrity_name(r))
    );
    let before: std::collections::HashSet<u32> = pids_of("PING.EXE");
    if let Err(e) = shell_execute_unelevated("ping.exe", Some("-n 6 127.0.0.1")) {
        println!("launch failed: {e}");
        return 2;
    }
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Some(pid) = pids_of("PING.EXE").difference(&before).next().copied() {
            let rid = integrity_of(pid);
            println!(
                "helper PID {pid}: {}",
                rid.map_or("unknown", |r| integrity_name(r))
            );
            return i32::from(!rid.is_some_and(|r| r < 0x3000));
        }
    }
    println!("the helper never appeared");
    3
}

fn pids_of(name: &str) -> std::collections::HashSet<u32> {
    etw_core::winutil::snapshot_processes()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .map(|p| p.pid)
        .collect()
}
