#![allow(
    clippy::unwrap_used,
    reason = "GUI pages only render with forge/editor state present"
)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "tests may panic"
    )
)]
//! `ModForge` desktop app. `--version`/`-V` as first argument prints the
//! version and exits (like the Java version); `tex …` runs the texture
//! converter CLI (formerly the separate modforge-tex binary, also used
//! when invoked under that name); `--scan-paks [path]` loads every pak
//! under a Data/ tree (recursive) plus loose files and reports per pak
//! what parsed and what did not; anything else starts the GUI.

mod app;
mod editors;
mod pages;
mod tex_cli;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let argv0 = args.first().map_or("", String::as_str);
    if argv0.contains("modforge-tex") {
        return tex_cli::main_entry(&args[1..]);
    }
    if let Some(arg) = args.get(1) {
        if arg == "--version" || arg == "-V" {
            println!("ModForge {}", modforge_core::update::app_version());
            return std::process::ExitCode::SUCCESS;
        }
        if arg == "tex" {
            return tex_cli::main_entry(&args[2..]);
        }
        if arg == "--scan-paks" {
            return scan_paks(&args[2..]);
        }
        if arg == "--help" || arg == "-h" {
            println!(
                "ModForge {}\n\nUSAGE:\n  ModForge                     start the GUI\n  \
                 ModForge tex …               texture converter CLI (see: ModForge tex --help)\n  \
                 ModForge --scan-paks [path]  load every .pak under path (recursive, default:\n                               \
                 the configured game dir's Data/) plus loose files, and report\n                               \
                 per pak what parsed and what did not\n  \
                 ModForge --version           print version",
                modforge_core::update::app_version()
            );
            return std::process::ExitCode::SUCCESS;
        }
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ModForge")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([900.0, 600.0]);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    match eframe::run_native(
        "ModForge",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx)))),
    ) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn load_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../assets/icons/modforge.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// `--scan-paks [path]`: load ALL paks under a Data/ tree (recursive,
/// including ones normal loading ignores) plus loose files, printing
/// after each pak how much parsed and naming what did not.
fn scan_paks(args: &[String]) -> std::process::ExitCode {
    let root = if let Some(path) = args.first() {
        let path = std::path::PathBuf::from(path);
        // Accept a game dir as well as a Data/ dir (or any folder).
        let data = path.join("Data");
        if data.is_dir() && !path.ends_with("Data") {
            data
        } else {
            path
        }
    } else {
        let config = modforge_core::user_config::UserConfig::load(
            &modforge_core::user_config::UserConfig::path_in(&modforge_core::paths::config_dir()),
        );
        if config.game_dir.trim().is_empty() {
            eprintln!(
                    "error: no game directory configured; pass a path: ModForge --scan-paks <game-or-Data-dir>"
                );
            return std::process::ExitCode::from(2);
        }
        std::path::Path::new(&config.game_dir).join("Data")
    };
    if !root.is_dir() {
        eprintln!("error: not a directory: {}", root.display());
        return std::process::ExitCode::from(2);
    }
    println!("Scanning all paks under {} (recursive)…", root.display());
    let totals = modforge_core::services::scan_all_paks(&root, &mut |report| {
        let kinds: Vec<String> = report
            .by_kind
            .iter()
            .map(|(kind, count)| format!("{kind} {count}"))
            .collect();
        println!(
            "\n{}: parsed {} of {} file(s){}{}",
            report.source,
            report.parsed,
            report.total(),
            if kinds.is_empty() {
                String::new()
            } else {
                format!(" ({})", kinds.join(", "))
            },
            if report.items > 0 {
                format!(", {} item(s) extracted", report.items)
            } else {
                String::new()
            },
        );
        if !report.failed.is_empty() {
            println!("  could not parse {} file(s):", report.failed.len());
            for failure in &report.failed {
                println!("    {} — {}", failure.name, failure.reason);
            }
        }
    });
    println!(
        "\nTotal: {} source(s), parsed {} file(s), {} item(s) extracted, could not parse {} file(s).",
        totals.sources, totals.parsed, totals.items, totals.failed
    );
    std::process::ExitCode::SUCCESS
}
