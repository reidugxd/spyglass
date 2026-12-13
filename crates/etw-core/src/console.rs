//! Console control events (Ctrl+C, Ctrl+Break, console close, logoff, shutdown).
//!
//! The handler only flips an atomic flag; the main loop polls it and unwinds normally so
//! that every guard drops. For close/logoff/shutdown, Windows kills the process shortly
//! after the handler returns, so the handler waits (bounded) for cleanup to finish.

use crate::error::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    SetConsoleCtrlHandler,
};
use windows::core::BOOL;

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static CLEANUP_DONE: AtomicBool = AtomicBool::new(false);

/// Windows allows roughly 5 s for close events; stay below that.
const CLOSE_WAIT: Duration = Duration::from_millis(4500);

unsafe extern "system" fn handler(ctrl_type: u32) -> BOOL {
    match ctrl_type {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => {
            SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
            BOOL(1)
        }
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
            SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + CLOSE_WAIT;
            while !CLEANUP_DONE.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            BOOL(1)
        }
        _ => BOOL(0),
    }
}

/// Installs the process-wide console handler.
pub fn install_ctrl_handler() -> Result<()> {
    // SAFETY: `handler` is a valid `extern "system"` routine with static lifetime and does
    // nothing but touch atomics and sleep.
    unsafe { SetConsoleCtrlHandler(Some(handler), true) }.map_err(|e| Error::Win32 {
        api: "SetConsoleCtrlHandler",
        code: e.code().0 as u32,
    })
}

/// `true` once Ctrl+C / Ctrl+Break / close / logoff / shutdown was received.
pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
}

/// Asks the main loop to wind down, e.g. when stdout was closed (`| head`).
pub fn request_shutdown() {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

/// Lets a waiting close/logoff/shutdown handler return: cleanup has finished.
pub fn signal_cleanup_done() {
    CLEANUP_DONE.store(true, Ordering::SeqCst);
}
