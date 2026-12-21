//! `spyglass-gui`: the desktop window (M7). Opens instantly without admin rights; capture starts in
//! the background, through an elevated relaunch if needed. See docs/BENCHMARKS.md for the numbers.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::undocumented_unsafe_blocks)]

mod actions;
mod app;
mod backdrop;
mod bench;
mod crosshair;
mod deelevate;
mod engine;
mod fonts;
mod notify;
mod plain;
mod responsive;
mod savedialog;
mod settings;
mod shot;
mod signer;
mod strip;
mod synth;
mod table;
mod theme;

use clap::Parser;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tracer_capture::{CaptureConfig, OpKind};
use tracer_engine::filter::PathFilter;

#[derive(Parser, Debug)]
#[command(
    name = "spyglass-gui",
    version,
    about = "Spyglass desktop window: live file, registry, process and DLL activity (driverless ETW)"
)]
struct Args {
    /// Only these processes (name or PID); repeatable.
    #[arg(short = 'p', long = "proc", value_name = "NAME|PID")]
    procs: Vec<String>,

    /// Also the descendants of the selected processes.
    #[arg(long)]
    children: bool,

    /// What to capture: proc,image,file,reg (default all).
    #[arg(short = 'o', long, value_delimiter = ',', value_name = "LIST")]
    ops: Vec<String>,

    /// Only events whose path contains this text.
    #[arg(long, value_name = "SUBSTR")]
    path: Option<String>,

    /// Start capturing right away (what the elevated relaunch passes).
    #[arg(long)]
    autostart: bool,

    /// A screenshot-ready scenario (no admin, no capture): two targets, the last minute already on
    /// the thermal strip with a long burst on the first and a shorter one on the second, and a new
    /// burst every 40 seconds.
    #[arg(long)]
    demo: bool,

    /// Feed the window with N synthetic events per second instead of capturing (needs no admin).
    #[arg(long, value_name = "EPS")]
    synthetic: Option<u64>,

    /// Fill the store with N synthetic events in the background at startup (needs no admin).
    #[arg(long, value_name = "N")]
    preload: Option<usize>,

    /// Event store budget in MB (default 150).
    #[arg(long, hide = true, value_name = "MB")]
    store_mb: Option<usize>,

    /// Measurement aid: write milestones and per-second CPU/frame times as JSON lines to FILE.
    #[arg(long, hide = true, value_name = "FILE")]
    bench_log: Option<PathBuf>,

    /// Measurement aid: close the window after this many seconds.
    #[arg(long, hide = true, value_name = "SECS")]
    quit_after: Option<u64>,

    /// Measurement aid: start with the view paused (capture and feed go on, the view is frozen).
    #[arg(long, hide = true)]
    paused: bool,

    /// Start with the thermal strip in Detail mode (each 250 ms cell's own rate).
    #[arg(long, hide = true)]
    strip_detail: bool,

    /// Open the icon legend at start (handy for screenshots).
    #[arg(long, hide = true)]
    legend: bool,

    /// Open a side window at start (screenshots): internet or alerts.
    #[arg(long, hide = true, value_name = "WINDOW")]
    open: Option<String>,

    /// Internal: the elevated relaunch continues a "Check an app" run of this many seconds.
    #[arg(long, hide = true, value_name = "SECS")]
    resume_check: Option<u32>,

    /// Screenshots: privacy mode on, hiding the demo's user name ("someone").
    #[arg(long, hide = true)]
    demo_privacy: bool,

    /// With --faux-bg: show only the wallpaper (a backdrop window for measurements).
    #[arg(long, hide = true)]
    wallpaper_only: bool,

    /// Window position in points, e.g. 120,100 (measurement rigs).
    #[arg(long, hide = true, value_name = "X,Y")]
    window_pos: Option<String>,

    /// Window material: none, mica or acrylic (default: follow the Glass setting and Windows).
    #[arg(long, hide = true, value_name = "KIND")]
    backdrop: Option<String>,

    /// Screenshots: draw a test wallpaper (dark, bright, busy) behind translucent panels instead of
    /// a system backdrop, so the result is deterministic and shows no other window.
    #[arg(long, hide = true, value_name = "WALLPAPER")]
    faux_bg: Option<String>,

    /// Measurement aid: start minimized.
    #[arg(long, hide = true)]
    minimized: bool,

    /// Write a PNG of the window after a few frames and quit (our own pixels, nobody else's window).
    #[arg(long, hide = true, value_name = "FILE")]
    screenshot: Option<PathBuf>,

    /// Window size in points, e.g. 800x600 (screenshots and layout checks).
    #[arg(long, hide = true, value_name = "WxH")]
    window_size: Option<String>,

    /// Do not read or write the settings file (screenshots, measurements and tests use this).
    #[arg(long, hide = true)]
    no_settings: bool,

    /// Use this settings file instead of %APPDATA%\Spyglass\settings.toml.
    #[arg(long, hide = true, value_name = "FILE")]
    settings_file: Option<PathBuf>,

    /// Start a harmless helper through the desktop shell and print its integrity level, then exit.
    #[arg(long, hide = true)]
    selftest_launch: bool,

    /// Show the first-run tour now.
    #[arg(long, hide = true)]
    tour: bool,

    /// Start in Advanced mode (screenshots; the saved choice comes with the settings file).
    #[arg(long, hide = true)]
    advanced: bool,

    /// Screenshots: a few filter chips and the row menu drawn open.
    #[arg(long, hide = true)]
    demo_menu: bool,

    /// Force the UI scale (pixels per point), e.g. 1.5.
    #[arg(long, hide = true)]
    ppp: Option<f32>,
}

fn op_kinds(list: &[String]) -> Vec<OpKind> {
    if list.is_empty() {
        return CaptureConfig::default().ops;
    }
    list.iter()
        .filter_map(|s| match s.trim().to_ascii_lowercase().as_str() {
            "proc" | "process" => Some(OpKind::Proc),
            "image" => Some(OpKind::Image),
            "file" => Some(OpKind::File),
            "reg" | "registry" => Some(OpKind::Reg),
            "net" | "network" => Some(OpKind::Net),
            _ => None,
        })
        .collect()
}

fn main() -> eframe::Result {
    let t0 = Instant::now();
    let args = Args::parse();
    if args.selftest_launch {
        std::process::exit(deelevate::selftest());
    }
    tracer_capture::install_panic_hook();

    let bench = args
        .bench_log
        .as_deref()
        .and_then(|p| match bench::Bench::create(p, t0) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!(
                    "spyglass-gui: cannot create the bench log {}: {e}",
                    p.display()
                );
                None
            }
        });
    if let Some(b) = &bench {
        b.milestone("main", "");
        b.spawn_sampler();
    }

    // Demos, screenshots and measurements never touch the user's settings.
    let persist = !(args.no_settings
        || args.demo
        || args.screenshot.is_some()
        || args.bench_log.is_some()
        || args.synthetic.is_some()
        || args.preload.is_some());
    let settings_path = if persist {
        args.settings_file
            .clone()
            .or_else(settings::Settings::default_path)
    } else {
        None
    };
    let settings = settings_path
        .as_deref()
        .map(settings::Settings::load)
        .unwrap_or_default();
    let store_mb = args.store_mb.unwrap_or(settings.store_mb);

    let mut targets = args.procs.clone();
    if args.demo && targets.is_empty() {
        targets = vec!["discord.exe".to_owned(), "steam.exe".to_owned()];
    }
    let capture = CaptureConfig {
        ops: op_kinds(&args.ops),
        children: args.children,
        path: PathFilter::new(args.path.as_deref()),
        // State learning (BENCHMARKS section 22): a process added to the selection later already has its paths.
        learn_all: true,
        // BENCHMARKS section 23: mean arrival lag 1,335 -> 410 ms for about +0.5 % of a core.
        flush_ms: Some(250),
        ..CaptureConfig::default()
    };
    let engine = engine::Engine::new(
        engine::Settings {
            store_bytes: store_mb.saturating_mul(1024 * 1024),
            capture,
            targets,
            demo: args.demo,
        },
        bench,
    );
    // Everything slow starts on background threads, in parallel with the window being created.
    engine.spawn_ticker();
    engine.spawn_strip_clock();
    if args.paused {
        tracer_view::lock(&engine.shared).pause();
        engine.repaint.set_paused(true);
    }
    if args.demo {
        engine.start_demo();
    } else if args.synthetic.is_some() || args.preload.is_some() {
        engine.start_synthetic(args.preload.unwrap_or(0), args.synthetic.unwrap_or(0));
    } else if args.autostart {
        engine.start_capture();
    }

    let minimized = args.minimized;
    let legend = args.legend;
    let open = args.open.clone();
    let resume_check = args.resume_check;
    let demo_privacy = args.demo_privacy;
    let strip_detail = args.strip_detail;
    let quit_after = args.quit_after.map(Duration::from_secs);
    let size = args
        .window_size
        .as_deref()
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?]))
        .unwrap_or([1280.0, 760.0]);
    let shot = args.screenshot.clone();
    let ppp = args.ppp;
    let advanced = args.advanced;
    let force_tour = args.tour;
    let demo_menu = args.demo_menu;
    let glass_kind = match args.backdrop.as_deref().and_then(backdrop::Kind::parse) {
        Some(k) => k,
        None if args.faux_bg.is_some() => backdrop::Kind::None,
        None => backdrop::decide(
            settings.frost,
            backdrop::transparency_enabled(),
            backdrop::battery_saver(),
        ),
    };
    let faux = args.faux_bg.clone();
    let args_wallpaper_only = args.wallpaper_only;
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_transparent(glass_kind != backdrop::Kind::None)
        .with_title("Spyglass")
        .with_inner_size(size)
        .with_min_inner_size([800.0, 420.0]);
    if let Some((x, y)) = args.window_pos.as_deref().and_then(|s| s.split_once(','))
        && let (Ok(x), Ok(y)) = (x.trim().parse::<f32>(), y.trim().parse::<f32>())
    {
        viewport = viewport.with_position([x, y]);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let app_engine = engine.clone();
    eframe::run_native(
        "Spyglass",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            app_engine.repaint.set_ctx(cc.egui_ctx.clone());
            if let Some(q) = quit_after {
                // Measurement aid: close the window on time, whatever it is doing.
                let ctx = cc.egui_ctx.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(q);
                    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
                    ctx.request_repaint();
                });
            }
            if let Some(p) = ppp {
                cc.egui_ctx.set_pixels_per_point(p);
            }
            let mut a = app::App::new(app_engine, minimized, legend, strip_detail);
            a.configure(settings.clone(), settings_path.clone(), force_tour);
            a.start_notifier();
            a.set_glass_plan(glass_kind, faux.as_deref());
            a.wallpaper_only = args_wallpaper_only;
            a.open_window(open.as_deref());
            if let Some(secs) = resume_check {
                a.resume_check(secs);
            }
            if demo_privacy {
                tracer_view::privacy::set_identity("someone", "DEMO-PC");
                a.set_privacy(true);
            }
            if advanced {
                a.set_simple(false);
            }
            if demo_menu {
                a.demo_setup();
            }
            a.shot = shot.map(|p| shot::Shot::new(p, 25));
            Ok(Box::new(a))
        }),
    )?;
    engine.shutdown();
    Ok(())
}
