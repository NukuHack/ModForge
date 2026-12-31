//! Headless CLI commands (scan/export/presets/validate/…):
//! pure move out of `main.rs`, which keeps GUI startup and
//! dispatch. Exit codes: 0 success, 1 runtime, 2 usage.

/// Mirror a CLI error into the bug-report log (config dir).
pub fn log_cli_error(msg: &str) {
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

pub fn load_config() -> (std::path::PathBuf, modforge_core::user_config::UserConfig) {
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
pub fn print_scan_help() {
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

pub fn scan_paks(scan: &modforge_core::cli::ScanArgs) -> std::process::ExitCode {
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

/// Resolve a modid to its folder by manifest scan,
/// refusing a duplicate modid instead of guessing which
/// folder wins. Shared by --export and --export-plan.
fn resolve_mod_folder(
    game_dir: &str,
    mod_id: &str,
) -> Result<std::path::PathBuf, std::process::ExitCode> {
    let mods_folder = modforge_core::paths::mods_dir(game_dir);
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
    match matches.as_slice() {
        [only] => Ok(only.clone()),
        [] => {
            eprintln!(
                "mod not found: {mod_id} ({} mod folders scanned)",
                dirs.len()
            );
            Err(std::process::ExitCode::FAILURE)
        }
        many => Err(runtime_error(&format!(
            "modid {mod_id} is declared by {} folders ({}); rename one modid before exporting",
            many.len(),
            many.iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// `--export-plan <mod-id>`: dry-run export — print the pak
/// files an export would write and prune, writing nothing.
/// Only the target mod is full-loaded (like --export);
/// no game data load, so it stays fast for scripts/CI.
pub fn export_plan_cli(
    mod_id: &str,
    single_data_pak: bool,
    allow_large_mod: bool,
    pak_split_mib: Option<u64>,
    loose_overrides_last: bool,
) -> std::process::ExitCode {
    let config_dir = modforge_core::paths::config_dir();
    let (_, config) = load_config();
    if config.game_dir.trim().is_empty() {
        eprintln!("no game dir configured (see --settings)");
        return std::process::ExitCode::FAILURE;
    }
    let folder = match resolve_mod_folder(&config.game_dir, mod_id) {
        Ok(folder) => folder,
        Err(code) => return code,
    };
    let m = match modforge_core::services::load_mod_checked(
        &folder,
        modforge_core::services::IconLoading::from_bool(config.load_all_icons),
        if allow_large_mod {
            modforge_core::services::LargeModLoad::Allow
        } else {
            modforge_core::services::LargeModLoad::Refuse
        },
    ) {
        Ok(m) => m,
        Err(e) => return runtime_error(&format!("{e}; pass --allow-large-mod to load it anyway")),
    };
    for warning in &m.load_warnings {
        eprintln!("warning: {warning}");
    }
    let m = &m;
    let plan = modforge_core::services::export_plan_with_options(
        m,
        &config.game_dir,
        &config_dir,
        modforge_core::services::ExportOptions {
            allow_incomplete_load: false,
            single_data_pak,
            pak_split_limit: match pak_split_mib {
                Some(0) => None,
                Some(mib) => Some(mib * 1024 * 1024),
                None => config.pak_split_limit_bytes(),
            },
            loose_overrides_last: loose_overrides_last || config.loose_overrides_last,
        },
    );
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
pub fn export_cli(
    mod_id: &str,
    json: bool,
    allow_game_running: bool,
    allow_large_mod: bool,
    options: modforge_core::services::ExportOptions,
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
    let folder = match resolve_mod_folder(&config.game_dir, mod_id) {
        Ok(folder) => folder,
        Err(code) => return code,
    };
    let mut m = match modforge_core::services::load_mod_checked(
        &folder,
        modforge_core::services::IconLoading::from_bool(config.load_all_icons),
        if allow_large_mod {
            modforge_core::services::LargeModLoad::Allow
        } else {
            modforge_core::services::LargeModLoad::Refuse
        },
    ) {
        Ok(m) => m,
        Err(e) => return runtime_error(&format!("{e}; pass --allow-large-mod to load it anyway")),
    };
    // Load warnings to stderr so --json stdout stays clean.
    for warning in &m.load_warnings {
        eprintln!("warning: {warning}");
    }
    let done = match modforge_core::services::export_mod_full(
        &mut m,
        &config.game_dir,
        &config_dir,
        options,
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
pub fn export_preset_cli(name: &str, json: bool) -> std::process::ExitCode {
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
        preset.allow_game_running,
        // Presets store no large-mod confirmation: an
        // over-limit mod refuses with the flag named.
        false,
        modforge_core::services::ExportOptions {
            allow_incomplete_load: preset.allow_incomplete_load,
            single_data_pak: false,
            pak_split_limit: None,
            loose_overrides_last: false,
        },
    )
}

pub fn list_export_presets_cli(json: bool) -> std::process::ExitCode {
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

pub fn save_export_preset_cli(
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

pub fn delete_export_preset_cli(name: &str) -> std::process::ExitCode {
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
pub fn fix_ptf_cli(folder: &std::path::Path, apply: bool, json: bool) -> std::process::ExitCode {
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
    let backup_dir =
        modforge_core::ptf_fix::backup_dir_for(&modforge_core::paths::config_dir(), folder);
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

/// `--convert-ptf <folder> [--vanilla <path>] [--apply]
/// [--json] [--removals …]`: dry-run plan by default; the
/// vanilla source defaults to the configured game dir.
/// Exit 1 when tables were kept full for a reason the user
/// must see (removals/delete-all/guards) even on a
/// successful apply of the rest — scripts must not read a
/// partial conversion as complete.
pub fn convert_ptf_cli(
    folder: &std::path::Path,
    vanilla: Option<&std::path::Path>,
    apply: bool,
    json: bool,
    removals: modforge_core::ptf_convert::RemovalPolicy,
) -> std::process::ExitCode {
    use modforge_core::ptf_convert::{apply_convert_ptf, plan_convert_ptf, TableAction};
    let vanilla_path;
    let vanilla = if let Some(path) = vanilla {
        path
    } else {
        let (_, config) = load_config();
        if config.game_dir.trim().is_empty() {
            return runtime_error(
                    "no vanilla source: pass --vanilla <game-folder|Data|Tables.pak|extracted> or configure the game dir (see --settings)",
                );
        }
        vanilla_path = std::path::PathBuf::from(config.game_dir);
        &vanilla_path
    };
    let plan = match plan_convert_ptf(folder, vanilla, removals) {
        Ok(plan) => plan,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let kept: Vec<String> = plan
        .tables
        .iter()
        .filter(|t| matches!(t.action, TableAction::KeepFull { .. }))
        .map(modforge_core::ptf_convert::TableConversion::describe)
        .collect();
    if !apply {
        if json {
            println!(
                "{}",
                serde_json::json!({
                    "folder": folder.display().to_string(),
                    "mod_id": plan.mod_id,
                    "vanilla_source": plan.vanilla_source,
                    "removals": plan.removals.as_str(),
                    "plan": plan.describe_lines(),
                    "actionable": plan.actionable(),
                    "kept_full": kept,
                    "applied": false,
                })
            );
        } else {
            for line in plan.describe_lines() {
                println!("{line}");
            }
            if plan.has_work() {
                println!(
                    "{} table(s) would change; re-run with --apply to convert (originals backed up, checker re-run, rollback on failure)",
                    plan.actionable()
                );
            } else {
                println!("Nothing to convert.");
            }
        }
        return if kept.is_empty() {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    if !plan.has_work() {
        if json {
            println!(
                "{}",
                serde_json::json!({
                    "folder": folder.display().to_string(),
                    "plan": plan.describe_lines(),
                    "applied": [],
                    "kept_full": kept,
                })
            );
        } else {
            for line in plan.describe_lines() {
                println!("{line}");
            }
            println!("Nothing to convert.");
        }
        return if kept.is_empty() {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    let backup_dir = modforge_core::ptf_fix::backup_dir_for_kind(
        &modforge_core::paths::config_dir(),
        folder,
        "ptf-convert",
    );
    match apply_convert_ptf(folder, &plan, &backup_dir) {
        Ok(outcome) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "folder": folder.display().to_string(),
                        "applied": outcome.applied,
                        "warnings": outcome.warnings,
                        "kept_full": kept,
                        "validation": outcome.validation,
                        "backup": backup_dir.display().to_string(),
                    })
                );
            } else {
                for line in &outcome.applied {
                    println!("did {line}");
                }
                for line in &kept {
                    println!("{line}");
                }
                for warning in &outcome.warnings {
                    eprintln!("warning: {warning}");
                }
                println!("{}", outcome.validation);
                println!("Originals backed up in {}", backup_dir.display());
                println!(
                    "Provenance: {}",
                    folder.join("ptf-conversion.txt").display()
                );
            }
            if kept.is_empty() {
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
/// metadata only (manifest, config, content inventory; no
/// item load), alphabetical by name (folder-name fallback),
/// like the Mods page.
pub fn list_mods_cli(json: bool) -> std::process::ExitCode {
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
    let mut mods: Vec<_> = dirs
        .iter()
        .map(|d| modforge_core::services::load_mod_metadata(d))
        .collect();
    modforge_core::services::sort_mods_by_name(&mut mods);
    // Corrupt-manifest warnings go to stderr so --json
    // stdout stays machine-readable.
    for warning in mods.iter().flat_map(|m| &m.load_warnings) {
        eprintln!("warning: {warning}");
    }
    if json {
        let rows: Vec<serde_json::Value> = mods
            .iter()
            .map(|m| {
                let content: serde_json::Map<String, serde_json::Value> =
                    modforge_core::inventory::ContentKind::ALL
                        .into_iter()
                        .map(|kind| (kind.key().to_owned(), m.content[kind].into()))
                        .collect();
                serde_json::json!({
                    "id": m.id, "name": m.name, "author": m.author,
                    "version": m.mod_version,
                    "supports": m.supports_game_versions,
                    "content": content,
                })
            })
            .collect();
        println!("{}", serde_json::json!({"mods": rows}));
    } else if mods.is_empty() {
        println!("No mods in {}", mods_folder.display());
    } else {
        for m in &mods {
            println!(
                "{}  {}  {}  by {}  [{}]",
                m.id,
                m.name,
                m.mod_version,
                m.author,
                m.content.summary()
            );
        }
        println!("{} mod(s)", mods.len());
    }
    std::process::ExitCode::SUCCESS
}

/// `--conflicts [--json]`: same scan + whitelist as the GUI
/// Conflicts page (workshop titles from cache only, no network).
/// Exit 1 when conflicts remain after the whitelist, for CI.
pub fn conflicts_cli(json: bool) -> std::process::ExitCode {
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
pub fn validate_cli(folder: &std::path::Path, json: bool) -> std::process::ExitCode {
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

pub fn show_settings() -> std::process::ExitCode {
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
pub fn set_setting(key: &str, value: &str) -> std::process::ExitCode {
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

/// `--repack <archive> [--backup|--replace|--suffixed]`:
/// rewrite any supported archive (`.pak`/`.zip`/`.7z`/`.rar`/
/// `.tar`/`.tar.gz`) as a `.pak` beside it with ModForge
/// compression. Without a choice flag it refuses when the
/// output already exists — the headless spelling of the
/// GUI's popup, never an implied overwrite.
pub fn repack_cli(
    input: &std::path::Path,
    choice: Option<modforge_core::archive::RepackChoice>,
) -> std::process::ExitCode {
    match modforge_core::archive::repack_archive(
        input,
        choice,
        &modforge_core::archive::RarExtractor::InProcess,
    ) {
        Ok(report) => {
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            println!(
                "re-packed {} entries: {} ({}) -> {} ({})",
                report.entries,
                report.input.display(),
                modforge_core::util::human_bytes(report.input_bytes),
                report.output.display(),
                modforge_core::util::human_bytes(report.output_bytes),
            );
            if let Some(backup) = &report.backup {
                println!("previous output backed up to {}", backup.display());
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--export-glb <model> <output.glb> [--objectdir <root>]
/// [--converter <path>] [--blender <path>] [--open-blender]
/// [--overwrite]`: model export headless — the same
/// core pipeline as the Browser Files actions. The source
/// root (game dir / Data / mod folder / extracted tree) is
/// indexed pak-central-directory-only; without `--objectdir`
/// only the model's own folder resolves companions/material/
/// textures. Overwrite is never implied.
#[allow(
    clippy::too_many_arguments,
    reason = "one flag per CLI option, parsed in core"
)]
pub fn export_glb_cli(
    model: &std::path::Path,
    output: &std::path::Path,
    objectdir: Option<&std::path::Path>,
    converter: Option<&std::path::Path>,
    blender: Option<&std::path::Path>,
    open_blender: bool,
    overwrite: bool,
) -> std::process::ExitCode {
    use modforge_core::model_export::{
        discover_tool, export_glb, open_in_blender, open_in_blender_script, ExportOptions,
        IndexedModelSource, ToolDiscovery, ToolKind, UvOutcome,
    };
    let config_dir = modforge_core::paths::config_dir();
    let (_, config) = load_config();
    let converter_setting = converter.map_or_else(
        || config.converter_path.clone(),
        |p| p.display().to_string(),
    );
    let converter = match discover_tool(
        ToolKind::Converter,
        &ToolDiscovery::for_app(&converter_setting, &config_dir),
    ) {
        Ok(found) => found,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let blender_path = if open_blender {
        let blender_setting =
            blender.map_or_else(|| config.blender_path.clone(), |p| p.display().to_string());
        match discover_tool(
            ToolKind::Blender,
            &ToolDiscovery::for_app(&blender_setting, &config_dir),
        ) {
            Ok(found) => Some(found),
            Err(e) => return runtime_error(&e.to_string()),
        }
    } else {
        None
    };
    if !model.is_file() {
        return runtime_error(&format!("model file not found: {}", model.display()));
    }
    let model_bytes = match std::fs::read(model) {
        Ok(bytes) => bytes,
        Err(e) => return runtime_error(&format!("could not read {}: {e}", model.display())),
    };
    // Index the source root; the model's inner path is its
    // path under that root (Data/ stripped), else its name.
    let root = objectdir.map_or_else(
        || {
            model.parent().map_or_else(
                || std::path::PathBuf::from("."),
                std::path::Path::to_path_buf,
            )
        },
        std::path::Path::to_path_buf,
    );
    let index_root = {
        let data = root.join("Data");
        if data.is_dir() && !root.ends_with("Data") {
            data
        } else {
            root
        }
    };
    let (entries, skipped) = modforge_core::files::collect_file_index(&index_root);
    if skipped > 0 {
        eprintln!(
            "warning: {skipped} source pak(s) unreadable under {}",
            index_root.display()
        );
    }
    let model_inner = model
        .canonicalize()
        .ok()
        .zip(index_root.canonicalize().ok())
        .and_then(|(model_abs, root_abs)| {
            model_abs
                .strip_prefix(&root_abs)
                .ok()
                .map(modforge_core::util::slash_path)
        })
        .unwrap_or_else(|| {
            model.file_name().map_or_else(
                || "model.cgf".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            )
        });
    let source = IndexedModelSource::new(&entries);
    let options = ExportOptions {
        overwrite,
        ..ExportOptions::new(converter)
    };
    match export_glb(&source, &model_inner, Some(model_bytes), output, &options) {
        Ok(report) => {
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            for missing in &report.missing_textures {
                eprintln!("warning: texture not found in source: {missing}");
            }
            if let Some((inner, how)) = &report.material {
                println!("material: {inner} ({})", how.describe());
            } else if report.parts.len() <= 1 {
                println!("material: none resolved");
            }
            if let Some((inner, how)) = &report.skeleton {
                println!("skeleton: {inner} ({})", how.describe());
            }
            for part in &report.parts {
                let uv = match &part.uv {
                    UvOutcome::Injected { vertices } => {
                        format!("; UVs injected ({vertices} vertices)")
                    }
                    UvOutcome::AlreadyPresent => "; UVs present".to_owned(),
                    UvOutcome::Unproven => "; UVs unproven (see warnings)".to_owned(),
                    UvOutcome::NotApplicable => String::new(),
                };
                println!(
                    "part {}: {} -> {} ({} mesh(es){uv})",
                    part.name,
                    part.model_inner,
                    part.output.display(),
                    part.glb.meshes
                );
            }
            println!("staged {} file(s)", report.staged.len());
            println!("wrote {}", report.output.display());
            if let Some(script) = &report.blender_script {
                println!("Blender import script: {}", script.display());
            }
            if let Some(blender) = blender_path {
                let opened = match &report.blender_script {
                    Some(script) => open_in_blender_script(&blender, script),
                    None => open_in_blender(&blender, &report.output),
                };
                match opened {
                    Ok(script) => {
                        println!("opened in Blender (import script {})", script.display());
                        std::process::ExitCode::SUCCESS
                    }
                    Err(e) => runtime_error(&e.to_string()),
                }
            } else {
                std::process::ExitCode::SUCCESS
            }
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--native-mods [--json]`: native (ASI/DLL) mods in the
/// configured game folder, recognition only.
pub fn native_mods_cli(json: bool) -> std::process::ExitCode {
    let (_, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let report = modforge_core::native_mod::scan_game_native(std::path::Path::new(&game_dir));
    if json {
        let entries: Vec<serde_json::Value> = report
            .entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "path": e.rel,
                    "kind": e.kind.name(),
                    "loads": e.kind.loads(),
                    "size": e.size,
                    "ini": e.ini.as_ref().map(|p| p.display().to_string()),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({"entries": entries, "warnings": report.warnings, "notes": report.notes})
        );
    } else {
        print!("{}", report.to_text());
    }
    std::process::ExitCode::SUCCESS
}

/// `--native-disable/--native-enable <path> [--apply]`:
/// exact rename plan; the rename is the disable.
pub fn native_toggle_cli(
    path: &std::path::Path,
    enable: bool,
    apply: bool,
) -> std::process::ExitCode {
    match modforge_core::native_mod::plan_toggle(path, enable) {
        Ok((from, to)) => {
            println!(
                "{} {} -> {}",
                if enable { "enable" } else { "disable" },
                from.display(),
                to.display()
            );
            if !apply {
                println!(
                    "dry-run; re-run with --apply to rename (the renamed file is its own backup)"
                );
                return std::process::ExitCode::SUCCESS;
            }
            match std::fs::rename(&from, &to) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(e) => runtime_error(&e.to_string()),
            }
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--native-ini-set <ini> <section> <key> <value> [--apply]`.
pub fn native_ini_set_cli(
    path: &std::path::Path,
    section: &str,
    key: &str,
    value: &str,
    apply: bool,
) -> std::process::ExitCode {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => return runtime_error(&format!("{}: {e}", path.display())),
    };
    let new_text = modforge_core::native_mod::set_ini_value(&text, section, key, value);
    println!("[{section}] {key} = {value}  in {}", path.display());
    if !apply {
        println!("dry-run; re-run with --apply (original backed up to <name>.ini.modforge.bak, comments preserved)");
        return std::process::ExitCode::SUCCESS;
    }
    match modforge_core::native_mod::save_ini_text(path, &new_text) {
        Ok(backup) => {
            println!("written; backup {}", backup.display());
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--native-install <archive.zip> [--apply]`: exact
/// destinations first; ambiguous layouts refuse whole.
pub fn native_install_cli(archive: &std::path::Path, apply: bool) -> std::process::ExitCode {
    let (_, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let names = match modforge_core::native_mod::zip_entry_names(archive) {
        Ok(names) => names,
        Err(e) => {
            return runtime_error(&format!(
                "{}: {e} (native install reads zip-like archives; other formats are recognition-only)",
                archive.display()
            ));
        }
    };
    let steps = match modforge_core::native_mod::plan_native_archive(
        &names,
        std::path::Path::new(&game_dir),
    ) {
        Ok(steps) => steps,
        Err(problems) => {
            eprintln!("refusing native install of {}:", archive.display());
            for problem in &problems {
                eprintln!("  {problem}");
            }
            return std::process::ExitCode::FAILURE;
        }
    };
    for step in &steps {
        println!(
            "{} -> {} [{}]",
            step.entry,
            step.dest.display(),
            step.kind.name()
        );
    }
    if !apply {
        println!("dry-run; re-run with --apply to install exactly these files (never overwrites)");
        return std::process::ExitCode::SUCCESS;
    }
    match modforge_core::native_mod::apply_native_archive(archive, &steps) {
        Ok(written) => {
            println!("installed {} file(s)", written.len());
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--scaffold-sound-pack <mod-folder> [--apply]`.
pub fn scaffold_sound_pack_cli(folder: &std::path::Path, apply: bool) -> std::process::ExitCode {
    let report = match modforge_core::validate::validate_mod_folder(folder) {
        Ok(report) => report,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let Some(mod_id) = report.mod_id else {
        return runtime_error(&format!(
            "{}: no parseable mod.manifest modid to name the pack after",
            folder.display()
        ));
    };
    let dest = folder
        .join("SoundFramework")
        .join(format!("{mod_id}_sounds.ini"));
    println!("create {} (Sound Framework pack scaffold)", dest.display());
    if !apply {
        println!("dry-run; re-run with --apply (refuses to overwrite an existing pack)");
        return std::process::ExitCode::SUCCESS;
    }
    match modforge_core::framework_authoring::scaffold_sound_pack(folder, &mod_id) {
        Ok(dest) => {
            println!("written {}", dest.display());
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--anim-patch <vanilla.adb> <modified.adb> <mod-id>
/// <output> [--apply]`.
pub fn anim_patch_cli(
    vanilla: &std::path::Path,
    modified: &std::path::Path,
    mod_id: &str,
    output: &std::path::Path,
    apply: bool,
) -> std::process::ExitCode {
    let expected =
        modforge_core::framework_authoring::adb_patch_name(&vanilla.display().to_string(), mod_id);
    let out_name = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !out_name.eq_ignore_ascii_case(&expected) {
        return runtime_error(&format!(
            "output must be named {expected} (the Animation Framework keys patches by <database>__<modid>.adb), got {out_name}"
        ));
    }
    let parse = |path: &std::path::Path| {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| modforge_core::adb::AnimDb::parse(&bytes))
    };
    let (Some(vanilla_db), Some(modified_db)) = (parse(vanilla), parse(modified)) else {
        return runtime_error("vanilla/modified .adb unreadable or not an <AnimDB> document");
    };
    let patch = modforge_core::framework_authoring::adb_patch(&vanilla_db, &modified_db);
    println!(
        "{}: {} changed option(s), {} removed, {} changed blend variant(s), {} new sub-database(s)",
        output.display(),
        patch.changed_options,
        patch.removed_options,
        patch.changed_blends,
        patch.added_sub_dbs
    );
    for warning in &patch.warnings {
        eprintln!("warning: {warning}");
    }
    if patch.is_empty() {
        println!("modified database matches vanilla; no patch written");
        return std::process::ExitCode::SUCCESS;
    }
    if !apply {
        println!("dry-run; re-run with --apply to write exactly this patch file");
        return std::process::ExitCode::SUCCESS;
    }
    if output.symlink_metadata().is_ok() {
        return runtime_error(&format!(
            "refusing to overwrite existing {}",
            output.display()
        ));
    }
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty())
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return runtime_error(&e.to_string());
    }
    match std::fs::write(output, patch.db.serialize_bytes()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--hotpak [--json]`: detect KCD2Tools HotPak (dev-only
/// upstream tool) in the configured game folder.
pub fn hotpak_cli(json: bool) -> std::process::ExitCode {
    let (_, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let found = modforge_core::hotpak::detect_hotpak(std::path::Path::new(&game_dir));
    if json {
        let installs: Vec<serde_json::Value> = found
            .iter()
            .map(|f| {
                serde_json::json!({
                    "asi": f.asi.display().to_string(),
                    "disabled": f.disabled,
                    "ini": f.ini.as_ref().map(|p| p.display().to_string()),
                    "paks": f.paks_value,
                    "log": f.log.as_ref().map(|p| p.display().to_string()),
                })
            })
            .collect();
        println!("{}", serde_json::json!({ "hotpak": installs }));
    } else if found.is_empty() {
        println!(
            "HotPak not found in {game_dir} (dev tool, still in development upstream; \
             do not use in normal play). Get it from {}",
            modforge_core::hotpak::HOTPAK_URL
        );
    } else {
        for f in &found {
            println!(
                "HotPak{}: {}\n  ini: {}\n  Paks={}\n  log: {}",
                if f.disabled { " (disabled)" } else { "" },
                f.asi.display(),
                f.ini.as_ref().map_or_else(
                    || format!("{} (missing)", f.ini_path().display()),
                    |p| p.display().to_string()
                ),
                f.paks_value.as_deref().unwrap_or("(unset)"),
                f.log
                    .as_ref()
                    .map_or_else(|| "(none yet)".to_owned(), |p| p.display().to_string()),
            );
            if let Some(log) = &f.log
                && let Some(tail) = modforge_core::hotpak::log_tail(log, 5)
            {
                for line in tail {
                    println!("  log| {line}");
                }
            }
        }
    }
    std::process::ExitCode::SUCCESS
}

/// `--hotpak-point <exported.pak> [--apply]`: point the
/// detected HotPak's `Paks=` at one pak. Whole-value
/// replace (upstream list separator unproven), previous
/// value named, INI backed up. Dry-run unless `--apply`.
pub fn hotpak_point_cli(pak: &std::path::Path, apply: bool) -> std::process::ExitCode {
    let (_, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let found = modforge_core::hotpak::detect_hotpak(std::path::Path::new(&game_dir));
    let Some(install) = found.iter().find(|f| !f.disabled).or_else(|| found.first()) else {
        return runtime_error(&format!(
            "HotPak not found in {game_dir}; nothing to point (dev tool: {})",
            modforge_core::hotpak::HOTPAK_URL
        ));
    };
    if install.disabled {
        println!(
            "warning: {} is renamed off (.asi.disabled); pointing its INI anyway",
            install.asi.display()
        );
    }
    let ini = install.ini_path();
    println!(
        "Paks= in {}: {:?} -> {:?}",
        ini.display(),
        install.paks_value.as_deref().unwrap_or("(unset)"),
        pak.display().to_string()
    );
    if !apply {
        println!("dry-run; re-run with --apply to write (previous INI backed up as .modforge.bak)");
        return std::process::ExitCode::SUCCESS;
    }
    match modforge_core::hotpak::point_paks(&ini, pak) {
        Ok((previous, backup)) => {
            println!(
                "pointed at {}; previous Paks={:?}{}",
                pak.display(),
                previous.as_deref().unwrap_or("(unset)"),
                backup.map_or_else(String::new, |b| format!("; backup {}", b.display()))
            );
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--xsd-list [--json]`: schemas in the configured game
/// folder (discovery only; nothing is loaded into the GUI).
pub fn xsd_list_cli(json: bool) -> std::process::ExitCode {
    let (_, game_dir) = match configured_game_dir() {
        Ok(v) => v,
        Err(code) => return code,
    };
    let schemas = modforge_core::xsd::discover_schemas(std::path::Path::new(&game_dir));
    if json {
        println!("{}", serde_json::json!({ "schemas": schemas }));
    } else if schemas.is_empty() {
        println!("no .xsd schemas found under {game_dir}/Data (loose or in Data/*.pak)");
    } else {
        for schema in &schemas {
            println!("{schema}");
        }
    }
    std::process::ExitCode::SUCCESS
}

/// `--xsd-check <schema> <file.xml> [--json]`: validate
/// one document against one schema with named issues.
/// Exit 1 when any violation (not unknown-attribute
/// warning) is found.
pub fn xsd_check_cli(schema: &str, xml: &std::path::Path, json: bool) -> std::process::ExitCode {
    let game_dir = configured_game_dir()
        .map(|(_, dir)| dir)
        .unwrap_or_default();
    let schema = match modforge_core::xsd::read_schema(std::path::Path::new(&game_dir), schema) {
        Ok(schema) => schema,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let bytes = match std::fs::read(xml) {
        Ok(bytes) => bytes,
        Err(e) => return runtime_error(&format!("{}: {e}", xml.display())),
    };
    let Some(root) = modforge_core::xml::parse(&bytes) else {
        return runtime_error(&format!("{}: malformed XML", xml.display()));
    };
    let issues = modforge_core::xsd::validate_xml(&schema, &root);
    let violations = issues
        .iter()
        .filter(|i| i.kind != modforge_core::xsd::XsdIssueKind::UnknownAttr)
        .count();
    if json {
        let list: Vec<serde_json::Value> = issues
            .iter()
            .map(|i| {
                serde_json::json!({
                    "kind": i.kind.name(),
                    "location": i.location,
                    "detail": i.detail,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "issues": list,
                "violations": violations,
                "unverifiablePatterns": schema.unverifiable_patterns,
            })
        );
    } else {
        for issue in &issues {
            println!("{issue}");
        }
        for name in &schema.unverifiable_patterns {
            println!("note: pattern facet of simpleType {name} not verified (no regex engine)");
        }
        println!(
            "{} issue(s), {violations} violation(s) in {}",
            issues.len(),
            xml.display()
        );
    }
    if violations > 0 {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

/// `--blacksmith-recipe <mod-folder> <spec.json>
/// [--dry-run] [--json]`: build one recipe bundle into a
/// mod folder from a JSON spec (see GUIDE). The vanilla
/// pool (configured game dir's `Data/Tables.pak`) validates
/// ingredient/product references and resolves
/// `template_recipe_id` when available; a named template
/// that cannot be resolved is an error, never a silent
/// minimal-shape build. Applies with folder backup +
/// export + folder check + rollback unless `--dry-run`
/// only prints the plan. Exit 1 on plan errors/failure.
pub fn blacksmith_recipe_cli(
    folder: &std::path::Path,
    spec_path: &std::path::Path,
    dry_run: bool,
    json: bool,
) -> std::process::ExitCode {
    let spec_text = match std::fs::read_to_string(spec_path) {
        Ok(text) => text,
        Err(e) => {
            return runtime_error(&format!("cannot read spec {}: {e}", spec_path.display()));
        }
    };
    let spec = match modforge_core::blacksmith_recipe::RecipeSpec::from_json(&spec_text) {
        Ok(spec) => spec,
        Err(e) => return runtime_error(&e),
    };
    let (_, config) = load_config();
    let tables_pak = modforge_core::paths::data_dir(&config.game_dir).join("Tables.pak");
    let pool: Vec<modforge_core::model::ModItem> = if tables_pak.is_file() {
        let (items, skipped, _) = modforge_core::services::load_pak_items_counted(&tables_pak);
        if skipped > 0 {
            eprintln!(
                "warning: {skipped} Tables.pak entr{} could not be read; reference checks may be incomplete",
                if skipped == 1 { "y" } else { "ies" }
            );
        }
        items
    } else {
        Vec::new()
    };
    let template = match &spec.template_recipe_id {
        Some(template_id) => {
            match modforge_core::blacksmith_recipe::template_from_pool(&pool, template_id) {
                Some(template) => Some(template),
                None => {
                    return runtime_error(&format!(
                        "template recipe '{template_id}' not found in {} (set the game dir in Settings so vanilla templates load)",
                        tables_pak.display()
                    ));
                }
            }
        }
        None => None,
    };
    let pool_refs: Vec<&modforge_core::model::ModItem> = pool.iter().collect();
    let known = if pool_refs.is_empty() {
        None
    } else {
        Some(pool_refs.as_slice())
    };
    let config_dir = modforge_core::paths::config_dir();
    let done = match modforge_core::blacksmith_recipe::apply_to_folder(
        folder,
        &spec,
        known,
        template.as_ref(),
        &config_dir,
        dry_run,
    ) {
        Ok(done) => done,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let plan = &done.plan;
    if json {
        println!(
            "{}",
            serde_json::json!({
                "recipe_id": plan.recipe_id,
                "document_id": plan.document_id,
                "perk_id": plan.perk_id,
                "dry_run": dry_run,
                "rows": plan.rows.iter().map(|row| serde_json::json!({
                    "class": row.item.entry.class,
                    "id": row.item.id,
                    "file": format!("Data/{}", row.inner_path),
                })).collect::<Vec<_>>(),
                "localization": plan.localization.iter().map(|(lang, key, text)| serde_json::json!({
                    "language": lang.name(),
                    "key": key,
                    "text": text,
                })).collect::<Vec<_>>(),
                "issues": plan.issues.iter().map(|issue| serde_json::json!({
                    "severity": match issue.severity {
                        modforge_core::blacksmith_recipe::IssueSeverity::Error => "error",
                        modforge_core::blacksmith_recipe::IssueSeverity::Warning => "warning",
                    },
                    "message": issue.message,
                })).collect::<Vec<_>>(),
                "applied": done.applied.is_some(),
                "backup_dir": done.backup_dir.as_ref().map(|p| p.display().to_string()),
                "check": done.check_summary,
            })
        );
    } else {
        print!("{}", plan.to_text());
        if dry_run {
            println!("Dry run: nothing written.");
        } else {
            println!("Built recipe {} into {}", plan.recipe_id, folder.display());
            if let Some(backup) = &done.backup_dir {
                println!("  folder backup: {}", backup.display());
            }
            if let Some(check) = &done.check_summary {
                println!("  folder check: {check}");
            }
        }
    }
    if plan.has_errors() {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

/// `--compile-model <model.fbx|.dae> <mod-folder> …`:
/// stage 3 round-trip compile through the official
/// rc.exe into loose mod files (existing export packs).
#[allow(clippy::too_many_arguments, reason = "one flag per CLI option")]
pub fn compile_model_cli(
    source: &std::path::Path,
    mod_dir: &std::path::Path,
    rc: Option<&std::path::Path>,
    wine: Option<&std::path::Path>,
    base: Option<&std::path::Path>,
    overwrite: bool,
) -> std::process::ExitCode {
    use modforge_core::model_compile::{compile_model, discover_rc, CompileOptions, ModelManifest};
    let (_, config) = load_config();
    let rc_setting = rc.map_or_else(|| config.rc_path.clone(), |p| p.display().to_string());
    let game_dir = (!config.game_dir.trim().is_empty())
        .then(|| std::path::PathBuf::from(config.game_dir.trim()));
    let rc_path = match discover_rc(
        &rc_setting,
        &modforge_core::paths::config_dir(),
        game_dir.as_deref(),
    ) {
        Ok(found) => found,
        Err(e) => return runtime_error(&e.to_string()),
    };
    let sidecar = source
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("modforge-model.json");
    let manifest = if sidecar.is_file() {
        match std::fs::read(&sidecar)
            .map_err(|e| format!("could not read {}: {e}", sidecar.display()))
            .and_then(|bytes| ModelManifest::parse(&bytes).map_err(|e| e.to_string()))
        {
            Ok(manifest) => Some(manifest),
            Err(e) => return runtime_error(&e),
        }
    } else {
        None
    };
    let base_model = match base {
        Some(path) => match std::fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                return runtime_error(&format!("could not read {}: {e}", path.display()));
            }
        },
        None => None,
    };
    let options = CompileOptions {
        wine: wine.map(std::path::Path::to_path_buf),
        overwrite,
        base_model,
        ..CompileOptions::new(rc_path)
    };
    match compile_model(source, manifest.as_ref(), mod_dir, &options) {
        Ok(report) => {
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            for name in &report.grafted {
                println!("grafted helper/physics: {name}");
            }
            for (inner, path) in &report.written {
                println!("wrote {inner} -> {}", path.display());
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--install-blender-addon [<dir>] [--overwrite]`: the
/// explicit add-on install; nothing installs silently.
pub fn install_blender_addon_cli(
    dir: Option<&std::path::Path>,
    overwrite: bool,
) -> std::process::ExitCode {
    use modforge_core::model_compile::{blender_addons_dirs, install_blender_addon};
    let dir = match dir {
        Some(dir) => dir.to_path_buf(),
        None => match blender_addons_dirs().into_iter().next() {
            Some(found) => found,
            None => {
                return runtime_error("no Blender addons folder detected; pass one explicitly");
            }
        },
    };
    match install_blender_addon(&dir, overwrite) {
        Ok(install) => {
            if install.already_current {
                println!("already current: {}", install.path.display());
            } else {
                println!(
                    "installed {} (enable it in Blender Preferences > Add-ons)",
                    install.path.display()
                );
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}

/// `--tbl-info <file.tbl> [--json]`: structural inspection
/// of one binary table. Exit 1 when broken; an unknown
/// format version is reported, not guessed at.
pub fn tbl_info_cli(file: &std::path::Path, json: bool) -> std::process::ExitCode {
    // Vanilla tables top out near 3 MiB; the cap only
    // stops a stray huge file being slurped whole.
    const MAX_TBL_BYTES: u64 = 512 * 1024 * 1024;
    match std::fs::metadata(file) {
        Ok(meta) if meta.len() > MAX_TBL_BYTES => {
            return runtime_error(&format!(
                "{}: {} byte(s) is implausibly large for a .tbl (cap {MAX_TBL_BYTES})",
                file.display(),
                meta.len()
            ));
        }
        Ok(_) => {}
        Err(e) => return runtime_error(&format!("{}: {e}", file.display())),
    }
    let data = match std::fs::read(file) {
        Ok(data) => data,
        Err(e) => return runtime_error(&format!("{}: {e}", file.display())),
    };
    match modforge_core::tbl::inspect_tbl(&data) {
        Ok(info) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "file": file.display().to_string(),
                        "bytes": data.len(),
                        "version": info.version,
                        "schemaHash": format!("{:#018x}", info.schema_hash),
                        "tableVersion": info.table_version,
                        "rowCount": info.row_count,
                        "rowSize": info.row_size,
                        "stringCount": info.strings.len(),
                        "duplicateStrings": info.duplicate_strings,
                        "strings": info.strings,
                    })
                );
            } else {
                println!("{} ({} bytes)", file.display(), data.len());
                println!("  format version: {}", info.version);
                println!("  schema hash:    {:#018x}", info.schema_hash);
                println!("  table version:  {}", info.table_version);
                if let Some(size) = info.row_size {
                    println!("  rows:           {} x {size} bytes", info.row_count);
                } else {
                    println!("  rows:           0");
                }
                println!(
                    "  strings:        {} ({} duplicate(s))",
                    info.strings.len(),
                    info.duplicate_strings
                );
                for (i, s) in info.strings.iter().enumerate() {
                    println!("    [{i}] {s}");
                }
                println!("  note: row columns are schema-defined and not decoded");
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "file": file.display().to_string(),
                        "bytes": data.len(),
                        "error": e.to_string(),
                    })
                );
                std::process::ExitCode::FAILURE
            } else {
                runtime_error(&format!("{}: {e}", file.display()))
            }
        }
    }
}

/// `--native-package <folder> <output.zip>
/// [--kcse-mod <mod>] [--apply]`: exact contents first
/// (the confirmation), manifest included in the list;
/// `--apply` writes the zip, never overwriting and never
/// executing anything in the folder.
pub fn native_package_cli(
    folder: &std::path::Path,
    output: &std::path::Path,
    kcse_mod: Option<&str>,
    apply: bool,
) -> std::process::ExitCode {
    let entries = match modforge_core::native_mod::plan_native_package(folder, kcse_mod) {
        Ok(entries) => entries,
        Err(problems) => {
            eprintln!("refusing to package {}:", folder.display());
            for problem in &problems {
                eprintln!("  {problem}");
            }
            return std::process::ExitCode::FAILURE;
        }
    };
    let total: u64 = entries.iter().map(|e| e.size).sum();
    println!(
        "{} -> {} ({} file(s) + layout manifest, {total} bytes before compression)",
        folder.display(),
        output.display(),
        entries.len()
    );
    for entry in &entries {
        println!(
            "  {} [{}] {} bytes",
            entry.archive_name,
            entry.kind.name(),
            entry.size
        );
    }
    println!(
        "  {} [manifest]",
        modforge_core::native_mod::NATIVE_PACKAGE_MANIFEST
    );
    if !apply {
        println!("dry-run; re-run with --apply to write exactly this archive (never overwrites)");
        return std::process::ExitCode::SUCCESS;
    }
    let source_name = folder.file_name().map_or_else(
        || "native-mod".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    match modforge_core::native_mod::apply_native_package(&source_name, &entries, output) {
        Ok(()) => {
            println!("written {}", output.display());
            std::process::ExitCode::SUCCESS
        }
        Err(e) => runtime_error(&e.to_string()),
    }
}
