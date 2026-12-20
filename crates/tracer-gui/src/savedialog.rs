//! The native "Save as" dialog (`GetSaveFileNameW`). A small, clearly marked unsafe module: the
//! only FFI outside `etw-core`, because a file dialog has nothing to do with ETW.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::core::{PCWSTR, PWSTR};

/// Asks the user where to save a JSONL file; `None` if they cancel. Blocks (run it off the UI thread).
pub fn save_jsonl(default_name: &str) -> Option<PathBuf> {
    save_as(default_name, "JSON Lines", "jsonl")
}

/// The same for a picture.
pub fn save_png(default_name: &str) -> Option<PathBuf> {
    save_as(default_name, "PNG picture", "png")
}

fn save_as(default_name: &str, desc: &str, extension: &str) -> Option<PathBuf> {
    let filter: Vec<u16> =
        format!("{desc} (*.{extension})\0*.{extension}\0All files (*.*)\0*.*\0\0")
            .encode_utf16()
            .collect();
    let ext: Vec<u16> = format!("{extension}\0").encode_utf16().collect();
    let mut file = vec![0u16; 1024];
    for (slot, unit) in file.iter_mut().zip(default_name.encode_utf16().take(1000)) {
        *slot = unit;
    }
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: PCWSTR(ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    // SAFETY: `ofn` is initialised with its true size; `filter` (double-NUL terminated), `ext`
    // (NUL terminated) and `file` (a 1024-unit buffer whose length is passed as `nMaxFile`) all
    // outlive the call, which writes only into `file`.
    let chosen = unsafe { GetSaveFileNameW(&mut ofn) }.as_bool();
    if !chosen {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(PathBuf::from(OsString::from_wide(&file[..len])))
}
