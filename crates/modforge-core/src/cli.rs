//! Pure CLI argument parsing: `parse_args(argv) -> Command`.
//! The binary crate only formats/executes; every usage error
//! (exit 2) is decided here and unit-tested, instead of being
//! interleaved with I/O in `main.rs`/`tex_cli.rs`. Error
//! strings are the full stderr line, exactly as printed
//! before the move (some carry the `error: ` prefix, some
//! are bare `usage: …`).

use crate::image::KcdDirection;
use crate::tex::convert::Options;
use std::path::PathBuf;

#[derive(Debug)]
pub enum Command {
    Gui,
    Version,
    Help,
    Settings,
    Set {
        key: String,
        value: String,
    },
    Tex(TexCommand),
    ScanPaks(Box<ScanArgs>),
    ScanHelp,
    ExportPlan {
        mod_id: String,
        single_data_pak: bool,
        allow_large_mod: bool,
        pak_split_mib: Option<u64>,
        loose_overrides_last: bool,
    },
    Export {
        mod_id: String,
        json: bool,
        allow_incomplete_load: bool,
        allow_game_running: bool,
        single_data_pak: bool,
        allow_large_mod: bool,
        pak_split_mib: Option<u64>,
        loose_overrides_last: bool,
    },
    ExportPreset {
        name: String,
        json: bool,
    },
    ListExportPresets {
        json: bool,
    },
    SaveExportPreset {
        name: String,
        mod_id: String,
        allow_incomplete_load: bool,
        allow_game_running: bool,
    },
    DeleteExportPreset {
        name: String,
    },
    ListMods {
        json: bool,
    },
    Conflicts {
        json: bool,
    },
    FixPtf {
        folder: PathBuf,
        apply: bool,
        json: bool,
    },
    ConvertPtf {
        folder: PathBuf,
        /// Vanilla source override; `None` = configured
        /// game dir.
        vanilla: Option<PathBuf>,
        apply: bool,
        json: bool,
        removals: crate::ptf_convert::RemovalPolicy,
    },
    Validate {
        folder: PathBuf,
        json: bool,
    },
    /// Inspect one binary `.tbl` table structurally
    /// (header, row size, string table; rows are not
    /// decoded — their layout is schema-defined).
    TblInfo {
        file: PathBuf,
        json: bool,
    },
    /// List native (ASI/DLL) mods in the configured game
    /// folder. Recognition only.
    NativeMods {
        json: bool,
    },
    /// Rename one `.asi`/DLL off (`enable: false`) or back
    /// on. Dry-run plan unless `--apply`.
    NativeToggle {
        path: PathBuf,
        enable: bool,
        apply: bool,
    },
    /// Set one INI config value, comments preserved.
    /// Dry-run (prints the new line) unless `--apply`.
    NativeIniSet {
        path: PathBuf,
        section: String,
        key: String,
        value: String,
        apply: bool,
    },
    /// Plan (or with `--apply`, perform) installing a
    /// native-mod archive whose layout is unambiguous.
    NativeInstall {
        archive: PathBuf,
        apply: bool,
    },
    /// Package a native-mod folder into a distribution
    /// zip with a layout manifest. Dry-run (exact contents
    /// listed) unless `--apply`; never overwrites, never
    /// executes anything.
    NativePackage {
        folder: PathBuf,
        output: PathBuf,
        kcse_mod: Option<String>,
        apply: bool,
    },
    /// Detect KCD2Tools HotPak (dev tool) in the game
    /// folder: ASI/INI/log + current `Paks=` value.
    HotPak {
        json: bool,
    },
    /// Point HotPak's `Paks=` at one exported pak
    /// (whole-value replace, backup). Dry-run unless
    /// `--apply`.
    HotPakPoint {
        pak: PathBuf,
        apply: bool,
    },
    /// List `.xsd` schemas discovered in the game folder
    /// (loose `Data/` + `Data/*.pak` entries).
    XsdList {
        json: bool,
    },
    /// Validate one XML file against one `.xsd` schema
    /// (a filesystem path, or a `--xsd-list` display path
    /// resolved in the game folder). Exit 1 on violations.
    XsdCheck {
        schema: String,
        xml: PathBuf,
        json: bool,
    },
    /// Scaffold `SoundFramework/<modid>_sounds.ini` in a
    /// mod folder. Dry-run unless `--apply`.
    ScaffoldSoundPack {
        folder: PathBuf,
        apply: bool,
    },
    /// Export an Animation Framework `.adb` patch: only
    /// what `modified` changes vs `vanilla`. Dry-run
    /// unless `--apply`; output name must be the patch
    /// shape `<database>__<modid>.adb`.
    AnimPatch {
        vanilla: PathBuf,
        modified: PathBuf,
        mod_id: String,
        output: PathBuf,
        apply: bool,
    },
    /// Build a blacksmith recipe bundle into a mod folder
    /// from a JSON spec. Applies (backup + export + folder
    /// check + rollback) unless `--dry-run` prints the plan.
    BlacksmithRecipe {
        folder: PathBuf,
        spec: PathBuf,
        dry_run: bool,
        json: bool,
    },
    Repack {
        input: PathBuf,
        choice: Option<crate::archive::RepackChoice>,
    },
    ExportGlb {
        model: PathBuf,
        output: PathBuf,
        /// Source root to resolve companions/material/textures
        /// from (game dir, Data/, mod folder, extracted tree);
        /// `None` = the model's own folder.
        objectdir: Option<PathBuf>,
        /// Converter path override; `None` = setting/discovery.
        converter: Option<PathBuf>,
        /// Blender path override for `--open-blender`.
        blender: Option<PathBuf>,
        open_blender: bool,
        /// Headless spelling of the GUI overwrite confirm.
        overwrite: bool,
    },
    /// Stage 3 round-trip compile: Blender FBX/DAE +
    /// sidecar manifest -> loose mod files via rc.exe.
    CompileModel {
        source: PathBuf,
        mod_dir: PathBuf,
        rc: Option<PathBuf>,
        wine: Option<PathBuf>,
        base: Option<PathBuf>,
        overwrite: bool,
    },
    /// Explicit Blender add-on install (never silent).
    InstallBlenderAddon {
        dir: Option<PathBuf>,
        overwrite: bool,
    },
}

#[derive(Debug)]
pub enum TexCommand {
    Help,
    Version,
    Info(PathBuf),
    Convert {
        direction: KcdDirection,
        input: PathBuf,
        output: Option<PathBuf>,
        recursive: bool,
        opts: Options,
    },
}

/// `--scan-paks` display filters (totals stay complete).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScanFilter {
    pub summary: bool,
    pub by_ext: bool,
    pub failed_only: bool,
    pub hide_skipped: bool,
    /// Stored pre-lowercased.
    pub grep: Option<String>,
    pub exts: Vec<String>,
    pub skip_exts: Vec<String>,
    pub limit: Option<usize>,
}

impl ScanFilter {
    #[must_use]
    pub fn shows(&self, failure: &crate::services::PakScanFailure) -> bool {
        if self.hide_skipped && failure.reason.is_skipped() {
            return false;
        }
        if let Some(grep) = &self.grep {
            // Check both fields without building a haystack
            // string per failure.
            let reason = failure.reason.to_string();
            let hit = crate::util::contains_ignore_case(&failure.name, grep)
                || crate::util::contains_ignore_case(&reason, grep)
                || (grep.contains(' ')
                    && format!("{} {}", failure.name, failure.reason)
                        .to_lowercase()
                        .contains(grep.as_str()));
            if !hit {
                return false;
            }
        }
        let ext = crate::util::extension_of(&failure.name).unwrap_or("");
        if !self.exts.is_empty() && !self.exts.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
            return false;
        }
        if self.skip_exts.iter().any(|e| {
            e.eq_ignore_ascii_case(ext)
                // `--skip-ext dds` also skips split parts
                // (x.dds.1, x.dds.1a, x.dds.a).
                || (e.eq_ignore_ascii_case("dds")
                    && crate::util::contains_ignore_case(&failure.name, ".dds."))
        }) {
            return false;
        }
        true
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScanArgs {
    pub path: Option<String>,
    pub filter: ScanFilter,
    pub audit_unused: bool,
    pub audit_json: bool,
    pub snapshot: Option<String>,
    pub diff: Option<String>,
}

impl ScanArgs {
    /// Flag-combination validation. Separate from parsing so
    /// the caller keeps its error order (root resolution —
    /// a runtime error — before these usage errors).
    pub fn validate(&self) -> Result<(), String> {
        if self.audit_json && !self.audit_unused {
            return Err("error: --json only applies with --audit-unused".into());
        }
        if self.audit_unused && (self.snapshot.is_some() || self.diff.is_some()) {
            return Err("error: --audit-unused cannot combine with --snapshot/--diff".into());
        }
        let f = &self.filter;
        if self.audit_unused
            && (f.summary
                || f.by_ext
                || f.failed_only
                || f.hide_skipped
                || f.grep.is_some()
                || !f.exts.is_empty()
                || !f.skip_exts.is_empty())
        {
            // Display filters were parsed then silently dropped
            // in audit mode; only --limit/--json apply there.
            return Err(
                "error: --audit-unused takes only --limit/--json; display filters do not apply"
                    .into(),
            );
        }
        if let (Some(snapshot), Some(diff)) = (&self.snapshot, &self.diff)
            && snapshot == diff
        {
            return Err("error: --snapshot and --diff must be different files".into());
        }
        Ok(())
    }
}

/// Parse the full argv (argv[0] included: invoked as
/// `modforge-tex`, the rest is the tex CLI).
pub fn parse_args(argv: &[String]) -> Result<Command, String> {
    let argv0 = argv.first().map_or("", String::as_str);
    let args = argv.get(1..).unwrap_or(&[]);
    // The tex personality is the binary's own name, not any
    // path component: `/home/modforge-tex-backup/ModForge`
    // is the GUI.
    let argv0_name = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
    let argv0_stem = argv0_name
        .strip_suffix(".exe")
        .or_else(|| argv0_name.strip_suffix(".EXE"))
        .unwrap_or(argv0_name);
    if argv0_stem.eq_ignore_ascii_case("modforge-tex") {
        return parse_tex(args).map(Command::Tex);
    }
    // Argument-less commands reject trailing junk instead of
    // silently ignoring it (a typo'd flag must not look like
    // success in scripts/CI).
    if matches!(
        args.first().map(String::as_str),
        Some("--version" | "-V" | "--help" | "-h" | "--settings")
    ) && args.len() > 1
    {
        return Err(format!(
            "unexpected extra argument '{}' (try --help)",
            args[1]
        ));
    }
    match args.first().map(String::as_str) {
        None => Ok(Command::Gui),
        Some("--version" | "-V") => Ok(Command::Version),
        Some("--help" | "-h") => Ok(Command::Help),
        Some("--settings") => Ok(Command::Settings),
        Some("tex") => parse_tex(&args[1..]).map(Command::Tex),
        Some("--scan-paks") => parse_scan(&args[1..]),
        Some("--export-plan") => {
            let usage =
                "usage: ModForge --export-plan <mod-id> [--single-data-pak] [--allow-large-mod] [--pak-split-mib N] [--loose-overrides-last]";
            let (rest, pak_split_mib) = extract_pak_split(&args[1..], usage)?;
            let (positional, flags) = parse_flags(
                &rest,
                "--export-plan",
                usage,
                &[
                    "--single-data-pak",
                    "--allow-large-mod",
                    "--loose-overrides-last",
                ],
            )?;
            match positional.as_slice() {
                [mod_id] => Ok(Command::ExportPlan {
                    mod_id: mod_id.clone(),
                    single_data_pak: flags[0],
                    allow_large_mod: flags[1],
                    pak_split_mib,
                    loose_overrides_last: flags[2],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--export") => parse_export(&args[1..]),
        Some("--export-preset") => parse_named(&args[1..], "--export-preset")
            .map(|(name, json)| Command::ExportPreset { name, json }),
        Some("--list-export-presets") => json_flag(&args[1..], "--list-export-presets")
            .map(|json| Command::ListExportPresets { json }),
        Some("--save-export-preset") => parse_save_preset(&args[1..]),
        Some("--delete-export-preset") => match &args[1..] {
            [name] => Ok(Command::DeleteExportPreset { name: name.clone() }),
            _ => Err("usage: ModForge --delete-export-preset <name>".into()),
        },
        Some("--list-mods") => {
            json_flag(&args[1..], "--list-mods").map(|json| Command::ListMods { json })
        }
        Some("--conflicts") => {
            json_flag(&args[1..], "--conflicts").map(|json| Command::Conflicts { json })
        }
        Some("--fix-ptf") => parse_fix_ptf(&args[1..]),
        Some("--convert-ptf") => parse_convert_ptf(&args[1..]),
        Some("--repack") => parse_repack(&args[1..]),
        Some("--export-glb") => parse_export_glb(&args[1..]),
        Some("--compile-model") => parse_compile_model(&args[1..]),
        Some("--install-blender-addon") => parse_install_addon(&args[1..]),
        Some("--validate") => crate::validate::parse_validate_args(&args[1..])
            .map(|(folder, json)| Command::Validate { folder, json })
            .ok_or_else(|| "usage: ModForge --validate <mod-folder> [--json]".to_owned()),
        Some("--tbl-info") => {
            let usage = "usage: ModForge --tbl-info <file.tbl> [--json]";
            let (positional, flags) = parse_flags(&args[1..], "--tbl-info", usage, &["--json"])?;
            match positional.as_slice() {
                [file] => Ok(Command::TblInfo {
                    file: PathBuf::from(file),
                    json: flags[0],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--native-mods") => {
            json_flag(&args[1..], "--native-mods").map(|json| Command::NativeMods { json })
        }
        Some("--native-disable") => parse_native_toggle(&args[1..], false),
        Some("--native-enable") => parse_native_toggle(&args[1..], true),
        Some("--native-ini-set") => parse_native_ini_set(&args[1..]),
        Some("--native-install") => {
            let usage = "usage: ModForge --native-install <archive.zip> [--apply]";
            let (positional, flags) =
                parse_flags(&args[1..], "--native-install", usage, &["--apply"])?;
            match positional.as_slice() {
                [archive] => Ok(Command::NativeInstall {
                    archive: PathBuf::from(archive),
                    apply: flags[0],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--native-package") => parse_native_package(&args[1..]),
        Some("--hotpak") => json_flag(&args[1..], "--hotpak").map(|json| Command::HotPak { json }),
        Some("--hotpak-point") => {
            let usage = "usage: ModForge --hotpak-point <exported.pak> [--apply]";
            let (positional, flags) =
                parse_flags(&args[1..], "--hotpak-point", usage, &["--apply"])?;
            match positional.as_slice() {
                [pak] => Ok(Command::HotPakPoint {
                    pak: PathBuf::from(pak),
                    apply: flags[0],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--xsd-list") => {
            json_flag(&args[1..], "--xsd-list").map(|json| Command::XsdList { json })
        }
        Some("--xsd-check") => {
            let usage = "usage: ModForge --xsd-check <schema.xsd> <file.xml> [--json]";
            let (positional, flags) = parse_flags(&args[1..], "--xsd-check", usage, &["--json"])?;
            match positional.as_slice() {
                [schema, xml] => Ok(Command::XsdCheck {
                    schema: schema.clone(),
                    xml: PathBuf::from(xml),
                    json: flags[0],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--scaffold-sound-pack") => {
            let usage = "usage: ModForge --scaffold-sound-pack <mod-folder> [--apply]";
            let (positional, flags) =
                parse_flags(&args[1..], "--scaffold-sound-pack", usage, &["--apply"])?;
            match positional.as_slice() {
                [folder] => Ok(Command::ScaffoldSoundPack {
                    folder: PathBuf::from(folder),
                    apply: flags[0],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--anim-patch") => {
            let usage = "usage: ModForge --anim-patch <vanilla.adb> <modified.adb> <mod-id> <output__mod-id.adb> [--apply]";
            let (positional, flags) = parse_flags(&args[1..], "--anim-patch", usage, &["--apply"])?;
            match positional.as_slice() {
                [vanilla, modified, mod_id, output] => Ok(Command::AnimPatch {
                    vanilla: PathBuf::from(vanilla),
                    modified: PathBuf::from(modified),
                    mod_id: mod_id.clone(),
                    output: PathBuf::from(output),
                    apply: flags[0],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--blacksmith-recipe") => {
            let usage =
                "usage: ModForge --blacksmith-recipe <mod-folder> <spec.json> [--dry-run] [--json]";
            let (positional, flags) = parse_flags(
                &args[1..],
                "--blacksmith-recipe",
                usage,
                &["--dry-run", "--json"],
            )?;
            match positional.as_slice() {
                [folder, spec] => Ok(Command::BlacksmithRecipe {
                    folder: PathBuf::from(folder),
                    spec: PathBuf::from(spec),
                    dry_run: flags[0],
                    json: flags[1],
                }),
                _ => Err(usage.into()),
            }
        }
        Some("--set") => parse_set(&args[1..]),
        // --extract-rar is intercepted by the binary before
        // parse_args (args_os, so non-UTF8 paths survive).
        Some(other) => Err(format!("unknown argument: {other} (try --help)")),
    }
}

/// `--native-package <folder> <output.zip>
/// [--kcse-mod <mod-folder>] [--apply]`.
fn parse_native_package(args: &[String]) -> Result<Command, String> {
    let usage =
        "usage: ModForge --native-package <folder> <output.zip> [--kcse-mod <mod-folder>] [--apply]";
    let mut rest = Vec::new();
    let mut kcse_mod = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let value = if arg == "--kcse-mod" {
            Some(
                iter.next()
                    .ok_or_else(|| format!("error: --kcse-mod needs a value\n{usage}"))?
                    .clone(),
            )
        } else {
            arg.strip_prefix("--kcse-mod=").map(str::to_owned)
        };
        match value {
            Some(value) => {
                if kcse_mod.is_some() {
                    return Err(format!("error: duplicate --kcse-mod\n{usage}"));
                }
                kcse_mod = Some(value);
            }
            None => rest.push(arg.clone()),
        }
    }
    let (positional, flags) = parse_flags(&rest, "--native-package", usage, &["--apply"])?;
    match positional.as_slice() {
        [folder, output] => Ok(Command::NativePackage {
            folder: PathBuf::from(folder),
            output: PathBuf::from(output),
            kcse_mod,
            apply: flags[0],
        }),
        _ => Err(usage.into()),
    }
}

/// Shared shape of the simple commands: positionals plus
/// boolean `--flags` in any order. Unknown flags and
/// duplicates are usage errors (a typo must not look like
/// success in scripts/CI); returns positionals and one
/// bool per flag, in `flags` order.
fn parse_flags(
    args: &[String],
    cmd: &str,
    usage: &str,
    flags: &[&str],
) -> Result<(Vec<String>, Vec<bool>), String> {
    let mut positional = Vec::new();
    let mut seen = vec![false; flags.len()];
    for arg in args {
        match flags.iter().position(|flag| flag == arg) {
            Some(i) => {
                if std::mem::replace(&mut seen[i], true) {
                    return Err(format!("error: {arg} given twice"));
                }
            }
            None if arg.starts_with("--") => {
                return Err(format!("error: unknown {cmd} option '{arg}'\n{usage}"));
            }
            None => positional.push(arg.clone()),
        }
    }
    Ok((positional, seen))
}

/// `--export <mod-id> [--json] [--allow-incomplete-load]
/// [--allow-game-running] [--single-data-pak]`: the two allow flags are the
/// headless spelling of the GUI's preview/game-running
/// confirmations — never implied.
/// Pull `--pak-split-mib N` / `--pak-split-mib=N` out of
/// export args (the bool-flag parser cannot carry a
/// value). `None` = follow the setting; `Some(0)` = off.
fn extract_pak_split(args: &[String], usage: &str) -> Result<(Vec<String>, Option<u64>), String> {
    let mut rest = Vec::new();
    let mut split = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let value = if arg == "--pak-split-mib" {
            Some(
                iter.next()
                    .ok_or_else(|| format!("error: --pak-split-mib needs a value\n{usage}"))?
                    .clone(),
            )
        } else {
            arg.strip_prefix("--pak-split-mib=").map(str::to_owned)
        };
        match value {
            Some(value) => {
                if split.is_some() {
                    return Err(format!("error: duplicate --pak-split-mib\n{usage}"));
                }
                split = Some(
                    value
                        .parse::<u64>()
                        .ok()
                        .filter(|n| *n <= 4096)
                        .ok_or_else(|| {
                            format!(
                                "error: --pak-split-mib expects 0..=4096, got '{value}'\n{usage}"
                            )
                        })?,
                );
            }
            None => rest.push(arg.clone()),
        }
    }
    Ok((rest, split))
}

fn parse_export(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --export <mod-id> [--json] [--allow-incomplete-load] [--allow-game-running] [--single-data-pak] [--allow-large-mod] [--pak-split-mib N] [--loose-overrides-last]";
    let (args, pak_split_mib) = extract_pak_split(args, usage)?;
    let (positional, flags) = parse_flags(
        &args,
        "--export",
        usage,
        &[
            "--json",
            "--allow-incomplete-load",
            "--allow-game-running",
            "--single-data-pak",
            "--allow-large-mod",
            "--loose-overrides-last",
        ],
    )?;
    match positional.as_slice() {
        [mod_id] => Ok(Command::Export {
            mod_id: mod_id.clone(),
            json: flags[0],
            allow_incomplete_load: flags[1],
            allow_game_running: flags[2],
            single_data_pak: flags[3],
            allow_large_mod: flags[4],
            pak_split_mib,
            loose_overrides_last: flags[5],
        }),
        _ => Err(usage.to_owned()),
    }
}

/// `<name> [--json]` in either order.
fn parse_named(args: &[String], cmd: &str) -> Result<(String, bool), String> {
    let usage = format!("usage: ModForge {cmd} <name> [--json]");
    let (positional, flags) = parse_flags(args, cmd, &usage, &["--json"])?;
    match positional.as_slice() {
        [name] => Ok((name.clone(), flags[0])),
        _ => Err(usage),
    }
}

/// `--save-export-preset <name> <mod-id> [--allow-…]`: the
/// allow flags mean the same as on `--export` and are
/// stored in the preset, never implied at run time.
fn parse_save_preset(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --save-export-preset <name> <mod-id> [--allow-incomplete-load] [--allow-game-running]";
    let (positional, flags) = parse_flags(
        args,
        "--save-export-preset",
        usage,
        &["--allow-incomplete-load", "--allow-game-running"],
    )?;
    match positional.as_slice() {
        [name, mod_id] => Ok(Command::SaveExportPreset {
            name: name.clone(),
            mod_id: mod_id.clone(),
            allow_incomplete_load: flags[0],
            allow_game_running: flags[1],
        }),
        _ => Err(usage.into()),
    }
}

/// `--fix-ptf <folder> [--apply] [--json]`: dry-run plan
/// by default; `--apply` is the explicit go-ahead.
fn parse_fix_ptf(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --fix-ptf <mod-folder> [--apply] [--json]";
    let (positional, flags) = parse_flags(args, "--fix-ptf", usage, &["--apply", "--json"])?;
    match positional.as_slice() {
        [folder] => Ok(Command::FixPtf {
            folder: PathBuf::from(folder),
            apply: flags[0],
            json: flags[1],
        }),
        _ => Err(usage.into()),
    }
}

/// `--convert-ptf <folder> [--vanilla <path>] [--apply]
/// [--dry-run] [--json] [--removals keep-full|drop|refuse]`:
/// dry-run plan by default (like `--fix-ptf`); `--apply` is
/// the explicit go-ahead and conflicts with `--dry-run`.
/// `--removals` is the headless spelling of the GUI choice
/// for tables removing vanilla rows a patch cannot express
/// deleting; delete-all keeps its full override under
/// every policy except `refuse`.
fn parse_convert_ptf(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --convert-ptf <mod-folder> [--vanilla <game-folder|Data|Tables.pak|extracted>] [--apply|--dry-run] [--json] [--removals keep-full|drop|refuse]";
    let mut folder: Option<PathBuf> = None;
    let mut vanilla: Option<PathBuf> = None;
    let mut removals = crate::ptf_convert::RemovalPolicy::KeepFull;
    let (mut apply, mut dry_run, mut json) = (false, false, false);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let set_bool = |slot: &mut bool| -> Result<(), String> {
            if std::mem::replace(slot, true) {
                Err(format!("error: {arg} given twice"))
            } else {
                Ok(())
            }
        };
        match arg.as_str() {
            "--apply" => set_bool(&mut apply)?,
            "--dry-run" => set_bool(&mut dry_run)?,
            "--json" => set_bool(&mut json)?,
            "--vanilla" => {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("error: --vanilla needs a path\n{usage}"))?;
                if vanilla.replace(PathBuf::from(value)).is_some() {
                    return Err("error: --vanilla given twice".into());
                }
            }
            "--removals" => {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("error: --removals needs a policy\n{usage}"))?;
                removals = crate::ptf_convert::RemovalPolicy::parse(value).ok_or_else(|| {
                    format!(
                        "error: unknown --removals policy '{value}' (keep-full, drop, refuse)\n{usage}"
                    )
                })?;
            }
            other if other.starts_with("--") => {
                return Err(format!(
                    "error: unknown --convert-ptf option '{other}'\n{usage}"
                ));
            }
            other => {
                if folder.replace(PathBuf::from(other)).is_some() {
                    return Err(usage.into());
                }
            }
        }
    }
    if apply && dry_run {
        return Err(format!("error: --apply and --dry-run conflict\n{usage}"));
    }
    match folder {
        Some(folder) => Ok(Command::ConvertPtf {
            folder,
            vanilla,
            apply,
            json,
            removals,
        }),
        None => Err(usage.into()),
    }
}

/// `--repack <archive> [--backup|--replace|--suffixed]`:
/// the choice flags are the headless spelling of the GUI's
/// output-exists popup — required exactly when the output
/// `.pak` already exists (always, for a `.pak` input),
/// never implied. At most one may be given.
fn parse_repack(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --repack <archive> [--backup|--replace|--suffixed]";
    let (positional, flags) = parse_flags(
        args,
        "--repack",
        usage,
        &["--backup", "--replace", "--suffixed"],
    )?;
    let choice = match flags.as_slice() {
        [false, false, false] => None,
        [true, false, false] => Some(crate::archive::RepackChoice::BackupExisting),
        [false, true, false] => Some(crate::archive::RepackChoice::ReplaceExisting),
        [false, false, true] => Some(crate::archive::RepackChoice::Suffixed),
        _ => {
            return Err(format!(
                "error: --backup/--replace/--suffixed are mutually exclusive\n{usage}"
            ));
        }
    };
    match positional.as_slice() {
        [input] => Ok(Command::Repack {
            input: PathBuf::from(input),
            choice,
        }),
        _ => Err(usage.to_owned()),
    }
}

/// `--export-glb <model> <output.glb> [--objectdir <root>]
/// [--converter <path>] [--blender <path>] [--open-blender]
/// [--overwrite]`: model export headless (.cdf writes a
/// part folder named by the output stem). Overwrite
/// is never implied (the GUI confirm's spelling).
fn parse_export_glb(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --export-glb <model.cgf|.skin|.chr|.cdf> <output.glb> [--objectdir <root>] [--converter <path>] [--blender <path>] [--open-blender] [--overwrite]";
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut objectdir: Option<PathBuf> = None;
    let mut converter: Option<PathBuf> = None;
    let mut blender: Option<PathBuf> = None;
    let (mut open_blender, mut overwrite) = (false, false);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let set_bool = |slot: &mut bool| -> Result<(), String> {
            if std::mem::replace(slot, true) {
                Err(format!("error: {arg} given twice"))
            } else {
                Ok(())
            }
        };
        match arg.as_str() {
            "--open-blender" => set_bool(&mut open_blender)?,
            "--overwrite" => set_bool(&mut overwrite)?,
            "--objectdir" | "--converter" | "--blender" => {
                let value = iter
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("error: {arg} needs a path\n{usage}"))?;
                let slot = match arg.as_str() {
                    "--objectdir" => &mut objectdir,
                    "--converter" => &mut converter,
                    _ => &mut blender,
                };
                if slot.replace(PathBuf::from(value)).is_some() {
                    return Err(format!("error: {arg} given twice"));
                }
            }
            other if other.starts_with("--") => {
                return Err(format!(
                    "error: unknown --export-glb option '{other}'\n{usage}"
                ));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    match positional.as_slice() {
        [model, output] => Ok(Command::ExportGlb {
            model: model.clone(),
            output: output.clone(),
            objectdir,
            converter,
            blender,
            open_blender,
            overwrite,
        }),
        _ => Err(usage.to_owned()),
    }
}

/// `--compile-model <model.fbx|.dae> <mod-folder>
/// [--rc <path>] [--wine <path>] [--base <model.cgf>]
/// [--overwrite]`: stage 3 rc.exe compile into loose
/// mod files. Overwrite never implied.
fn parse_compile_model(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --compile-model <model.fbx|.dae> <mod-folder> [--rc <path>] [--wine <path>] [--base <base.cgf|.skin>] [--overwrite]";
    let mut positional: Vec<PathBuf> = Vec::new();
    let (mut rc, mut wine, mut base) = (None, None, None);
    let mut overwrite = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--overwrite" => {
                if std::mem::replace(&mut overwrite, true) {
                    return Err("error: --overwrite given twice".into());
                }
            }
            "--rc" | "--wine" | "--base" => {
                let value = iter
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("error: {arg} needs a path\n{usage}"))?;
                let slot = match arg.as_str() {
                    "--rc" => &mut rc,
                    "--wine" => &mut wine,
                    _ => &mut base,
                };
                if slot.replace(PathBuf::from(value)).is_some() {
                    return Err(format!("error: {arg} given twice"));
                }
            }
            other if other.starts_with("--") => {
                return Err(format!(
                    "error: unknown --compile-model option '{other}'\n{usage}"
                ));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    match positional.as_slice() {
        [source, mod_dir] => Ok(Command::CompileModel {
            source: source.clone(),
            mod_dir: mod_dir.clone(),
            rc,
            wine,
            base,
            overwrite,
        }),
        _ => Err(usage.to_owned()),
    }
}

/// `--install-blender-addon [<addons-dir>] [--overwrite]`:
/// the explicit add-on install; without a dir the newest
/// detected Blender addons folder is used.
fn parse_install_addon(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --install-blender-addon [<blender-addons-dir>] [--overwrite]";
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut overwrite = false;
    for arg in args {
        match arg.as_str() {
            "--overwrite" => {
                if std::mem::replace(&mut overwrite, true) {
                    return Err("error: --overwrite given twice".into());
                }
            }
            other if other.starts_with("--") => {
                return Err(format!(
                    "error: unknown --install-blender-addon option '{other}'\n{usage}"
                ));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    match positional.as_slice() {
        [] => Ok(Command::InstallBlenderAddon {
            dir: None,
            overwrite,
        }),
        [dir] => Ok(Command::InstallBlenderAddon {
            dir: Some(dir.clone()),
            overwrite,
        }),
        _ => Err(usage.to_owned()),
    }
}

fn json_flag(args: &[String], cmd: &str) -> Result<bool, String> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        _ => Err(format!("error: usage: ModForge {cmd} [--json]")),
    }
}

fn parse_set(args: &[String]) -> Result<Command, String> {
    let (key, value) = match args {
        [pair] => match pair.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => (k.trim().to_owned(), v.to_owned()),
            _ => {
                return Err("error: expected KEY=VALUE (see: ModForge --settings)".into());
            }
        },
        [key, value] => (key.clone(), value.clone()),
        _ => {
            return Err(
                "usage: ModForge --set KEY=VALUE  (one setting at a time; see --settings)".into(),
            );
        }
    };
    Ok(Command::Set { key, value })
}

/// Value for an option: a following `--flag` is a missing
/// value, not the value (`--snapshot --json` used to write a
/// snapshot literally named `--json`).
fn option_value<'a>(
    iter: &mut std::slice::Iter<'a, String>,
    arg: &str,
    what: &str,
) -> Result<&'a String, String> {
    match iter.next() {
        Some(value) if !value.starts_with("--") => Ok(value),
        _ => Err(format!("error: {arg} needs {what} argument")),
    }
}

fn parse_scan(args: &[String]) -> Result<Command, String> {
    let mut scan = ScanArgs::default();
    let mut iter = args.iter();
    let mut positional_only = false;
    while let Some(arg) = iter.next() {
        if positional_only {
            if scan.path.is_some() {
                return Err(format!("error: unexpected extra argument '{arg}'"));
            }
            scan.path = Some(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--" => positional_only = true,
            "--audit-unused" => scan.audit_unused = true,
            "--json" => scan.audit_json = true,
            "--summary" => scan.filter.summary = true,
            "--by-ext" => scan.filter.by_ext = true,
            "--failed-only" => scan.filter.failed_only = true,
            "--hide-skipped" | "--no-skipped" => scan.filter.hide_skipped = true,
            "--snapshot" | "--diff" => {
                let value = option_value(&mut iter, arg, "a file")?;
                let slot = if arg == "--snapshot" {
                    &mut scan.snapshot
                } else {
                    &mut scan.diff
                };
                if slot.replace(value.clone()).is_some() {
                    return Err(format!("error: {arg} given twice"));
                }
            }
            "--grep" | "--ext" | "--skip-ext" | "--limit" => {
                let what = match arg.as_str() {
                    "--grep" => "a text",
                    "--ext" | "--skip-ext" => "an extension",
                    _ => "a number",
                };
                let value = option_value(&mut iter, arg, what)?;
                match arg.as_str() {
                    "--grep" => {
                        if scan.filter.grep.replace(value.to_lowercase()).is_some() {
                            return Err("error: --grep given twice".into());
                        }
                    }
                    "--ext" | "--skip-ext" => {
                        let target = if arg == "--ext" {
                            &mut scan.filter.exts
                        } else {
                            &mut scan.filter.skip_exts
                        };
                        target.extend(
                            value
                                .split(',')
                                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                                .filter(|e| !e.is_empty()),
                        );
                    }
                    _ => match value.parse::<usize>() {
                        Ok(n) => {
                            if scan.filter.limit.replace(n).is_some() {
                                return Err("error: --limit given twice".into());
                            }
                        }
                        Err(_) => {
                            return Err("error: --limit needs a number argument".into());
                        }
                    },
                }
            }
            "--help" | "-h" => return Ok(Command::ScanHelp),
            other if other.starts_with("--") => {
                return Err(format!(
                    "error: unknown --scan-paks option '{other}' (try --scan-paks --help)"
                ));
            }
            other => {
                if scan.path.is_some() {
                    return Err(format!("error: unexpected extra argument '{other}'"));
                }
                scan.path = Some(other.to_owned());
            }
        }
    }
    Ok(Command::ScanPaks(Box::new(scan)))
}

fn parse_tex(args: &[String]) -> Result<TexCommand, String> {
    // Argument-less commands and `info` reject trailing junk
    // instead of silently ignoring it.
    let max_args = match args.first().map(String::as_str) {
        Some("info") => 2,
        Some("-h" | "--help" | "help" | "-V" | "--version") => 1,
        _ => usize::MAX,
    };
    if args.len() > max_args {
        return Err(format!(
            "error: unexpected extra argument '{}' (try --help)",
            args[max_args]
        ));
    }
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => Ok(TexCommand::Help),
        Some("-V" | "--version") => Ok(TexCommand::Version),
        Some("info") => args
            .get(1)
            .map(|path| TexCommand::Info(PathBuf::from(path)))
            .ok_or_else(|| "error: info needs a file".to_owned()),
        Some("convert") => parse_tex_convert(&args[1..], KcdDirection::Exporter),
        Some("import") => parse_tex_convert(&args[1..], KcdDirection::Importer),
        Some(other) => Err(format!("error: unknown command '{other}' (try --help)")),
    }
}

fn parse_tex_convert(args: &[String], direction: KcdDirection) -> Result<TexCommand, String> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut recursive = false;
    let mut opts = Options::default();
    let mut it = args.iter();
    let mut positional_only = false;
    while let Some(a) = it.next() {
        if positional_only {
            if input.replace(a.into()).is_some() {
                return Err("error: only one input is allowed".into());
            }
            continue;
        }
        match a.as_str() {
            "--" => positional_only = true,
            "-o" | "--output" => {
                let path = option_value(&mut it, "-o", "a path")?;
                if output.replace(path.into()).is_some() {
                    return Err("error: -o given twice".into());
                }
            }
            "-r" | "--recursive" => recursive = true,
            "--raw" => opts.save_raw_dds = true,
            "--gloss" => opts.separate_gloss = true,
            "--delete" => opts.delete_sources = true,
            "--png" => opts.format = crate::tex::convert::ImageFormat::Png,
            "--tga" => opts.format = crate::tex::convert::ImageFormat::Tga,
            s if s.starts_with('-') => {
                return Err(format!("error: unknown option '{s}'"));
            }
            s => {
                if input.replace(s.into()).is_some() {
                    return Err("error: only one input is allowed".into());
                }
            }
        }
    }
    let input = input.ok_or_else(|| "error: convert needs an input file or folder".to_owned())?;
    Ok(TexCommand::Convert {
        direction,
        input,
        output,
        recursive,
        opts,
    })
}

#[cfg(test)]
mod tests;

fn parse_native_toggle(args: &[String], enable: bool) -> Result<Command, String> {
    let cmd = if enable {
        "--native-enable"
    } else {
        "--native-disable"
    };
    let usage = format!("usage: ModForge {cmd} <path-to-.asi> [--apply]");
    let (positional, flags) = parse_flags(args, cmd, &usage, &["--apply"])?;
    match positional.as_slice() {
        [path] => Ok(Command::NativeToggle {
            path: PathBuf::from(path),
            enable,
            apply: flags[0],
        }),
        _ => Err(usage),
    }
}

fn parse_native_ini_set(args: &[String]) -> Result<Command, String> {
    let usage = "usage: ModForge --native-ini-set <config.ini> <section> <key> <value> [--apply]";
    let (positional, flags) = parse_flags(args, "--native-ini-set", usage, &["--apply"])?;
    match positional.as_slice() {
        [path, section, key, value] => Ok(Command::NativeIniSet {
            path: PathBuf::from(path),
            section: section.clone(),
            key: key.clone(),
            value: value.clone(),
            apply: flags[0],
        }),
        _ => Err(usage.into()),
    }
}
