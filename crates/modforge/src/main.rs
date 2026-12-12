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
//! when invoked under that name); anything else starts the GUI.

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
