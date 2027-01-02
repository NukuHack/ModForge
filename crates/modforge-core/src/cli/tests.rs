//! Tests for `cli` (split out of `cli.rs` for readability).

use super::*;

fn argv(parts: &[&str]) -> Vec<String> {
    std::iter::once("ModForge")
        .chain(parts.iter().copied())
        .map(str::to_owned)
        .collect()
}

#[test]
fn top_level_shapes() {
    assert!(matches!(parse_args(&argv(&[])), Ok(Command::Gui)));
    assert!(matches!(
        parse_args(&argv(&["--version"])),
        Ok(Command::Version)
    ));
    assert!(matches!(parse_args(&argv(&["-h"])), Ok(Command::Help)));
    assert!(matches!(
        parse_args(&argv(&["--settings"])),
        Ok(Command::Settings)
    ));
    // Trailing junk on argument-less commands is usage, not GUI.
    assert_eq!(
        parse_args(&argv(&["--version", "x"])).unwrap_err(),
        "unexpected extra argument 'x' (try --help)"
    );
    assert_eq!(
        parse_args(&argv(&["--bogus"])).unwrap_err(),
        "unknown argument: --bogus (try --help)"
    );
    assert!(matches!(
        parse_args(&argv(&["--list-mods", "--json"])),
        Ok(Command::ListMods { json: true })
    ));
    parse_args(&argv(&["--list-mods", "--yaml"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--validate", "Mods/x", "--json"])),
        Ok(Command::Validate { json: true, .. })
    ));
    assert!(matches!(
        parse_args(&argv(&["--export-plan", "my_mod", "--single-data-pak"])),
        Ok(Command::ExportPlan {
            single_data_pak: true,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&["--export", "my_mod", "--single-data-pak"])),
        Ok(Command::Export {
            single_data_pak: true,
            ..
        })
    ));
    parse_args(&argv(&["--export-plan"])).unwrap_err();
    parse_args(&argv(&["--export-plan", "a", "b"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--export", "my_mod"])),
        Ok(Command::Export {
            json: false,
            allow_incomplete_load: false,
            allow_game_running: false,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&[
            "--export",
            "--json",
            "my_mod",
            "--allow-incomplete-load",
            "--allow-game-running"
        ])),
        Ok(Command::Export {
            json: true,
            allow_incomplete_load: true,
            allow_game_running: true,
            ..
        })
    ));
    parse_args(&argv(&["--export"])).unwrap_err();
    parse_args(&argv(&["--export", "a", "b"])).unwrap_err();
    parse_args(&argv(&["--export", "a", "--json", "--json"])).unwrap_err();
    parse_args(&argv(&["--export", "a", "--force"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--export-preset", "release", "--json"])),
        Ok(Command::ExportPreset { json: true, .. })
    ));
    assert!(matches!(
        parse_args(&argv(&["--list-export-presets"])),
        Ok(Command::ListExportPresets { json: false })
    ));
    assert!(matches!(
        parse_args(&argv(&[
            "--save-export-preset",
            "release",
            "my_mod",
            "--allow-game-running"
        ])),
        Ok(Command::SaveExportPreset {
            allow_game_running: true,
            allow_incomplete_load: false,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&["--delete-export-preset", "release"])),
        Ok(Command::DeleteExportPreset { .. })
    ));
    assert!(matches!(
        parse_args(&argv(&["--fix-ptf", "Mods/x"])),
        Ok(Command::FixPtf {
            apply: false,
            json: false,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&["--fix-ptf", "Mods/x", "--apply", "--json"])),
        Ok(Command::FixPtf {
            apply: true,
            json: true,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&["--repack", "mod.zip"])),
        Ok(Command::Repack { choice: None, .. })
    ));
    assert!(matches!(
        parse_args(&argv(&["--repack", "--backup", "Data/x.pak"])),
        Ok(Command::Repack {
            choice: Some(crate::archive::RepackChoice::BackupExisting),
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&["--repack", "x.7z", "--suffixed"])),
        Ok(Command::Repack {
            choice: Some(crate::archive::RepackChoice::Suffixed),
            ..
        })
    ));
    parse_args(&argv(&["--repack"])).unwrap_err();
    parse_args(&argv(&["--repack", "a.zip", "b.zip"])).unwrap_err();
    parse_args(&argv(&["--repack", "a.pak", "--backup", "--replace"])).unwrap_err();
    parse_args(&argv(&["--repack", "a.pak", "--force"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--convert-ptf", "Mods/x"])),
        Ok(Command::ConvertPtf {
            apply: false,
            json: false,
            vanilla: None,
            removals: crate::ptf_convert::RemovalPolicy::KeepFull,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&[
            "--convert-ptf",
            "--vanilla",
            "game",
            "Mods/x",
            "--apply",
            "--json",
            "--removals",
            "drop",
        ])),
        Ok(Command::ConvertPtf {
            apply: true,
            json: true,
            removals: crate::ptf_convert::RemovalPolicy::DropRemovals,
            ..
        })
    ));
    parse_args(&argv(&["--convert-ptf"])).unwrap_err();
    parse_args(&argv(&["--convert-ptf", "Mods/x", "--apply", "--dry-run"])).unwrap_err();
    parse_args(&argv(&["--convert-ptf", "Mods/x", "--removals", "yolo"])).unwrap_err();
    parse_args(&argv(&["--convert-ptf", "Mods/x", "--vanilla"])).unwrap_err();
    parse_args(&argv(&["--convert-ptf", "Mods/x", "--force"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--export-glb", "rock.cgf", "rock.glb"])),
        Ok(Command::ExportGlb {
            open_blender: false,
            overwrite: false,
            objectdir: None,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&[
            "--export-glb",
            "--objectdir",
            "game",
            "rock.cgf",
            "rock.glb",
            "--open-blender",
            "--overwrite",
        ])),
        Ok(Command::ExportGlb {
            open_blender: true,
            overwrite: true,
            ..
        })
    ));
    parse_args(&argv(&["--export-glb", "rock.cgf"])).unwrap_err();
    parse_args(&argv(&["--export-glb", "a.cgf", "a.glb", "b.glb"])).unwrap_err();
    parse_args(&argv(&["--export-glb", "a.cgf", "a.glb", "--force"])).unwrap_err();
    parse_args(&argv(&["--export-glb", "a.cgf", "a.glb", "--objectdir"])).unwrap_err();
    parse_args(&argv(&["--fix-ptf"])).unwrap_err();
    parse_args(&argv(&["--export-preset"])).unwrap_err();
    parse_args(&argv(&["--save-export-preset", "only-name"])).unwrap_err();
    parse_args(&argv(&["--delete-export-preset", "a", "b"])).unwrap_err();
}

#[test]
fn set_shapes() {
    match parse_args(&argv(&["--set", "language=hu"])) {
        Ok(Command::Set { key, value }) => {
            assert_eq!((key.as_str(), value.as_str()), ("language", "hu"));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        parse_args(&argv(&["--set", "language", "hu"])),
        Ok(Command::Set { .. })
    ));
    // Value may contain '='; empty key may not.
    assert!(matches!(
        parse_args(&argv(&["--set", "k=a=b"])),
        Ok(Command::Set { .. })
    ));
    parse_args(&argv(&["--set", "=v"])).unwrap_err();
    parse_args(&argv(&["--set"])).unwrap_err();
    parse_args(&argv(&["--set", "a", "b", "c"])).unwrap_err();
}

#[test]
fn scan_shapes_and_validation() {
    let Ok(Command::ScanPaks(scan)) = parse_args(&argv(&[
        "--scan-paks",
        "Data",
        "--summary",
        "--grep",
        "Foo",
        "--ext",
        ".xml,lua",
        "--skip-ext",
        "dds",
        "--limit",
        "5",
    ])) else {
        panic!("scan parse");
    };
    assert_eq!(scan.path.as_deref(), Some("Data"));
    assert!(scan.filter.summary);
    assert_eq!(scan.filter.grep.as_deref(), Some("foo"));
    assert_eq!(scan.filter.exts, ["xml", "lua"]);
    assert_eq!(scan.filter.skip_exts, ["dds"]);
    assert_eq!(scan.filter.limit, Some(5));
    scan.validate().expect("valid scan args");

    parse_args(&argv(&["--scan-paks", "--limit", "x"])).unwrap_err();
    parse_args(&argv(&["--scan-paks", "--grep"])).unwrap_err();
    parse_args(&argv(&["--scan-paks", "a", "b"])).unwrap_err();
    parse_args(&argv(&["--scan-paks", "--bogus"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--scan-paks", "--help"])),
        Ok(Command::ScanHelp)
    ));
    // Combination rules live in validate(), not parse.
    let Ok(Command::ScanPaks(scan)) = parse_args(&argv(&["--scan-paks", "--json"])) else {
        panic!("scan parse");
    };
    scan.validate().unwrap_err();
    let Ok(Command::ScanPaks(scan)) =
        parse_args(&argv(&["--scan-paks", "--audit-unused", "--summary"]))
    else {
        panic!("scan parse");
    };
    scan.validate().unwrap_err();
    let Ok(Command::ScanPaks(scan)) = parse_args(&argv(&[
        "--scan-paks",
        "--snapshot",
        "a.json",
        "--diff",
        "a.json",
    ])) else {
        panic!("scan parse");
    };
    scan.validate().unwrap_err();
}

#[test]
fn tex_shapes() {
    assert!(matches!(
        parse_args(&argv(&["tex"])),
        Ok(Command::Tex(TexCommand::Help))
    ));
    assert!(matches!(
        parse_args(&argv(&["tex", "info", "a.dds"])),
        Ok(Command::Tex(TexCommand::Info(_)))
    ));
    parse_args(&argv(&["tex", "info"])).unwrap_err();
    parse_args(&argv(&["tex", "info", "a.dds", "b"])).unwrap_err();
    parse_args(&argv(&["tex", "--help", "x"])).unwrap_err();
    parse_args(&argv(&["tex", "bogus"])).unwrap_err();
    let Ok(Command::Tex(TexCommand::Convert {
        direction,
        input,
        output,
        recursive,
        opts,
    })) = parse_args(&argv(&[
        "tex", "import", "in.tif", "-o", "out.dds", "-r", "--png", "--raw",
    ]))
    else {
        panic!("tex convert parse");
    };
    assert_eq!(direction, KcdDirection::Importer);
    assert_eq!(input, PathBuf::from("in.tif"));
    assert_eq!(output, Some(PathBuf::from("out.dds")));
    assert!(recursive && opts.save_raw_dds);
    parse_args(&argv(&["tex", "convert"])).unwrap_err();
    parse_args(&argv(&["tex", "convert", "a", "b"])).unwrap_err();
    parse_args(&argv(&["tex", "convert", "a", "--bogus"])).unwrap_err();
    parse_args(&argv(&["tex", "convert", "a", "-o"])).unwrap_err();
    // Invoked under the legacy binary name.
    let legacy: Vec<String> = ["modforge-tex", "info", "a.dds"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert!(matches!(
        parse_args(&legacy),
        Ok(Command::Tex(TexCommand::Info(_)))
    ));
    let legacy_exe: Vec<String> = [r"C:\tools\modforge-tex.exe", "info", "a.dds"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert!(matches!(
        parse_args(&legacy_exe),
        Ok(Command::Tex(TexCommand::Info(_)))
    ));
    // A path component is not the binary name.
    let gui: Vec<String> = ["/home/modforge-tex-backup/ModForge"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert!(matches!(parse_args(&gui), Ok(Command::Gui)));
    // Value options given twice are usage, not last-wins.
    parse_args(&argv(&["tex", "convert", "a", "-o", "x", "-o", "y"])).unwrap_err();
    parse_args(&argv(&["--scan-paks", "--limit", "1", "--limit", "2"])).unwrap_err();
    parse_args(&argv(&["--scan-paks", "--grep", "a", "--grep", "b"])).unwrap_err();
    parse_args(&argv(&[
        "--scan-paks",
        "--snapshot",
        "a",
        "--snapshot",
        "b",
    ]))
    .unwrap_err();
    // A flag is not an option value; `--` makes the rest
    // positional (dash-named paths).
    parse_args(&argv(&["--scan-paks", "--snapshot", "--json"])).unwrap_err();
    parse_args(&argv(&["--scan-paks", "--grep", "--summary"])).unwrap_err();
    parse_args(&argv(&["tex", "convert", "a", "-o", "--png"])).unwrap_err();
    assert!(matches!(
        parse_args(&argv(&["--scan-paks", "--", "-weird"])),
        Ok(Command::ScanPaks(_))
    ));
    assert!(matches!(
        parse_args(&argv(&["tex", "convert", "--", "-weird.dds"])),
        Ok(Command::Tex(TexCommand::Convert { .. }))
    ));
}

#[test]
fn scan_filter_shows() {
    use crate::services::{PakScanFailure, ScanFailureReason};
    let failure = |name: &str| PakScanFailure {
        name: name.to_owned(),
        reason: ScanFailureReason::SkippedBinary,
    };
    let mut filter = ScanFilter {
        hide_skipped: true,
        ..Default::default()
    };
    assert!(!filter.shows(&failure("a/b.xml")));
    filter.hide_skipped = false;
    filter.exts = vec!["xml".into()];
    assert!(filter.shows(&failure("a/b.XML")));
    assert!(!filter.shows(&failure("a/b.lua")));
    filter.exts.clear();
    filter.skip_exts = vec!["dds".into()];
    assert!(!filter.shows(&failure("a/tex.dds.1a")));
    assert!(filter.shows(&failure("a/tex.png")));
    filter.skip_exts.clear();
    filter.grep = Some("tex".into());
    assert!(filter.shows(&failure("a/TEX.dds")));
}

#[test]
fn export_pak_split_flag() {
    assert!(matches!(
        parse_args(&argv(&["--export", "m", "--pak-split-mib", "64"])),
        Ok(Command::Export {
            pak_split_mib: Some(64),
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&["--export-plan", "m", "--pak-split-mib=0"])),
        Ok(Command::ExportPlan {
            pak_split_mib: Some(0),
            ..
        })
    ));
    parse_args(&argv(&["--export", "m", "--pak-split-mib", "9999"])).unwrap_err();
    parse_args(&argv(&["--export", "m", "--pak-split-mib"])).unwrap_err();
}

#[test]
fn blacksmith_recipe_shapes() {
    assert!(matches!(
        parse_args(&argv(&[
            "--blacksmith-recipe",
            "Mods/my_mod",
            "recipe.json",
            "--dry-run",
            "--json"
        ])),
        Ok(Command::BlacksmithRecipe {
            dry_run: true,
            json: true,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&[
            "--blacksmith-recipe",
            "Mods/my_mod",
            "recipe.json"
        ])),
        Ok(Command::BlacksmithRecipe {
            dry_run: false,
            json: false,
            ..
        })
    ));
    parse_args(&argv(&["--blacksmith-recipe", "Mods/my_mod"])).unwrap_err();
    parse_args(&argv(&[
        "--blacksmith-recipe",
        "Mods/my_mod",
        "recipe.json",
        "--apply",
    ]))
    .unwrap_err();
}

#[test]
fn tbl_info_args() {
    assert!(matches!(
        parse_args(&argv(&["--tbl-info", "perk.tbl", "--json"])),
        Ok(Command::TblInfo { json: true, .. })
    ));
    assert!(matches!(
        parse_args(&argv(&["--tbl-info", "perk.tbl"])),
        Ok(Command::TblInfo { json: false, .. })
    ));
    parse_args(&argv(&["--tbl-info"])).unwrap_err();
    parse_args(&argv(&["--tbl-info", "a.tbl", "b.tbl"])).unwrap_err();
}

#[test]
fn native_package_args() {
    assert!(matches!(
        parse_args(&argv(&["--native-package", "folder", "out.zip", "--apply"])),
        Ok(Command::NativePackage {
            apply: true,
            kcse_mod: None,
            ..
        })
    ));
    assert!(matches!(
        parse_args(&argv(&[
            "--native-package",
            "folder",
            "out.zip",
            "--kcse-mod",
            "fw_mod"
        ])),
        Ok(Command::NativePackage {
            kcse_mod: Some(ref m),
            ..
        }) if m == "fw_mod"
    ));
    parse_args(&argv(&["--native-package", "folder"])).unwrap_err();
    parse_args(&argv(&["--native-package", "f", "o", "--kcse-mod"])).unwrap_err();
}
