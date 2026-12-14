//! Embedded fonts (SIL OFL 1.1, see `assets/fonts/README.md`): Atkinson Hyperlegible Next for UI
//! text, Phosphor (icons, a 16-glyph subset), Iosevka (the default, narrow width) for paths, PIDs, times and numbers. Iosevka also
//! backs the proportional family for the few symbols Atkinson lacks (the kind glyphs, the failure
//! cross). Only three files are embedded.

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

const ATKINSON_REGULAR: &[u8] =
    include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-Regular.ttf");
const ATKINSON_BOLD: &[u8] = include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-Bold.ttf");
const PHOSPHOR: &[u8] = include_bytes!("../assets/fonts/Phosphor-subset.ttf");
const IOSEVKA_REGULAR: &[u8] = include_bytes!("../assets/fonts/Iosevka-Regular-subset.ttf");

/// The family for strong UI text (target names, the recording state).
pub fn bold() -> FontFamily {
    FontFamily::Name("ui-bold".into())
}

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("atkinson", ATKINSON_REGULAR),
        ("atkinson-bold", ATKINSON_BOLD),
        ("iosevka", IOSEVKA_REGULAR),
        ("phosphor", PHOSPHOR),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "atkinson".to_owned());
    proportional.insert(1, "iosevka".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "iosevka".to_owned());
    // The icons live in their own family so nothing else can pick a glyph from the private-use area.
    fonts.families.insert(
        FontFamily::Name("icons".into()),
        vec!["phosphor".to_owned()],
    );
    fonts.families.insert(
        bold(),
        vec![
            "atkinson-bold".to_owned(),
            "iosevka".to_owned(),
            "atkinson".to_owned(),
        ],
    );
    ctx.set_fonts(fonts);
}
