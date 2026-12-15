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
        if arg == "--set" {
            return set_setting(&args[2..]);
        }
        if arg == "--settings" {
            return show_settings();
        }
        if arg == "--help" || arg == "-h" {
            println!(
                "ModForge {}\n\nUSAGE:\n  ModForge                     start the GUI\n  \
                 ModForge tex …               texture converter CLI (see: ModForge tex --help)\n  \
                 ModForge --scan-paks [path]  load every .pak under path (recursive, default:\n                               \
                 the configured game dir's Data/) plus loose files, and report\n                               \
                 per pak what parsed and what did not\n  \
                 ModForge --set KEY=VALUE     update one setting (see --settings)\n  \
                 ModForge --settings          show current settings and keys\n  \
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

/// `--scan-paks [path] [filters]`: load ALL paks under a Data/ tree
/// (recursive, including ones normal loading ignores) plus loose
/// files, printing after each pak how much parsed and naming what
/// did not. Filters keep the multi-MB report readable:
/// `--summary`, `--failed-only`, `--hide-skipped`, `--grep TEXT`,
/// `--ext EXT`, `--limit N`.
#[derive(Default)]
struct ScanFilter {
    summary: bool,
    failed_only: bool,
    hide_skipped: bool,
    grep: Option<String>,
    exts: Vec<String>,
    limit: Option<usize>,
}

impl ScanFilter {
    fn shows(&self, failure: &modforge_core::services::PakScanFailure) -> bool {
        if self.hide_skipped && failure.reason.starts_with("skipped") {
            return false;
        }
        if let Some(grep) = &self.grep {
            let haystack = format!("{} {}", failure.name, failure.reason).to_lowercase();
            if !haystack.contains(&grep.to_lowercase()) {
                return false;
            }
        }
        if !self.exts.is_empty() {
            let file = failure.name.rsplit('/').next().unwrap_or(&failure.name);
            let ext = file
                .rfind('.')
                .map_or("", |i| &file[i + 1..])
                .to_ascii_lowercase();
            if !self.exts.contains(&ext) {
                return false;
            }
        }
        true
    }
}

fn scan_paks(args: &[String]) -> std::process::ExitCode {
    let mut filter = ScanFilter::default();
    let mut path_arg: Option<String> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--summary" => filter.summary = true,
            "--failed-only" => filter.failed_only = true,
            "--hide-skipped" | "--no-skipped" => filter.hide_skipped = true,
            "--grep" => {
                if let Some(text) = iter.next() {
                    filter.grep = Some(text.clone());
                } else {
                    eprintln!("error: --grep needs a text argument");
                    return std::process::ExitCode::from(2);
                }
            }
            "--ext" => {
                if let Some(ext) = iter.next() {
                    filter.exts.extend(
                        ext.split(',')
                            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                            .filter(|e| !e.is_empty()),
                    );
                } else {
                    eprintln!("error: --ext needs an extension argument");
                    return std::process::ExitCode::from(2);
                }
            }
            "--limit" => {
                if let Some(n) = iter.next().and_then(|n| n.parse::<usize>().ok()) {
                    filter.limit = Some(n);
                } else {
                    eprintln!("error: --limit needs a number argument");
                    return std::process::ExitCode::from(2);
                }
            }
            "--help" | "-h" => {
                println!(
                    "ModForge --scan-paks [path] [filters]\n\n\
                     Load every .pak under path (recursive, default: configured\n\
                     game dir's Data/) plus loose files; report per pak.\n\n\
                     FILTERS (display only, totals stay complete):\n  \
                     --summary        one line per pak, no file names\n  \
                     --failed-only    only paks with shown failures\n  \
                     --hide-skipped   hide skipped binary/image/table files\n  \
                     --grep TEXT      only failures whose name/reason contains TEXT\n  \
                     --ext EXT[,EXT]  only failures with these extensions\n  \
                     --limit N        at most N failure names per pak"
                );
                return std::process::ExitCode::SUCCESS;
            }
            other if other.starts_with("--") => {
                eprintln!("error: unknown --scan-paks option '{other}' (try --scan-paks --help)");
                return std::process::ExitCode::from(2);
            }
            other => {
                if path_arg.is_some() {
                    eprintln!("error: unexpected extra argument '{other}'");
                    return std::process::ExitCode::from(2);
                }
                path_arg = Some(other.to_owned());
            }
        }
    }
    let root = if let Some(path) = path_arg {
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
    if !root.is_dir() && !root.is_file() {
        eprintln!("error: not a directory or pak file: {}", root.display());
        return std::process::ExitCode::from(2);
    }
    println!(
        "Scanning {} {}…",
        if root.is_file() {
            "pak"
        } else {
            "all paks under"
        },
        root.display()
    );
    let totals = modforge_core::services::scan_all_paks(&root, &mut |report| {
        let shown: Vec<_> = report
            .failed
            .iter()
            .filter(|failure| filter.shows(failure))
            .collect();
        if filter.failed_only && shown.is_empty() {
            return;
        }
        let kinds: Vec<String> = report
            .by_kind
            .iter()
            .map(|(kind, count)| format!("{kind} {count}"))
            .collect();
        println!(
            "\n{}: parsed {} of {} file(s){}{}, could not parse {}",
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
            report.failed.len(),
        );
        if filter.summary || shown.is_empty() {
            return;
        }
        let limit = filter.limit.unwrap_or(usize::MAX);
        println!(
            "  could not parse {} file(s){}:",
            shown.len(),
            if shown.len() == report.failed.len() {
                String::new()
            } else {
                format!(" shown of {}", report.failed.len())
            }
        );
        for failure in shown.iter().take(limit) {
            println!("    {} — {}", failure.name, failure.reason);
        }
        if shown.len() > limit {
            println!("    … and {} more (raise --limit)", shown.len() - limit);
        }
    });
    println!(
        "\nTotal: {} source(s), parsed {} file(s), {} item(s) extracted, could not parse {} file(s).",
        totals.sources, totals.parsed, totals.items, totals.failed
    );
    std::process::ExitCode::SUCCESS
}

/// `--settings`: print current settings and the keys `--set` takes.
fn show_settings() -> std::process::ExitCode {
    let path = modforge_core::user_config::UserConfig::path_in(&modforge_core::paths::config_dir());
    let config = modforge_core::user_config::UserConfig::load(&path);
    println!("Settings ({})", path.display());
    for (key, value) in config.settings() {
        println!("  {key}={value}");
    }
    println!("\nUpdate one at a time:  ModForge --set KEY=VALUE");
    for (key, shape) in modforge_core::user_config::UserConfig::SETTING_KEYS {
        println!("  {key:<16} {shape}");
    }
    std::process::ExitCode::SUCCESS
}

/// `--set KEY=VALUE` (or `--set KEY VALUE`): update exactly one
/// setting in userconfig.json and print the result.
fn set_setting(args: &[String]) -> std::process::ExitCode {
    let (key, value) = match args {
        [pair] => match pair.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => (k.trim().to_owned(), v.to_owned()),
            _ => {
                eprintln!("error: expected KEY=VALUE (see: ModForge --settings)");
                return std::process::ExitCode::from(2);
            }
        },
        [key, value] => (key.clone(), value.clone()),
        _ => {
            eprintln!("usage: ModForge --set KEY=VALUE  (one setting at a time; see --settings)");
            return std::process::ExitCode::from(2);
        }
    };
    let path = modforge_core::user_config::UserConfig::path_in(&modforge_core::paths::config_dir());
    let mut config = modforge_core::user_config::UserConfig::load(&path);
    match config.set_setting(&key, &value) {
        Ok(canonical) => {
            if config.save(&path) {
                println!("{canonical}");
                std::process::ExitCode::SUCCESS
            } else {
                eprintln!("error: could not write {}", path.display());
                std::process::ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::ExitCode::from(2)
        }
    }
}
