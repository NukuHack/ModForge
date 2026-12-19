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
    let argv0 = args.first().map_or("", String::as_str);
    if argv0.contains("modforge-tex") {
        return tex_cli::main_entry(&args[1..]);
    }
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
    // Argument-less commands reject trailing junk instead of
    // silently ignoring it (a typo'd flag must not look like
    // success in scripts/CI).
    if matches!(
        args.get(1).map(String::as_str),
        Some("--version" | "-V" | "--help" | "-h" | "--settings")
    ) && args.len() > 2
    {
        eprintln!("unexpected extra argument '{}' (try --help)", args[2]);
        return std::process::ExitCode::from(2);
    }
    match args.get(1).map(String::as_str) {
        Some("--version" | "-V") => {
            println!("ModForge {}", modforge_core::update::app_version());
            return std::process::ExitCode::SUCCESS;
        }
        Some("tex") => return tex_cli::main_entry(&args[2..]),
        Some("--scan-paks") => return scan_paks(&args[2..]),
        Some("--export-plan") => return export_plan_cli(&args[2..]),
        Some("--list-mods") => return list_mods_cli(&args[2..]),
        Some("--conflicts") => return conflicts_cli(&args[2..]),
        Some("--validate") => return validate_cli(&args[2..]),
        Some("--set") => return set_setting(&args[2..]),
        Some("--settings") => return show_settings(),
        Some("--help" | "-h") => {
            println!(
                "ModForge {}\n\nUSAGE:\n  ModForge                     start the GUI\n  \
                 ModForge tex …               texture converter CLI (see: ModForge tex --help)\n  \
                 ModForge --scan-paks [path]  load every .pak under path (recursive, default:\n                               \
                 the configured game dir's Data/) plus loose files, and report\n                               \
                 per pak what parsed and what did not\n  \
                 ModForge --export-plan MODID print what exporting that mod would write\n                               \
                 and prune, without writing anything (dry-run)\n  \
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
        Some(other) => {
            // A typo'd subcommand must not silently start the GUI.
            eprintln!("unknown argument: {other} (try --help)");
            return std::process::ExitCode::from(2);
        }
        None => {}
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
#[derive(Default)]
struct ScanFilter {
    summary: bool,
    by_ext: bool,
    failed_only: bool,
    hide_skipped: bool,
    grep: Option<String>,
    exts: Vec<String>,
    skip_exts: Vec<String>,
    limit: Option<usize>,
}

impl ScanFilter {
    fn shows(&self, failure: &modforge_core::services::PakScanFailure) -> bool {
        if self.hide_skipped && failure.reason.is_skipped() {
            return false;
        }
        if let Some(grep) = &self.grep {
            // grep is stored pre-lowercased; check both fields
            // without building a haystack string per failure
            let reason = failure.reason.to_string();
            let hit = modforge_core::util::contains_ignore_case(&failure.name, grep)
                || modforge_core::util::contains_ignore_case(&reason, grep)
                || (grep.contains(' ')
                    && format!("{} {}", failure.name, failure.reason)
                        .to_lowercase()
                        .contains(grep.as_str()));
            if !hit {
                return false;
            }
        }
        let file = failure.name.rsplit('/').next().unwrap_or(&failure.name);
        let ext = file.rfind('.').map_or("", |i| &file[i + 1..]);
        if !self.exts.is_empty() && !self.exts.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
            return false;
        }
        if self.skip_exts.iter().any(|e| {
            e.eq_ignore_ascii_case(ext)
                // `--skip-ext dds` also skips split parts
                // (x.dds.1, x.dds.1a, x.dds.a).
                || (e.eq_ignore_ascii_case("dds")
                    && file.to_ascii_lowercase().contains(".dds."))
        }) {
            return false;
        }
        true
    }
}

fn scan_paks(args: &[String]) -> std::process::ExitCode {
    let mut filter = ScanFilter::default();
    let mut audit_unused = false;
    let mut audit_json = false;
    let mut snapshot_arg: Option<String> = None;
    let mut diff_arg: Option<String> = None;
    let mut path_arg: Option<&str> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--audit-unused" => audit_unused = true,
            "--json" => audit_json = true,
            "--summary" => filter.summary = true,
            "--by-ext" => filter.by_ext = true,
            "--failed-only" => filter.failed_only = true,
            "--hide-skipped" | "--no-skipped" => filter.hide_skipped = true,
            "--snapshot" | "--diff" => {
                let Some(value) = iter.next() else {
                    return usage_error(&format!("{arg} needs a file argument"));
                };
                if arg == "--snapshot" {
                    snapshot_arg = Some(value.clone());
                } else {
                    diff_arg = Some(value.clone());
                }
            }
            "--grep" | "--ext" | "--skip-ext" | "--limit" => {
                let Some(value) = iter.next() else {
                    let what = match arg.as_str() {
                        "--grep" => "a text",
                        "--ext" | "--skip-ext" => "an extension",
                        _ => "a number",
                    };
                    return usage_error(&format!("{arg} needs {what} argument"));
                };
                match arg.as_str() {
                    "--grep" => filter.grep = Some(value.to_lowercase()),
                    "--ext" | "--skip-ext" => {
                        let target = if arg == "--ext" {
                            &mut filter.exts
                        } else {
                            &mut filter.skip_exts
                        };
                        target.extend(
                            value
                                .split(',')
                                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                                .filter(|e| !e.is_empty()),
                        );
                    }
                    _ => match value.parse::<usize>() {
                        Ok(n) => filter.limit = Some(n),
                        Err(_) => return usage_error("--limit needs a number argument"),
                    },
                }
            }
            "--help" | "-h" => {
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
                return std::process::ExitCode::SUCCESS;
            }
            other if other.starts_with("--") => {
                return usage_error(&format!(
                    "unknown --scan-paks option '{other}' (try --scan-paks --help)"
                ));
            }
            other => {
                if path_arg.is_some() {
                    return usage_error(&format!("unexpected extra argument '{other}'"));
                }
                path_arg = Some(other);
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
        let (_, config) = load_config();
        if config.game_dir.trim().is_empty() {
            return runtime_error(
                "no game directory configured; pass a path: ModForge --scan-paks <game-or-Data-dir>",
            );
        }
        std::path::Path::new(&config.game_dir).join("Data")
    };
    if audit_json && !audit_unused {
        return usage_error("--json only applies with --audit-unused");
    }
    if audit_unused && (snapshot_arg.is_some() || diff_arg.is_some()) {
        return usage_error("--audit-unused cannot combine with --snapshot/--diff");
    }
    if audit_unused
        && (filter.summary
            || filter.by_ext
            || filter.failed_only
            || filter.hide_skipped
            || filter.grep.is_some()
            || !filter.exts.is_empty()
            || !filter.skip_exts.is_empty())
    {
        // Display filters were parsed then silently dropped
        // in audit mode; only --limit/--json apply there.
        return usage_error(
            "--audit-unused takes only --limit/--json; display filters do not apply",
        );
    }
    if let (Some(snapshot), Some(diff)) = (&snapshot_arg, &diff_arg)
        && snapshot == diff
    {
        return usage_error("--snapshot and --diff must be different files");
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
                let file = failure.name.rsplit('/').next().unwrap_or(&failure.name);
                let lower = file.to_ascii_lowercase();
                let ext = if lower.contains(".dds.") {
                    "dds.*".to_owned()
                } else {
                    file.rfind('.')
                        .map_or_else(|| "(none)".to_owned(), |i| lower[i + 1..].to_owned())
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
fn export_plan_cli(args: &[String]) -> std::process::ExitCode {
    let [mod_id] = args else {
        eprintln!("usage: ModForge --export-plan <mod-id>");
        return std::process::ExitCode::from(2);
    };
    let config_dir = modforge_core::paths::config_dir();
    let mut forge = modforge_core::services::Forge::new(config_dir.clone());
    if forge.user_config.game_dir.trim().is_empty() {
        eprintln!("no game dir configured (see --settings)");
        return std::process::ExitCode::FAILURE;
    }
    forge.scan_mods();
    let Some(m) = forge.mods.iter().find(|m| &m.id == mod_id) else {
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

fn json_flag(args: &[String], cmd: &str) -> Result<bool, std::process::ExitCode> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        _ => Err(usage_error(&format!("usage: ModForge {cmd} [--json]"))),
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
fn list_mods_cli(args: &[String]) -> std::process::ExitCode {
    let json = match json_flag(args, "--list-mods") {
        Ok(j) => j,
        Err(code) => return code,
    };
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
        .filter_map(|d| modforge_core::services::load_mod_manifest(d))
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
fn conflicts_cli(args: &[String]) -> std::process::ExitCode {
    let json = match json_flag(args, "--conflicts") {
        Ok(j) => j,
        Err(code) => return code,
    };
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
    let titles = std::sync::Mutex::new(modforge_core::conflicts::WorkshopTitles::load(
        config_dir.join("workshop-titles.properties"),
    ));
    let resolver =
        |source: modforge_core::conflicts::Source, folder: &str, dir: &std::path::Path| {
            if let Some(name) = modforge_core::conflicts::manifest_name(dir) {
                return name;
            }
            if source == modforge_core::conflicts::Source::Workshop {
                if let Ok(mut t) = titles.lock()
                    && let Some(title) = t.title(folder)
                {
                    return title;
                }
                return format!("Workshop {folder}");
            }
            folder.to_owned()
        };
    let scan = modforge_core::conflicts::scan(&roots, &resolver);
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
fn validate_cli(args: &[String]) -> std::process::ExitCode {
    let Some((folder, json)) = modforge_core::validate::parse_validate_args(args) else {
        eprintln!("usage: ModForge --validate <mod-folder> [--json]");
        return std::process::ExitCode::from(2);
    };
    match modforge_core::validate::validate_mod_folder(&folder) {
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
fn set_setting(args: &[String]) -> std::process::ExitCode {
    let (key, value) = match args {
        [pair] => match pair.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => (k.trim(), v),
            _ => return usage_error("expected KEY=VALUE (see: ModForge --settings)"),
        },
        [key, value] => (key.as_str(), value.as_str()),
        _ => {
            eprintln!("usage: ModForge --set KEY=VALUE  (one setting at a time; see --settings)");
            return std::process::ExitCode::from(2);
        }
    };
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
