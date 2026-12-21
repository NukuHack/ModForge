#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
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

/// `println!` that ignores broken pipes: piping a scan report
/// into `head` must exit quietly, not panic.
macro_rules! println {
    () => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout().lock());
    }};
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout().lock(), $($arg)*);
    }};
}
macro_rules! print {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stdout().lock(), $($arg)*);
    }};
}

mod app;
mod editors;
mod jobs;
mod pages;
mod tex_cli;

/// Panic hook: dump unsaved editor state (registered by the GUI
/// in the recovery slot) to a timestamped config-dir file and
/// mirror the crash into the bug-report log before the default
/// hook prints it, so a GUI crash that loses the terminal still
/// leaves message + location + version + the user's unsaved work
/// behind. Best effort only — the hook itself
/// must never panic (it runs while already unwinding), so every
/// step is fallible-and-swallowed and formatting avoids indexing.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic payload".to_owned()
        };
        let location = info.location().map_or_else(
            || "unknown location".to_owned(),
            |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
        );
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        let config_dir = modforge_core::paths::config_dir();
        // Dump unsaved editor state registered by the GUI, if any.
        // Best effort: dump_recovery swallows all I/O errors.
        let recovery = modforge_core::recovery::dump_recovery(&config_dir)
            .map(|p| format!("\nunsaved editor state dumped to {}", p.display()))
            .unwrap_or_default();
        // LogFile::append swallows all I/O errors by design.
        modforge_core::log::LogFile::in_config_dir(&config_dir).error(&format!(
            "PANIC in thread '{thread_name}': {message}\n\
             at {location}\n\
             ModForge {} ({}/{}){recovery}",
            modforge_core::update::app_version(),
            std::env::consts::OS,
            std::env::consts::ARCH,
        ));
        default_hook(info);
    }));
}

fn main() -> std::process::ExitCode {
    install_panic_hook();
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.get(1).map(String::as_str) == Some("--extract-rar") {
        // Child-process RAR extraction (see archive::RarExtractor).
        // Paths come from args_os so non-UTF8 names survive.
        let os_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        if os_args.len() > 4 {
            eprintln!("usage: ModForge --extract-rar <archive> <staging-dir>");
            return std::process::ExitCode::from(2);
        }
        let (Some(archive), Some(staging)) = (os_args.get(2), os_args.get(3)) else {
            eprintln!("usage: ModForge --extract-rar <archive> <staging-dir>");
            return std::process::ExitCode::from(2);
        };
        return match modforge_core::archive::extract_rar_to_staging(
            std::path::Path::new(archive),
            std::path::Path::new(staging),
        ) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    // Pure parsing in core (cli::parse_args, unit-tested);
    // this only executes/formats. A typo'd subcommand must
    // not silently start the GUI: it is a usage error there.
    use modforge_core::cli::Command;
    match modforge_core::cli::parse_args(&args) {
        Err(msg) => {
            eprintln!("{msg}");
            return std::process::ExitCode::from(2);
        }
        Ok(Command::Version) => {
            println!("ModForge {}", modforge_core::update::app_version());
            return std::process::ExitCode::SUCCESS;
        }
        Ok(Command::Tex(cmd)) => return tex_cli::main_entry(cmd),
        Ok(Command::ScanPaks(scan)) => return scan_paks(&scan),
        Ok(Command::ScanHelp) => {
            print_scan_help();
            return std::process::ExitCode::SUCCESS;
        }
        Ok(Command::ExportPlan(mod_id)) => return export_plan_cli(&mod_id),
        Ok(Command::Export {
            mod_id,
            json,
            allow_incomplete_load,
            allow_game_running,
        }) => {
            return export_cli(&mod_id, json, allow_incomplete_load, allow_game_running);
        }
        Ok(Command::ExportPreset { name, json }) => return export_preset_cli(&name, json),
        Ok(Command::ListExportPresets { json }) => return list_export_presets_cli(json),
        Ok(Command::SaveExportPreset {
            name,
            mod_id,
            allow_incomplete_load,
            allow_game_running,
        }) => {
            return save_export_preset_cli(
                &name,
                &mod_id,
                allow_incomplete_load,
                allow_game_running,
            );
        }
        Ok(Command::DeleteExportPreset { name }) => return delete_export_preset_cli(&name),
        Ok(Command::FixPtf {
            folder,
            apply,
            json,
        }) => return fix_ptf_cli(&folder, apply, json),
        Ok(Command::ListMods { json }) => return list_mods_cli(json),
        Ok(Command::Conflicts { json }) => return conflicts_cli(json),
        Ok(Command::Validate { folder, json }) => return validate_cli(&folder, json),
        Ok(Command::Set { key, value }) => return set_setting(&key, &value),
        Ok(Command::Settings) => return show_settings(),
        Ok(Command::Help) => {
            println!(
                "ModForge {}\n\nUSAGE:\n  ModForge                     start the GUI\n  \
                 ModForge tex …               texture converter CLI (see: ModForge tex --help)\n  \
                 ModForge --scan-paks [path]  load every .pak under path (recursive, default:\n                               \
                 the configured game dir's Data/) plus loose files, and report\n                               \
                 per pak what parsed and what did not\n  \
                 ModForge --export-plan MODID print what exporting that mod would write\n                               \
                 and prune, without writing anything (dry-run)\n  \
                 ModForge --export MODID [--json] [--allow-incomplete-load]\n                               \
                               [--allow-game-running]\n                               \
                               export that mod exactly like the GUI Export\n                               \
                               button (manifest, mod.cfg, paks, version\n                               \
                               bump); refuses while the game runs or the\n                               \
                               load was incomplete unless allowed\n  \
                 ModForge --list-mods [--json] list mods in the configured game dir\n                               \
                 ModForge --conflicts [--json] report files shipped by more than one mod\n                               \
                 ModForge --validate <mod-folder> [--json]\n                               \
                               check one mod folder: manifest, PTF table shapes\n                               \
                               (0-byte vanilla .tbl crash risk, whole-table\n                               \
                               overrides), table XML well-formedness; exit 1\n                               \
                               on errors, 0 when clean or warnings only\n                               \
                 ModForge --set KEY=VALUE     update one setting (see --settings)\n  \
                 ModForge --settings          show current settings and keys\n  \
                 ModForge --version           print version",
                modforge_core::update::app_version()
            );
            return std::process::ExitCode::SUCCESS;
        }
        Ok(Command::Gui) => {}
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
    eframe::run_native(
        "ModForge",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx)))),
    )
    .map_or_else(
        |e| {
            log_cli_error(&e.to_string());
            eprintln!("error: {e}");
            std::process::ExitCode::FAILURE
        },
        |()| std::process::ExitCode::SUCCESS,
    )
}

fn load_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../assets/icons/modforge-256.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// Mirror a CLI error into the bug-report log (config dir).
fn log_cli_error(msg: &str) {
    modforge_core::log::LogFile::in_config_dir(&modforge_core::paths::config_dir()).error(msg);
}

fn usage_error(msg: &str) -> std::process::ExitCode {
    eprintln!("error: {msg}");
    std::process::ExitCode::from(2)
}

/// Runtime failure (exit 1), logged for bug reports.
/// Usage errors (exit 2) are the caller's typo, not a bug.
fn runtime_error(msg: &str) -> std::process::ExitCode {
    log_cli_error(msg);
    eprintln!("error: {msg}");
    std::process::ExitCode::FAILURE
}

fn load_config() -> (std::path::PathBuf, modforge_core::user_config::UserConfig) {
    let path = modforge_core::user_config::UserConfig::path_in(&modforge_core::paths::config_dir());
    let config = modforge_core::user_config::UserConfig::load(&path);
    (path, config)
}

/// `--scan-paks [path] [filters]`: load ALL paks under a Data/ tree
/// (recursive, including ones normal loading ignores) plus loose
/// files, printing after each pak how much parsed and naming what
/// did not. Filters keep the multi-MB report readable:
/// `--summary`, `--failed-only`, `--hide-skipped`, `--grep TEXT`,
/// `--ext EXT`, `--limit N`.
fn print_scan_help() {
    println!(
        "ModForge --scan-paks [path] [filters]\n\n\
         Load every .pak under path (recursive, default: configured\n\
         game dir's Data/) plus loose files; report per pak.\n\n\
         FILTERS (display only, totals stay complete):\n  \
         --summary        one line per pak, no file names\n  \
         --by-ext         not-parsed counts by extension+reason\n                               \
         instead of file names\n  \
         --failed-only    only paks with shown failures\n  \
         --hide-skipped   hide skipped binary/image/table files\n  \
         --grep TEXT      only failures whose name/reason contains TEXT\n  \
         --ext EXT[,EXT]  only failures with these extensions\n  \
         --skip-ext EXT[,EXT]  hide failures with these extensions\n                               \
         (dds also hides split parts x.dds.1/.a)\n  \
         --limit N        at most N failure names per pak\n  \
         --snapshot FILE  also write a JSON snapshot (counts + non-skipped\n                               \
         failures) for game-patch regression diffs\n  \
         --diff FILE      compare against a previous snapshot; exit 1\n                               \
         when new parse failures appear\n  \
         --audit-unused   instead of the parse report: list accepted-but-\n                               \
         unused data, grouped by shape with examples — XML with\n                               \
         no typed items, unknown table rows, all JSON, and .adb\n                               \
         shapes differing from the known examples (.adb/.mtl). --limit N\n                               \
         caps examples per shape (default 3)\n  \
         --json           with --audit-unused: print the audit as JSON"
    );
}

fn scan_paks(scan: &modforge_core::cli::ScanArgs) -> std::process::ExitCode {
    let modforge_core::cli::ScanArgs {
        path: path_arg,
        filter,
        audit_unused,
        audit_json,
        snapshot: snapshot_arg,
        diff: diff_arg,
    } = scan.clone();
    let root = if let Some(path) = &path_arg {
        let path = std::path::PathBuf::from(path);
        // Accept a game dir as well as a Data/ dir (or any folder).
        let data = path.join("Data");
        if data.is_dir() && !path.ends_with("Data") {
            data
        } else {
            path
        }
    } else {
        let (_, config) = load_config();
        if config.game_dir.trim().is_empty() {
            return runtime_error(
                "no game directory configured; pass a path: ModForge --scan-paks <game-or-Data-dir>",
            );
        }
        std::path::Path::new(&config.game_dir).join("Data")
    };
    if let Err(msg) = scan.validate() {
        eprintln!("{msg}");
        return std::process::ExitCode::from(2);
    }
    // Usage validation above runs first: a bad flag combo is
    // exit 2 even when the root also does not exist.
    if !root.is_dir() && !root.is_file() {
        return runtime_error(&format!("not a directory or pak file: {}", root.display()));
    }
    if audit_unused {
        if !audit_json {
            println!(
                "Auditing accepted-but-unused data under {}…",
                root.display()
            );
        }
        let report = modforge_core::services::audit_all_paks(&root, filter.limit.unwrap_or(3));
        if audit_json {
            println!("{}", modforge_core::services::audit_report_json(&report));
        } else {
            print!("{}", modforge_core::services::audit_report_text(&report));
        }
        return std::process::ExitCode::SUCCESS;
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
    let mut reports: Vec<modforge_core::services::PakScanReport> = Vec::new();
    let mut by_ext: std::collections::BTreeMap<(String, String), usize> =
        std::collections::BTreeMap::new();
    let totals = modforge_core::services::scan_all_paks(&root, &mut |report| {
        if snapshot_arg.is_some() || diff_arg.is_some() {
            reports.push(report.clone());
        }
        let shown: Vec<_> = report
            .failed
            .iter()
            .filter(|failure| filter.shows(failure))
            .collect();
        if filter.failed_only && shown.is_empty() {
            return;
        }
        let kinds = report
            .by_kind
            .iter()
            .map(|(kind, count)| format!("{kind} {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "\n{}: parsed {} of {} file(s){}{}, could not parse {}",
            report.source,
            report.parsed,
            report.total(),
            if kinds.is_empty() {
                String::new()
            } else {
                format!(" ({kinds})")
            },
            if report.items > 0 {
                format!(", {} item(s) extracted", report.items)
            } else {
                String::new()
            },
            report.failed.len(),
        );
        if filter.by_ext {
            for failure in &shown {
                let ext = if modforge_core::util::contains_ignore_case(&failure.name, ".dds.") {
                    "dds.*".to_owned()
                } else {
                    modforge_core::util::extension_of(&failure.name)
                        .map_or_else(|| "(none)".to_owned(), str::to_ascii_lowercase)
                };
                *by_ext.entry((ext, failure.reason.to_string())).or_default() += 1;
            }
            return;
        }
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
    if filter.by_ext {
        let mut rows: Vec<_> = by_ext.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        println!("\nNot parsed, by extension:");
        for ((ext, reason), count) in rows {
            println!("  {count:>8}  .{ext} — {reason}");
        }
    }
    if let Some(file) = &diff_arg {
        let old = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) => return runtime_error(&format!("cannot read snapshot {file}: {e}")),
        };
        let new = modforge_core::services::scan_snapshot_new_failures(&old, &reports);
        if new.is_empty() {
            println!("No new parse failures vs {file}.");
        } else {
            println!("\n{} new parse failure(s) vs {file}:", new.len());
            for line in &new {
                println!("  {line}");
            }
            return std::process::ExitCode::FAILURE;
        }
    }
    if let Some(file) = &snapshot_arg {
        let json = modforge_core::services::scan_snapshot_json(&reports, &totals);
        match std::fs::write(file, json) {
            Ok(()) => println!("Snapshot written to {file}"),
            Err(e) => return runtime_error(&format!("cannot write snapshot {file}: {e}")),
        }
    }
    std::process::ExitCode::SUCCESS
}

/// `--settings`: print current settings and the keys `--set` takes.
/// `--export-plan <mod-id>`: dry-run export — print the pak
/// files an export would write and prune, writing nothing.
/// Uses the configured game dir and scans mods only (no game
/// data load), so it stays fast enough for scripts/CI.
fn export_plan_cli(mod_id: &str) -> std::process::ExitCode {
    let config_dir = modforge_core::paths::config_dir();
    let mut forge = modforge_core::services::Forge::new(config_dir.clone());
    if forge.user_config.game_dir.trim().is_empty() {
        eprintln!("no game dir configured (see --settings)");
        return std::process::ExitCode::FAILURE;
    }
    forge.scan_mods();
    let Some(m) = forge.mods.iter().find(|m| m.id == mod_id) else {
        eprintln!(
            "mod not found: {mod_id} ({} mods scanned)",
            forge.mods.len()
        );
        return std::process::ExitCode::FAILURE;
    };
    let plan = modforge_core::services::export_plan(m, &forge.user_config.game_dir, &config_dir);
    println!("Export plan for {} (dry-run, nothing written):", m.id);
    if m.skipped_pak_entries > 0 {
        println!(
            "  warning: incomplete load, {} pak entr{} skipped — export refuses without explicit confirmation",
            m.skipped_pak_entries,
            if m.skipped_pak_entries == 1 { "y" } else { "ies" }
        );
    }
    if plan.writes.is_empty() {
        println!("  write: (no pak files)");
    }
    for path in &plan.writes {
        println!("  write: {}", path.display());
    }
    for path in &plan.prunes {
        println!("  prune stale: {}", path.display());
    }
    println!("  rollback backup: {}", plan.backup_dir.display());
    std::process::ExitCode::SUCCESS
}

/// `--export <mod-id>`: silent pack through the same core
/// `export_mod_full` the GUI Export button runs, so output
/// is identical. Only the target mod is loaded (manifest
/// scan first, to refuse a duplicate modid instead of
/// guessing which folder wins). The GUI's two confirmations
/// are explicit flags here, never implied: game running and
/// incomplete load refuse by default.
fn export_cli(
    mod_id: &str,
    json: bool,
    allow_incomplete_load: bool,
    allow_game_running: bool,
) -> std::process::ExitCode {
    let config_dir = modforge_core::paths::config_dir();
    let (_, config) = load_config();
    if config.game_dir.trim().is_empty() {
        eprintln!("no game dir configured (see --settings)");
        return std::process::ExitCode::FAILURE;
    }
    if !allow_game_running && modforge_core::game_process::is_kcd2_running() {
        return runtime_error(
            "KCD2 is running; exporting can fail on locked files — close the game or pass --allow-game-running",
        );
    }
    let mods_folder = modforge_core::paths::mods_dir(&config.game_dir);
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&mods_folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    let matches: Vec<std::path::PathBuf> = dirs
        .iter()
        .filter(|d| modforge_core::services::load_mod_manifest(d).id == mod_id)
        .cloned()
        .collect();
    let folder = match matches.as_slice() {
        [only] => only.clone(),
        [] => {
            eprintln!(
                "mod not found: {mod_id} ({} mod folders scanned)",
                dirs.len()
            );
            return std::process::ExitCode::FAILURE;
        }
        many => {
            return runtime_error(&format!(
                "modid {mod_id} is declared by {} folders ({}); rename one modid before exporting",
                many.len(),
                many.iter()
                    .map(|d| d.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    };
    let mut m = modforge_core::services::load_mod_with_icon_loading(
        &folder,
        modforge_core::services::IconLoading::from_bool(config.load_all_icons),
    );
    // Load warnings to stderr so --json stdout stays clean.
    for warning in &m.load_warnings {
        eprintln!("warning: {warning}");
    }
    let done = match modforge_core::services::export_mod_full(
        &mut m,
        &config.game_dir,
        &config_dir,
        modforge_core::services::ExportOptions {
            allow_incomplete_load,
        },
        None,
    ) {
        Ok(done) => done,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let exported_folder = m.folder_in(&config.game_dir);
    if json {
        println!(
            "{}",
            serde_json::json!({
                "mod": m.id,
                "version": m.mod_version,
                "bumped_version": done.bumped_version,
                "folder": exported_folder.display().to_string(),
                "backup_warning": done.outcome.backup_warning,
                "warnings": done.outcome.warnings,
                "lossy_warnings": done.outcome.lossy_warnings,
            })
        );
    } else {
        println!(
            "Exported {} {} to {}",
            m.id,
            m.mod_version,
            exported_folder.display()
        );
        if let Some(version) = &done.bumped_version {
            println!("  version bumped to {version} (exported paks changed)");
        }
        if let Some(warning) = &done.outcome.backup_warning {
            println!("  warning: {warning}");
        }
        for warning in done
            .outcome
            .warnings
            .iter()
            .chain(done.outcome.lossy_warnings.iter())
        {
            println!("  warning: {warning}");
        }
    }
    std::process::ExitCode::SUCCESS
}

/// Load presets or report why not (malformed file is a
/// runtime error naming the file, never silent-empty).
fn load_presets() -> Result<
    (
        std::path::PathBuf,
        modforge_core::export_presets::ExportPresets,
    ),
    std::process::ExitCode,
> {
    let config_dir = modforge_core::paths::config_dir();
    match modforge_core::export_presets::ExportPresets::load(&config_dir) {
        Ok(presets) => Ok((config_dir, presets)),
        Err(e) => Err(runtime_error(&e.to_string())),
    }
}

/// `--export-preset <name>`: silent pack by preset name —
/// exactly `--export` with the preset's stored mod and
/// allowances.
fn export_preset_cli(name: &str, json: bool) -> std::process::ExitCode {
    let (_, presets) = match load_presets() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let Some(preset) = presets.presets.get(name) else {
        eprintln!(
            "export preset not found: {name} ({} saved; see --list-export-presets)",
            presets.presets.len()
        );
        return std::process::ExitCode::FAILURE;
    };
    export_cli(
        &preset.mod_id,
        json,
        preset.allow_incomplete_load,
        preset.allow_game_running,
    )
}

fn list_export_presets_cli(json: bool) -> std::process::ExitCode {
    let (_, presets) = match load_presets() {
        Ok(v) => v,
        Err(code) => return code,
    };
    if json {
        let rows: Vec<serde_json::Value> = presets
            .presets
            .iter()
            .map(|(name, preset)| {
                serde_json::json!({
                    "name": name,
                    "mod": preset.mod_id,
                    "allowIncompleteLoad": preset.allow_incomplete_load,
                    "allowGameRunning": preset.allow_game_running,
                })
            })
            .collect();
        println!("{}", serde_json::json!({"presets": rows}));
    } else if presets.presets.is_empty() {
        println!("No export presets saved (see --save-export-preset)");
    } else {
        for (name, preset) in &presets.presets {
            println!(
                "{name}  mod={}{}{}",
                preset.mod_id,
                if preset.allow_incomplete_load {
                    " allow-incomplete-load"
                } else {
                    ""
                },
                if preset.allow_game_running {
                    " allow-game-running"
                } else {
                    ""
                }
            );
        }
        println!("{} preset(s)", presets.presets.len());
    }
    std::process::ExitCode::SUCCESS
}

fn save_export_preset_cli(
    name: &str,
    mod_id: &str,
    allow_incomplete_load: bool,
    allow_game_running: bool,
) -> std::process::ExitCode {
    if !modforge_core::export_presets::preset_name_valid(name) {
        return usage_error(&format!("invalid preset name: {name:?}"));
    }
    let (config_dir, mut presets) = match load_presets() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let replaced = presets
        .presets
        .insert(
            name.to_owned(),
            modforge_core::export_presets::ExportPreset {
                mod_id: mod_id.to_owned(),
                allow_incomplete_load,
                allow_game_running,
                extra: Vec::new(),
            },
        )
        .is_some();
    match presets.save(&config_dir) {
        Ok(()) => {
            println!(
                "{} export preset {name} (mod={mod_id})",
                if replaced { "Updated" } else { "Saved" }
            );
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

fn delete_export_preset_cli(name: &str) -> std::process::ExitCode {
    let (config_dir, mut presets) = match load_presets() {
        Ok(v) => v,
        Err(code) => return code,
    };
    if presets.presets.remove(name).is_none() {
        eprintln!("export preset not found: {name}");
        return std::process::ExitCode::FAILURE;
    }
    match presets.save(&config_dir) {
        Ok(()) => {
            println!("Deleted export preset {name}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--fix-ptf <folder> [--apply]`: exact fixable entries
/// first (dry-run default); `--apply` backs originals up
/// under the config dir, then drops/cleans/re-packs.
fn fix_ptf_cli(folder: &std::path::Path, apply: bool, json: bool) -> std::process::ExitCode {
    let plan = match modforge_core::ptf_fix::plan_ptf_fix(folder) {
        Ok(plan) => plan,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let described: Vec<String> = plan
        .iter()
        .map(modforge_core::ptf_fix::PtfFixAction::describe)
        .collect();
    if !apply {
        if json {
            println!(
                "{}",
                serde_json::json!({"folder": folder.display().to_string(),
                                   "plan": described, "applied": false})
            );
        } else if described.is_empty() {
            println!("Nothing fixable in {}", folder.display());
        } else {
            for line in &described {
                println!("would {line}");
            }
            println!(
                "{} fix(es) planned; re-run with --apply to do them (originals backed up)",
                described.len()
            );
        }
        return std::process::ExitCode::SUCCESS;
    }
    if plan.is_empty() {
        if json {
            println!(
                "{}",
                serde_json::json!({"folder": folder.display().to_string(),
                                   "plan": [], "applied": [], "skipped": []})
            );
        } else {
            println!("Nothing fixable in {}", folder.display());
        }
        return std::process::ExitCode::SUCCESS;
    }
    // Unique backup dir: config/Backups/ptf-fix/<folder>,
    // suffixed rather than merged into an earlier backup.
    let base = modforge_core::paths::config_dir()
        .join("Backups")
        .join("ptf-fix")
        .join(folder.file_name().unwrap_or_default());
    let mut backup_dir = base.clone();
    let mut n = 2;
    while backup_dir.exists() {
        backup_dir = base.with_file_name(format!(
            "{}-{n}",
            base.file_name().unwrap_or_default().to_string_lossy()
        ));
        n += 1;
    }
    match modforge_core::ptf_fix::apply_ptf_fix(folder, &plan, &backup_dir) {
        Ok(outcome) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"folder": folder.display().to_string(),
                                       "applied": outcome.applied,
                                       "skipped": outcome.skipped,
                                       "backup": backup_dir.display().to_string()})
                );
            } else {
                for line in &outcome.applied {
                    println!("did {line}");
                }
                for line in &outcome.skipped {
                    eprintln!("{line}");
                }
                println!("Originals backed up in {}", backup_dir.display());
            }
            if outcome.skipped.is_empty() {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            }
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

fn configured_game_dir() -> Result<(std::path::PathBuf, String), std::process::ExitCode> {
    let config_dir = modforge_core::paths::config_dir();
    let (_, config) = load_config();
    if config.game_dir.trim().is_empty() {
        eprintln!("no game dir configured (see --settings)");
        return Err(std::process::ExitCode::FAILURE);
    }
    Ok((config_dir, config.game_dir))
}

/// `--list-mods [--json]`: mods in the configured game dir,
/// manifest fields only (no item load), sorted by folder.
fn list_mods_cli(json: bool) -> std::process::ExitCode {
    let (_, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let mods_folder = modforge_core::paths::mods_dir(&game_dir);
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&mods_folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    let mods: Vec<_> = dirs
        .iter()
        .map(|d| modforge_core::services::load_mod_manifest(d))
        .collect();
    // Corrupt-manifest warnings go to stderr so --json
    // stdout stays machine-readable.
    for warning in mods.iter().flat_map(|m| &m.load_warnings) {
        eprintln!("warning: {warning}");
    }
    if json {
        let rows: Vec<serde_json::Value> = mods
            .iter()
            .map(|m| {
                serde_json::json!({
                    "id": m.id, "name": m.name, "author": m.author,
                    "version": m.mod_version,
                    "supports": m.supports_game_versions,
                })
            })
            .collect();
        println!("{}", serde_json::json!({"mods": rows}));
    } else if mods.is_empty() {
        println!("No mods in {}", mods_folder.display());
    } else {
        for m in &mods {
            println!("{}  {}  {}  by {}", m.id, m.name, m.mod_version, m.author);
        }
        println!("{} mod(s)", mods.len());
    }
    std::process::ExitCode::SUCCESS
}

/// `--conflicts [--json]`: same scan + whitelist as the GUI
/// Conflicts page (workshop titles from cache only, no network).
/// Exit 1 when conflicts remain after the whitelist, for CI.
fn conflicts_cli(json: bool) -> std::process::ExitCode {
    let (config_dir, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let game = std::path::PathBuf::from(&game_dir);
    let mut roots = vec![(
        modforge_core::paths::mods_dir(&game_dir),
        modforge_core::conflicts::Source::Local,
    )];
    if let Some(ws) = modforge_core::conflicts::workshop_dir(&game) {
        roots.push((ws, modforge_core::conflicts::Source::Workshop));
    }
    let mut titles = modforge_core::conflicts::WorkshopTitles::load(
        config_dir.join("workshop-titles.properties"),
    );
    let scan = modforge_core::conflicts::scan(&roots, Some(&mut titles));
    for warning in &scan.warnings {
        eprintln!("warning: {warning}");
    }
    let prefs = modforge_core::conflicts::ConflictPrefs::load(
        &config_dir.join("conflict-checker.properties"),
    );
    let report = modforge_core::conflicts::ConflictReport::from_scan(&scan, &prefs.whitelist);
    if json {
        println!("{}", report.to_json());
    } else {
        print!("{}", modforge_core::conflicts::report_now(&report));
    }
    if report.conflicting_files > 0 {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

/// Validate one mod folder (manifest + PTF checker + table
/// XML checks over loose `Data/` files and `Data/*.pak`
/// entries). Exit 1 when any error-severity finding exists
/// (or the folder cannot be scanned), 0 when clean or
/// warnings/info only, 2 on usage errors — the same code
/// scheme as the other headless commands, for CI.
fn validate_cli(folder: &std::path::Path, json: bool) -> std::process::ExitCode {
    match modforge_core::validate::validate_mod_folder(folder) {
        Ok(report) => {
            if json {
                println!("{}", report.to_json());
            } else {
                print!("{}", report.to_text());
            }
            if report.has_errors() {
                std::process::ExitCode::FAILURE
            } else {
                std::process::ExitCode::SUCCESS
            }
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

fn show_settings() -> std::process::ExitCode {
    let (path, config) = load_config();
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
fn set_setting(key: &str, value: &str) -> std::process::ExitCode {
    let (path, mut config) = load_config();
    match config.set_setting(key, value) {
        Ok(canonical) => {
            if config.save(&path).is_ok() {
                println!("{canonical}");
                std::process::ExitCode::SUCCESS
            } else {
                log_cli_error(&format!("could not write {}", path.display()));
                eprintln!("error: could not write {}", path.display());
                std::process::ExitCode::FAILURE
            }
        }
        Err(e) => usage_error(&e.to_string()),
    }
}
