//! "Pick a window" (M7.1 step 5): the user clicks any window on the desktop and we learn which
//! program owns it. Polls the mouse button and the window under the cursor from a worker thread, so
//! it never blocks the UI and never installs a hook (nothing is injected into other programs).
//! Small, clearly marked unsafe module like `savedialog` and `signer`.

use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetWindowThreadProcessId, WindowFromPoint,
};

pub enum Picked {
    /// The program that owns the clicked window.
    Program {
        name: String,
    },
    Cancelled,
    /// Nothing was clicked within the time limit.
    TimedOut,
}

fn down(vk: i32) -> bool {
    // SAFETY: plain query of the asynchronous key state; no pointers.
    (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
}

fn pid_under_cursor() -> Option<u32> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid out pointer for the call.
    unsafe { GetCursorPos(&mut pt).ok()? };
    // SAFETY: plain calls taking a point / a window handle returned by the previous call.
    let hwnd = unsafe { WindowFromPoint(pt) };
    if hwnd.0.is_null() {
        return None;
    }
    // SAFETY: `hwnd` is a window handle from `WindowFromPoint`; the pid out pointer is valid.
    let top = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let mut pid = 0u32;
    // SAFETY: as above.
    unsafe { GetWindowThreadProcessId(if top.0.is_null() { hwnd } else { top }, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Blocks (up to 30 s) until the next click on any window; `own_pid` (this program) is ignored, so
/// clicking Spyglass itself does nothing. Run it on a worker thread.
pub fn pick(own_pid: u32) -> Picked {
    let t0 = Instant::now();
    // The click that started the picking may still be held.
    while down(i32::from(VK_LBUTTON.0)) {
        std::thread::sleep(Duration::from_millis(15));
    }
    while t0.elapsed() < Duration::from_secs(30) {
        if down(i32::from(VK_ESCAPE.0)) {
            return Picked::Cancelled;
        }
        if down(i32::from(VK_LBUTTON.0)) {
            let pid = pid_under_cursor();
            while down(i32::from(VK_LBUTTON.0)) {
                std::thread::sleep(Duration::from_millis(15));
            }
            match pid {
                Some(p) if p != own_pid => {
                    let name = etw_core::winutil::snapshot_processes()
                        .unwrap_or_default()
                        .into_iter()
                        .find(|e| e.pid == p)
                        .map(|e| e.name);
                    if let Some(name) = name {
                        return Picked::Program { name };
                    }
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Picked::TimedOut
}
