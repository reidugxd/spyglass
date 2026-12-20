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
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s.to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Kind::None),
            "mica" => Some(Kind::Mica),
            "acrylic" => Some(Kind::Acrylic),
            _ => None,
        }
    }

    fn dwm_value(self) -> i32 {
        match self {
            Kind::None => 1,    // DWMSBT_NONE
            Kind::Mica => 2,    // DWMSBT_MAINWINDOW
            Kind::Acrylic => 3, // DWMSBT_TRANSIENTWINDOW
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

/// Sets the backdrop and the dark title bar on our window titled `title`. `Err` carries what
/// failed (an old Windows build answers E_INVALIDARG): the caller then keeps the solid theme.
pub fn apply(title: &str, kind: Kind) -> Result<(), String> {
    let wins = own_windows(title);
    let hwnd = *wins.first().ok_or("window not found")?;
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
        if got != kind.dwm_value() {
            return Err(format!(
                "DWM reports backdrop {got}, wanted {}",
                kind.dwm_value()
            ));
        }
    }
    Ok(())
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

/// The backdrop used when glass is on and nothing else was asked for (chosen from the spike
/// numbers, BENCHMARKS section 31).
pub const DEFAULT_KIND: Kind = Kind::Mica;

/// Whether glass should be on: the setting, then (for Auto) Windows' own preferences.
pub fn decide(
    mode: crate::settings::GlassMode,
    transparency: Option<bool>,
    battery_saver: bool,
) -> bool {
    use crate::settings::GlassMode;
    match mode {
        GlassMode::Off => false,
        GlassMode::On => true,
        GlassMode::Auto => transparency != Some(false) && !battery_saver,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::GlassMode::{Auto, Off, On};

    #[test]
    fn auto_follows_windows_and_the_setting_overrides() {
        assert!(decide(Auto, Some(true), false));
        assert!(decide(Auto, None, false), "unknown = leave it on");
        assert!(
            !decide(Auto, Some(false), false),
            "transparency effects off"
        );
        assert!(!decide(Auto, Some(true), true), "battery saver");
        assert!(decide(On, Some(false), true));
        assert!(!decide(Off, Some(true), false));
    }

    #[test]
    fn kinds_parse() {
        assert_eq!(Kind::parse("Mica"), Some(Kind::Mica));
        assert_eq!(Kind::parse("acrylic"), Some(Kind::Acrylic));
        assert_eq!(Kind::parse("none"), Some(Kind::None));
        assert_eq!(Kind::parse("x"), None);
    }
}
