//! A Windows notification (the tray balloon, shown by Windows 11 as a toast) for alerts and
//! camera/microphone use while the window is minimized, where an in-app toast cannot be seen.
//!
//! The fourth small unsafe module of the GUI crate: one Win32 API (`Shell_NotifyIconW`) on a window
//! of THIS process. It adds a tray icon on the first notice and removes it when dropped.

use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

/// Minimum time between two Windows notifications (a burst of alerts must not flood the desktop).
const GAP: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Notifier {
    hwnd: Option<HWND>,
    added: bool,
    last: Option<Instant>,
}

fn put(dst: &mut [u16], s: &str) {
    for (d, c) in dst
        .iter_mut()
        .zip(s.encode_utf16().chain(std::iter::once(0)))
    {
        *d = c;
    }
    if let Some(last) = dst.last_mut() {
        *last = 0;
    }
}

impl Notifier {
    /// True when a notification may be shown now (rate limit); does not consume it.
    pub fn ready(&self) -> bool {
        self.last.is_none_or(|t| t.elapsed() >= GAP)
    }

    /// Shows a notification. `Err` when the window cannot be found or Windows refuses.
    pub fn show(&mut self, title: &str, text: &str) -> Result<(), String> {
        if !self.ready() {
            return Ok(());
        }
        let hwnd = match self.hwnd {
            Some(h) => h,
            None => {
                let h = crate::backdrop::own_window("Spyglass").ok_or("window not found")?;
                self.hwnd = Some(h);
                h
            }
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        // SAFETY: loading a stock icon needs no cleanup.
        nid.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        put(&mut nid.szTip, "Spyglass");
        put(&mut nid.szInfoTitle, title);
        put(&mut nid.szInfo, text);
        let cmd = if self.added { NIM_MODIFY } else { NIM_ADD };
        // SAFETY: `nid` is fully initialised with its true size; `hwnd` is our own window.
        let ok = unsafe { Shell_NotifyIconW(cmd, &nid) }.as_bool();
        if !ok {
            return Err("Shell_NotifyIconW failed".into());
        }
        self.added = true;
        self.last = Some(Instant::now());
        Ok(())
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        if let (true, Some(hwnd)) = (self.added, self.hwnd) {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            // SAFETY: removes the icon this notifier added for our own window.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        }
    }
}

/// While the window is minimized it draws no frames, so the in-app toasts never run: this thread
/// watches the same alert and camera/microphone feeds and hands them to Windows instead.
pub fn spawn_watcher(
    shared: tracer_view::Shared,
    enabled: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = std::thread::Builder::new()
        .name("notify-watch".into())
        .spawn(move || {
            let mut n = Notifier::default();
            let mut last_alert = 0u64;
            loop {
                std::thread::sleep(Duration::from_secs(1));
                if !crate::backdrop::is_minimized("Spyglass") {
                    // Whatever the window shows is not repeated as a notification: skip over it.
                    let g = tracer_view::lock(&shared);
                    last_alert = g
                        .insights
                        .alerts()
                        .last()
                        .map_or(last_alert, |a| a.id.max(last_alert));
                    continue;
                }
                if !enabled.load(Relaxed) || !n.ready() {
                    continue;
                }
                let (mut lines, newest) = {
                    let mut g = tracer_view::lock(&shared);
                    let mut lines: Vec<String> = g
                        .insights
                        .take_consent_events()
                        .iter()
                        .filter(|u| u.started)
                        .map(|u| format!("{} (Windows' record)", u.sentence()))
                        .collect();
                    let mut newest = last_alert;
                    for a in g.insights.alerts() {
                        if a.id > last_alert && a.severity > tracer_engine::alerts::Severity::Info {
                            lines.push(a.title.clone());
                        }
                        newest = newest.max(a.id);
                    }
                    (lines, newest)
                };
                last_alert = newest;
                if let Some(first) = lines.first().cloned() {
                    let more = lines.len() - 1;
                    lines.clear();
                    let text = if more > 0 {
                        format!("{first} (+{more} more)")
                    } else {
                        first
                    };
                    if let Err(e) = n.show("Spyglass", &tracer_view::privacy::apply(&text)) {
                        eprintln!("spyglass-gui: Windows notification failed: {e}");
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_truncated_and_terminated() {
        let mut b = [1u16; 4];
        put(&mut b, "abcdef");
        assert_eq!(b, [97, 98, 99, 0]);
        let mut c = [1u16; 6];
        put(&mut c, "ab");
        assert_eq!(&c[..3], &[97, 98, 0]);
    }

    #[test]
    fn the_rate_limit_starts_open() {
        assert!(Notifier::default().ready());
    }
}
