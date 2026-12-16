//! The few choices that survive a restart (M7.1 step 6): `%APPDATA%\Spyglass\settings.toml`.
//!
//! Captured data is NEVER stored here: not events, not paths, not bookmarks (a bookmark is a
//! sequence number of a capture that no longer exists after a restart). A missing, unreadable or
//! corrupt file is not an error: the defaults are used and the next save replaces it.
//! Columns are fixed-width in this build, so "widths" is just which columns are visible.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The store sizes the window offers (also the only ones a settings file may name).
pub const STORE_PRESETS_MB: [usize; 3] = [64, 150, 512];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Simple mode (plain words) or Advanced; Simple on first run.
    pub simple: bool,
    pub hide_time_column: bool,
    pub hide_pid_column: bool,
    /// The thermal strip shows each 250 ms cell (Detail) instead of the one-second average.
    pub strip_detail: bool,
    /// Event store budget in MB (one of the presets).
    pub store_mb: usize,
    /// Column widths in characters (0 = default), in the order time, program, pid, icon, what
    /// happened, [unused], [unused], result.
    pub columns_simple: [u16; 8],
    pub columns_advanced: [u16; 8],
    /// The first-run tour was finished or skipped.
    pub tour_done: bool,
    /// The one-time VirusTotal explanation was confirmed.
    pub virustotal_confirmed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            simple: true,
            hide_time_column: false,
            hide_pid_column: false,
            strip_detail: false,
            store_mb: 150,
            columns_simple: [0; 8],
            columns_advanced: [0; 8],
            tour_done: false,
            virustotal_confirmed: false,
        }
    }
}

impl Settings {
    /// `%APPDATA%\Spyglass\settings.toml`.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(base).join("Spyglass").join("settings.toml"))
    }

    /// Reads `path`; anything wrong gives the defaults.
    pub fn load(path: &Path) -> Settings {
        let mut s: Settings = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        // A hand-edited size must not switch the memory bound off (or to zero): presets only.
        if !STORE_PRESETS_MB.contains(&s.store_mb) {
            s.store_mb = Settings::default().store_mb;
        }
        s
    }

    /// Writes through a temporary file, so a crash never leaves half a settings file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

/// Programs that have used the internet before (one lowercase image name per line). Only names,
/// never events. A missing file is an empty list.
pub fn load_known_programs(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|t| {
            t.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn append_known_programs(path: &Path, names: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for n in names {
        writeln!(f, "{n}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("spyglass-settings-{}-{name}", std::process::id()))
    }

    #[test]
    fn defaults_are_simple_mode_and_the_tour_not_done() {
        let d = Settings::default();
        assert!(d.simple && !d.tour_done && d.store_mb == 150);
    }

    #[test]
    fn a_store_size_that_is_not_a_preset_falls_back() {
        let p = temp("store.toml");
        for bad in ["0", "99999999"] {
            std::fs::write(&p, format!("store_mb = {bad}")).unwrap();
            assert_eq!(Settings::load(&p).store_mb, 150);
        }
        std::fs::write(&p, "store_mb = 64").unwrap();
        assert_eq!(Settings::load(&p).store_mb, 64);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_missing_file_gives_defaults() {
        assert_eq!(Settings::load(&temp("missing.toml")), Settings::default());
    }

    #[test]
    fn a_corrupt_file_gives_defaults_and_does_not_panic() {
        let p = temp("corrupt.toml");
        std::fs::write(&p, "simple = [[[ not toml \u{0}\u{1}").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, "simple = \"yes\"\nstore_mb = -4").unwrap();
        assert_eq!(Settings::load(&p), Settings::default(), "wrong types too");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_round_trip_keeps_every_choice_and_unknown_keys_are_ignored() {
        let p = temp("roundtrip.toml");
        let s = Settings {
            simple: false,
            hide_pid_column: true,
            strip_detail: true,
            store_mb: 512,
            tour_done: true,
            ..Settings::default()
        };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);
        std::fs::write(&p, "simple = false\nfuture_option = 3\n").unwrap();
        assert!(!Settings::load(&p).simple);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn the_file_holds_no_captured_data() {
        let text = toml::to_string_pretty(&Settings::default()).unwrap();
        for word in ["path", "bookmark", "event", "process"] {
            assert!(!text.contains(word), "{word} in settings");
        }
    }
}
