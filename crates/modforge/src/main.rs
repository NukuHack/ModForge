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
mod cli_cmds;
mod editors;
mod jobs;
mod pages;
mod tex_cli;

use cli_cmds::{
    anim_patch_cli, blacksmith_recipe_cli, compile_model_cli, conflicts_cli, convert_ptf_cli,
    delete_export_preset_cli, export_cli, export_glb_cli, export_plan_cli, export_preset_cli,
    fix_ptf_cli, hotpak_cli, hotpak_point_cli, install_blender_addon_cli, list_export_presets_cli,
    list_mods_cli, load_config, log_cli_error, native_ini_set_cli, native_install_cli,
    native_mods_cli, native_package_cli, native_toggle_cli, print_scan_help, repack_cli,
    save_export_preset_cli, scaffold_sound_pack_cli, scan_paks, set_setting, show_settings,
    tbl_info_cli, validate_cli, xsd_check_cli, xsd_list_cli,
};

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
            Ok(warnings) => {
                // Parent collects these (re-pack report);
                // one line each, names debug-escaped upstream.
                for warning in warnings {
                    eprintln!("warning: {warning}");
                }
                std::process::ExitCode::SUCCESS
            }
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
        Ok(Command::ExportPlan {
            mod_id,
            single_data_pak,
            allow_large_mod,
            pak_split_mib,
            loose_overrides_last,
        }) => {
            return export_plan_cli(
                &mod_id,
                single_data_pak,
                allow_large_mod,
                pak_split_mib,
                loose_overrides_last,
            );
        }
        Ok(Command::Export {
            mod_id,
            json,
            allow_incomplete_load,
            allow_game_running,
            single_data_pak,
            allow_large_mod,
            pak_split_mib,
            loose_overrides_last,
        }) => {
            // Flag wins over the setting; 0 = off either way.
            let config = load_config().1;
            let pak_split_limit = match pak_split_mib {
                Some(0) => None,
                Some(mib) => Some(mib * 1024 * 1024),
                None => config.pak_split_limit_bytes(),
            };
            let loose_overrides_last = loose_overrides_last || config.loose_overrides_last;
            return export_cli(
                &mod_id,
                json,
                allow_game_running,
                allow_large_mod,
                modforge_core::services::ExportOptions {
                    allow_incomplete_load,
                    single_data_pak,
                    pak_split_limit,
                    loose_overrides_last,
                },
            );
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
        Ok(Command::ConvertPtf {
            folder,
            vanilla,
            apply,
            json,
            removals,
        }) => return convert_ptf_cli(&folder, vanilla.as_deref(), apply, json, removals),
        Ok(Command::ListMods { json }) => return list_mods_cli(json),
        Ok(Command::Conflicts { json }) => return conflicts_cli(json),
        Ok(Command::Validate { folder, json }) => return validate_cli(&folder, json),
        Ok(Command::Repack { input, choice }) => return repack_cli(&input, choice),
        Ok(Command::ExportGlb {
            model,
            output,
            objectdir,
            converter,
            blender,
            open_blender,
            overwrite,
        }) => {
            return export_glb_cli(
                &model,
                &output,
                objectdir.as_deref(),
                converter.as_deref(),
                blender.as_deref(),
                open_blender,
                overwrite,
            );
        }
        Ok(Command::CompileModel {
            source,
            mod_dir,
            rc,
            wine,
            base,
            overwrite,
        }) => {
            return compile_model_cli(
                &source,
                &mod_dir,
                rc.as_deref(),
                wine.as_deref(),
                base.as_deref(),
                overwrite,
            );
        }
        Ok(Command::InstallBlenderAddon { dir, overwrite }) => {
            return install_blender_addon_cli(dir.as_deref(), overwrite);
        }
        Ok(Command::TblInfo { file, json }) => return tbl_info_cli(&file, json),
        Ok(Command::NativeMods { json }) => return native_mods_cli(json),
        Ok(Command::HotPak { json }) => return hotpak_cli(json),
        Ok(Command::HotPakPoint { pak, apply }) => return hotpak_point_cli(&pak, apply),
        Ok(Command::XsdList { json }) => return xsd_list_cli(json),
        Ok(Command::XsdCheck { schema, xml, json }) => {
            return xsd_check_cli(&schema, &xml, json);
        }
        Ok(Command::NativeToggle {
            path,
            enable,
            apply,
        }) => {
            return native_toggle_cli(&path, enable, apply);
        }
        Ok(Command::NativeIniSet {
            path,
            section,
            key,
            value,
            apply,
        }) => return native_ini_set_cli(&path, &section, &key, &value, apply),
        Ok(Command::NativeInstall { archive, apply }) => {
            return native_install_cli(&archive, apply);
        }
        Ok(Command::NativePackage {
            folder,
            output,
            kcse_mod,
            apply,
        }) => {
            return native_package_cli(&folder, &output, kcse_mod.as_deref(), apply);
        }
        Ok(Command::ScaffoldSoundPack { folder, apply }) => {
            return scaffold_sound_pack_cli(&folder, apply);
        }
        Ok(Command::AnimPatch {
            vanilla,
            modified,
            mod_id,
            output,
            apply,
        }) => return anim_patch_cli(&vanilla, &modified, &mod_id, &output, apply),
        Ok(Command::BlacksmithRecipe {
            folder,
            spec,
            dry_run,
            json,
        }) => return blacksmith_recipe_cli(&folder, &spec, dry_run, json),
        Ok(Command::Set { key, value }) => return set_setting(&key, &value),
        Ok(Command::Settings) => return show_settings(),
        Ok(Command::Help) => {
            println!(
                "ModForge {}\n\nUSAGE:\n  ModForge                     start the GUI\n  \
                 ModForge tex …               texture converter CLI (see: ModForge tex --help)\n  \
                 ModForge --scan-paks [path]  load every .pak under path (recursive, default:\n                               \
                 the configured game dir's Data/) plus loose files, and report\n                               \
                 per pak what parsed and what did not\n  \
                 ModForge --export-plan MODID [--single-data-pak] [--pak-split-mib N] [--loose-overrides-last]\n                               \
                 print what exporting that mod would write\n                               \
                 and prune, without writing anything (dry-run)\n  \
                 ModForge --export MODID [--json] [--allow-incomplete-load]\n                               \
                               [--allow-game-running] [--single-data-pak] [--pak-split-mib N] [--loose-overrides-last]\n                               \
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
                 ModForge --fix-ptf <mod-folder> [--apply] [--json]\n                               \
                               plan/apply the safe PTF fixes (drop 0-byte\n                               \
                               vanilla .tbl crashers, clean dummy rows);\n                               \
                               dry-run unless --apply, originals backed up\n  \
                 ModForge --convert-ptf <mod-folder> [--vanilla <path>]\n                               \
                               [--apply|--dry-run] [--json]\n                               \
                               [--removals keep-full|drop|refuse]\n                               \
                               convert whole-table XML overrides to\n                               \
                               <table>__<modid>.xml patch tables with only\n                               \
                               rows differing from vanilla (default vanilla:\n                               \
                               configured game dir); dry-run unless --apply;\n                               \
                               tables removing vanilla rows stay whole\n                               \
                               unless --removals drop, delete-all always\n                               \
                               stays whole; exit 1 if any table kept whole\n  \
                 ModForge --repack <archive> [--backup|--replace|--suffixed]\n                               \
                               rewrite a .pak/.zip/.7z/.rar/.tar/.tar.gz archive\n                               \
                               as a .pak beside it with ModForge compression\n                               \
                               (deflate 9, streaming media stored); when the\n                               \
                               output .pak already exists -- always for a .pak\n                               \
                               input -- one choice flag is required: --backup\n                               \
                               renames it to <name>.pak.bak first, --replace\n                               \
                               overwrites it, --suffixed writes\n                               \
                               <stem>_repacked.pak instead\n  \
                 ModForge --export-glb <model.cgf> <output.glb> [--objectdir <root>]\n                               \
                               [--converter <path>] [--blender <path>]\n                               \
                               [--open-blender] [--overwrite]\n                               \
                               convert a .cgf/.cga/.skin/.chr model (or a .cdf\n                               \
                               character's CA_SKIN parts into a folder named\n                               \
                               by the output stem) to GLB via an\n                               \
                               external Cryengine Converter (never bundled;\n                               \
                               converterPath/blenderPath settings or discovery);\n                               \
                               companions/material/textures resolve from\n                               \
                               --objectdir (game/Data/mod folder), else the\n                               \
                               model's folder; overwrite never implied\n  \
                 ModForge --compile-model <model.fbx|.dae> <mod-folder>\n                               \
                               [--rc <path>] [--wine <path>] [--base <model>] [--overwrite]\n                               \
                               compile a Blender FBX (static) / DAE (rigged)\n                               \
                               export + modforge-model.json sidecar via the\n                               \
                               official rc.exe (rcPath setting, Steam/official-\n                               \
                               tools discovery; never bundled) into loose mod\n                               \
                               files; Windows-first, Wine unproven\n  \
                 ModForge --install-blender-addon [<addons-dir>] [--overwrite]\n                               \
                               explicitly install the generated Blender\n                               \
                               export add-on (never installed silently)\n  \
                 ModForge --hotpak [--json]\n                               \
                               detect KCD2Tools HotPak (dev tool) + Paks=\n                               \
                               and log tail in the game folder\n  \
                 ModForge --hotpak-point <exported.pak> [--apply]\n                               \
                               point HotPak Paks= at one pak (whole-value\n                               \
                               replace, backup); dry-run unless --apply\n  \
                 ModForge --xsd-list [--json]\n                               \
                               list .xsd schemas in the game folder\n  \
                 ModForge --xsd-check <schema.xsd> <file.xml> [--json]\n                               \
                               validate XML against a schema, named issues;\n                               \
                               exit 1 on violations\n  \
                 ModForge --native-mods [--json]\n                               \
                               list native (ASI/DLL) mods in the game folder\n                               \
                               (recognition only; never runs them)\n  \
                 ModForge --native-disable <path.asi> [--apply]\n                               \
                               plan/rename to .asi.disabled (enable reverses);\n                               \
                               dry-run unless --apply\n  \
                 ModForge --native-ini-set <ini> <section> <key> <value> [--apply]\n                               \
                               set one INI config value, comments preserved,\n                               \
                               original backed up; dry-run unless --apply\n  \
                 ModForge --native-install <archive.zip> [--apply]\n                               \
                               plan/install an unambiguous native-mod archive\n                               \
                               to exact destinations; never overwrites\n  \
                 ModForge --scaffold-sound-pack <mod-folder> [--apply]\n                               \
                               create SoundFramework/<modid>_sounds.ini scaffold;\n                               \
                               dry-run unless --apply, never overwrites\n  \
                 ModForge --anim-patch <vanilla.adb> <modified.adb> <mod-id> <out.adb> [--apply]\n                               \
                               export an Animation Framework patch holding only\n                               \
                               changed options/blends; dry-run unless --apply\n  \
                 ModForge --blacksmith-recipe <mod-folder> <spec.json> [--dry-run] [--json]\n                               \
                               build a blacksmith recipe bundle (sketch,\n                               \
                               recipe, perk, perk_script, localisation)\n                               \
                               into a mod folder from a JSON spec;\n                               \
                               backup + export + folder check, rollback\n                               \
                               on failure; --dry-run only prints the plan\n  \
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
