//! `--screenshot FILE`: render a few frames, ask the window for its own pixels, write a PNG, quit.
//! This is how the milestone screenshots are taken from our own build, with no screen capture
//! and no contact with any other window.

use eframe::egui::{self, ScreenshotCallback, ViewportCommand};
use std::path::PathBuf;

pub struct Shot {
    path: PathBuf,
    frames: u32,
    asked: bool,
    /// Frames to wait before asking (lets the first layout, fonts and the demo data settle).
    wait: u32,
}

impl Shot {
    pub fn new(path: PathBuf, wait: u32) -> Self {
        Shot {
            path,
            frames: 0,
            asked: false,
            wait,
        }
    }

    /// Call once per frame.
    pub fn frame(&mut self, ctx: &egui::Context) {
        self.frames += 1;
        if !self.asked && self.frames >= self.wait {
            self.asked = true;
            let path = self.path.clone();
            let done = ctx.clone();
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(ScreenshotCallback::new(
                move |img| {
                    let [w, h] = img.resolution();
                    let mut rgb = Vec::with_capacity(w * h * 3);
                    for p in img.pixels() {
                        rgb.extend_from_slice(&[p.r(), p.g(), p.b()]);
                    }
                    match std::fs::write(&path, png(w as u32, h as u32, &rgb)) {
                        Ok(()) => eprintln!("screenshot: {} ({w}x{h})", path.display()),
                        Err(e) => eprintln!("screenshot: {}: {e}", path.display()),
                    }
                    done.send_viewport_cmd(ViewportCommand::Close);
                    done.request_repaint();
                },
            )));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
    }
}

/// A minimal PNG writer (RGB, stored deflate blocks): enough for screenshots, no dependency.
pub fn png(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for row in rgb.chunks(w as usize * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(c) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend_from_slice(&(c.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in &out[start..] {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_has_the_signature_and_a_known_crc_for_iend() {
        let p = png(2, 1, &[255, 0, 0, 0, 255, 0]);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        // IEND with no data always ends in AE 42 60 82.
        assert_eq!(&p[p.len() - 4..], &[0xAE, 0x42, 0x60, 0x82]);
    }
}
