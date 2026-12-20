//! Windows 11 system backdrop (Mica / Acrylic) behind a transparent eframe window, plus the
//! read-only system facts that decide whether to use it (M8 step 3.5).
//!
//! The third small unsafe module of the GUI crate (after `savedialog` and `signer`): every call is a
//! documented Win32 API on a window handle of THIS process. Nothing here changes a system setting:
//! the registry is only read, and the backdrop is a property of our own window.

use std::ffi::c_void;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};
use windows::core::BOOL;

/// Which system material sits behind the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    None,
    /// `DWMSBT_MAINWINDOW`: tinted by the wallpaper, cheap (it does not follow windows behind).
    Mica,
    /// `DWMSBT_TRANSIENTWINDOW`: blurs what is behind the window.
    Acrylic,
    /// Acrylic blur with our own low tint through `SetWindowCompositionAttribute`
    /// (`ACCENT_ENABLE_ACRYLICBLURBEHIND`). UNDOCUMENTED: see [`strong`].
    Strong,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s.to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Kind::None),
            "mica" => Some(Kind::Mica),
            "acrylic" => Some(Kind::Acrylic),
            "strong" => Some(Kind::Strong),
            _ => None,
        }
    }

    fn dwm_value(self) -> i32 {
        match self {
            Kind::None | Kind::Strong => 1, // DWMSBT_NONE (Strong blurs through the accent policy)
            Kind::Mica => 2,                // DWMSBT_MAINWINDOW
            Kind::Acrylic => 3,             // DWMSBT_TRANSIENTWINDOW
        }
    }
}

unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: `l` is the address of the `Vec<HWND>` passed by `own_windows`, alive for the call.
    let v = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
    let mut pid = 0u32;
    // SAFETY: plain query on a window handle given by EnumWindows.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    // SAFETY: plain queries.
    if pid == unsafe { GetCurrentProcessId() } && unsafe { IsWindowVisible(h) }.as_bool() {
        v.push(h);
    }
    BOOL::from(true)
}

/// The visible top-level windows of this process whose title is `title`.
fn own_windows(title: &str) -> Vec<HWND> {
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: the callback only touches the vector whose address is passed, which outlives the call.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<HWND> as isize)) };
    found
        .into_iter()
        .filter(|&h| {
            let mut buf = [0u16; 128];
            // SAFETY: `buf` is a valid writable buffer of the stated length.
            let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
            String::from_utf16_lossy(&buf[..n.min(buf.len())]) == title
        })
        .collect()
}

/// The first visible window of this process titled `title`.
pub fn own_window(title: &str) -> Option<HWND> {
    own_windows(title).into_iter().next()
}

/// Whether our window is minimized (asked from any thread: a minimized window draws no frames, so
/// the UI itself cannot say).
pub fn is_minimized(title: &str) -> bool {
    // SAFETY: plain query on a window handle of this process.
    own_window(title).is_some_and(|h| unsafe { IsIconic(h) }.as_bool())
}

/// The error of [`apply`] while the window does not exist yet (the first frames): just retry.
pub const WINDOW_NOT_FOUND: &str = "window not found";

/// Sets the backdrop and the dark title bar on our window titled `title`. `Err` carries what
/// failed (an old Windows build answers E_INVALIDARG): the caller then keeps the solid theme.
pub fn apply(title: &str, kind: Kind) -> Result<(), String> {
    let wins = own_windows(title);
    let hwnd = *wins.first().ok_or(WINDOW_NOT_FOUND)?;
    let dark: i32 = 1;
    // SAFETY: `hwnd` is our own live window; the attribute value points at a 4-byte int that
    // outlives the call, and the size passed is 4.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            4,
        );
        let v = kind.dwm_value();
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &v as *const i32 as *const c_void,
            4,
        )
        .map_err(|e| format!("DWMWA_SYSTEMBACKDROP_TYPE: {e}"))?;
        // Let the material show through the whole client area.
        // SAFETY (continued): `m` is a plain struct passed by reference for the call.
        let m = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        DwmExtendFrameIntoClientArea(hwnd, &m)
            .map_err(|e| format!("DwmExtendFrameIntoClientArea: {e}"))?;
        // Read it back: DWM must report the material we asked for.
        let mut got: i32 = -1;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &mut got as *mut i32 as *mut c_void,
            4,
        )
        .map_err(|e| format!("read back: {e}"))?;
        if kind == Kind::Strong {
            strong(hwnd, STRONG_TINT_ARGB)?;
        } else if kind == Kind::None {
            let _ = strong_off(hwnd);
        }
        if got != kind.dwm_value() {
            return Err(format!(
                "DWM reports backdrop {got}, wanted {}",
                kind.dwm_value()
            ));
        }
    }
    Ok(())
}

/// The tint of the Strong material, 0xAARRGGBB: our navy at about 34 %. Low on purpose: the blurred
/// desktop must read clearly through it; text never sits directly on it (it sits on cards).
pub const STRONG_TINT_ARGB: u32 = 0x57_0A_12_24;

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    /// ABGR.
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct CompositionAttribData {
    attrib: u32,
    data: *mut c_void,
    size: usize,
}

type SetWca = unsafe extern "system" fn(HWND, *mut CompositionAttribData) -> i32;

/// `SetWindowCompositionAttribute` from user32, looked up at run time. It is NOT documented by
/// Microsoft: it can change or disappear in any Windows update, so it is only an option (Frosted
/// glass: Strong), it is looked up instead of linked, and any failure becomes an `Err` that makes the
/// caller fall back to the documented Acrylic. It has worked since Windows 10 1803.
fn set_wca() -> Option<SetWca> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};
    // SAFETY: loading user32 (already loaded in every GUI process) and looking up one export by name.
    unsafe {
        let m = LoadLibraryW(w!("user32.dll")).ok()?;
        let p = GetProcAddress(m, PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()))?;
        // SAFETY (transmute): the export has exactly this signature on every Windows version that
        // has it (BOOL WINAPI SetWindowCompositionAttribute(HWND, WINDOWCOMPOSITIONATTRIBDATA*)).
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            SetWca,
        >(p))
    }
}

fn accent(hwnd: HWND, state: u32, argb: u32) -> Result<(), String> {
    let f = set_wca().ok_or("SetWindowCompositionAttribute is not available")?;
    // The API wants ABGR.
    let abgr =
        (argb & 0xFF00_0000) | ((argb & 0xFF) << 16) | (argb & 0xFF00) | ((argb >> 16) & 0xFF);
    let mut p = AccentPolicy {
        state,
        flags: 0,
        gradient_color: abgr,
        animation_id: 0,
    };
    let mut d = CompositionAttribData {
        attrib: 19, // WCA_ACCENT_POLICY
        data: &mut p as *mut AccentPolicy as *mut c_void,
        size: size_of::<AccentPolicy>(),
    };
    // SAFETY: `hwnd` is our own window; `d` points at `p`, both alive for the call, with the sizes
    // the API expects.
    let ok = unsafe { f(hwnd, &mut d) };
    if ok == 0 {
        Err("SetWindowCompositionAttribute refused the accent policy".into())
    } else {
        Ok(())
    }
}

fn strong(hwnd: HWND, tint_argb: u32) -> Result<(), String> {
    accent(hwnd, 4, tint_argb) // ACCENT_ENABLE_ACRYLICBLURBEHIND
}

fn strong_off(hwnd: HWND) -> Result<(), String> {
    accent(hwnd, 0, 0) // ACCENT_DISABLED
}

/// Windows' "Transparency effects" setting (read-only). `None` when it cannot be read.
pub fn transparency_enabled() -> Option<bool> {
    use etw_core::regread::{Hive, dword};
    dword(
        Hive::CurrentUser,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "EnableTransparency",
    )
    .map(|v| v != 0)
}

/// Battery saver is on (read-only): glass costs GPU, so the solid theme is kinder then.
pub fn battery_saver() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: `s` is a valid out-pointer for the call.
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.SystemStatusFlag == 1
}

/// Windows' "Show animations" setting (read-only); true when it cannot be read.
pub fn animations_enabled() -> bool {
    let mut on = BOOL::from(true);
    // SAFETY: for SPI_GETCLIENTAREAANIMATION `pvParam` points at a BOOL, which `on` is.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut BOOL as *mut c_void),
            Default::default(),
        )
    };
    ok.is_err() || on.as_bool()
}

/// The material to use: the choice, unless Windows says no (transparency effects off, battery saver).
pub fn decide(
    choice: crate::settings::Frost,
    transparency: Option<bool>,
    battery_saver: bool,
) -> Kind {
    use crate::settings::Frost;
    if transparency == Some(false) || battery_saver {
        return Kind::None;
    }
    match choice {
        Frost::Off => Kind::None,
        Frost::Mica => Kind::Mica,
        Frost::Acrylic => Kind::Acrylic,
        Frost::Strong => Kind::Strong,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_used_unless_windows_says_no() {
        use crate::settings::Frost::*;
        assert_eq!(decide(Acrylic, Some(true), false), Kind::Acrylic);
        assert_eq!(
            decide(Strong, None, false),
            Kind::Strong,
            "unknown = leave it on"
        );
        assert_eq!(decide(Mica, Some(true), false), Kind::Mica);
        assert_eq!(decide(Off, Some(true), false), Kind::None);
        assert_eq!(
            decide(Acrylic, Some(false), false),
            Kind::None,
            "transparency effects off"
        );
        assert_eq!(
            decide(Strong, Some(true), true),
            Kind::None,
            "battery saver"
        );
    }

    #[test]
    fn kinds_parse() {
        assert_eq!(Kind::parse("Mica"), Some(Kind::Mica));
        assert_eq!(Kind::parse("acrylic"), Some(Kind::Acrylic));
        assert_eq!(Kind::parse("strong"), Some(Kind::Strong));
        assert_eq!(Kind::parse("none"), Some(Kind::None));
        assert_eq!(Kind::parse("x"), None);
    }
}
