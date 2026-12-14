//! Embeds the application manifest: `asInvoker` (the window opens without admin rights; "Start
//! capture" relaunches elevated through the shell), per-monitor DPI awareness, UTF-8 code page.
use embed_manifest::manifest::ExecutionLevel;
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(
            new_manifest("Spyglass.Gui").requested_execution_level(ExecutionLevel::AsInvoker),
        )
        .expect("unable to embed the application manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
