//! Tests for `paths` (split out of `paths.rs` for readability).

use super::*;
use std::path::Path;

#[test]
fn stage_paths_are_only_data_stage() {
    assert!(is_stage_inner("_stage/Tables/Libs/Tables/x.xml"));
    assert!(is_stage_inner("_STAGE/x.pak"));
    assert!(!is_stage_inner("Scripts/_stage/x.lua"));
    assert!(!is_stage_inner("_stage2/x.lua"));
    assert!(!is_stage_inner("x_stage.pak"));
    assert!(is_stage_rel("Data/_stage/Tables/x.xml"));
    assert!(is_stage_rel("data/_STAGE/x.pak"));
    assert!(!is_stage_rel("Data/Scripts/_stage/x.lua"));
    assert!(!is_stage_rel("Data/x_stage.pak"));
    assert!(!is_stage_rel("Localization/_stage/x.xml"));
    assert!(!is_stage_rel("_stage/x.xml"));
}

#[test]
fn child_dirs_ci_canonical_first() {
    let dir = crate::util::temp_dir("child-dirs-ci");
    for name in ["Data", "data", "DATA", "Other"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    let dirs = child_dirs_ci(&dir, "Data");
    // Case-insensitive filesystems collapse the variants
    // into one folder; either way canonical spelling is
    // first and every hit is a Data variant.
    assert_eq!(dirs[0].file_name().unwrap(), "Data");
    assert!(dirs.iter().all(|d| d
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("Data"))));
    assert!(child_dirs_ci(&dir, "Localization").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mods_only_workspace_resolution() {
    let dir = crate::util::temp_dir("ws");
    // folder full of mods, no game install
    std::fs::create_dir_all(dir.join("my_mod")).unwrap();
    std::fs::write(dir.join("my_mod/mod.manifest"), "<kcd_mod/>").unwrap();
    let game = dir.to_string_lossy().into_owned();
    assert!(is_mods_only_workspace(&game));
    assert_eq!(mods_dir(&game), dir);
    assert_eq!(mod_folder(&game, "my_mod"), dir.join("my_mod"));
    // a real install layout wins over the workspace heuristic
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    assert!(!is_mods_only_workspace(&game));
    assert_eq!(mods_dir(&game), dir.join("Mods"));
    // empty folder: default layout (Mods gets created on scan)
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(!is_mods_only_workspace(&empty.to_string_lossy()));
    assert_eq!(mods_dir(&empty.to_string_lossy()), empty.join("Mods"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mod_folder_resolves_folder_name_mismatch() {
    let dir = crate::util::temp_dir("folder-resolve");
    std::fs::create_dir_all(dir.join("Mods/Bacchus")).unwrap();
    std::fs::write(
        dir.join("Mods/Bacchus/mod.manifest"),
        "<kcd_mod><info><modid>bacchus</modid></info></kcd_mod>",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("Mods/kosovo")).unwrap();
    std::fs::write(
        dir.join("Mods/kosovo/mod.manifest"),
        "<kcd_mod><info><modid>veteran_od_kosova_pole</modid></info></kcd_mod>",
    )
    .unwrap();
    let game = dir.to_string_lossy().into_owned();
    // Case-insensitive filesystems (Windows/macOS) resolve
    // Mods/bacchus directly; compare canonicalized paths.
    assert_eq!(
        std::fs::canonicalize(mod_folder(&game, "bacchus")).unwrap(),
        std::fs::canonicalize(dir.join("Mods/Bacchus")).unwrap()
    );
    assert_eq!(
        mod_folder(&game, "veteran_od_kosova_pole"),
        dir.join("Mods/kosovo")
    );
    assert_eq!(mod_folder(&game, "new_mod"), dir.join("Mods/new_mod"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mod_folder_exact_name_folder_does_not_shadow_manifest_owner() {
    let dir = crate::util::temp_dir("folder-shadow");
    // Mods/bacchus declares a different id; the real
    // bacchus lives in Bacchus_real/. Export/delete for
    // bacchus must resolve to the manifest owner.
    for (folder, id) in [("bacchus", "other_mod"), ("Bacchus_real", "bacchus")] {
        std::fs::create_dir_all(dir.join("Mods").join(folder)).unwrap();
        std::fs::write(
            dir.join("Mods").join(folder).join("mod.manifest"),
            format!("<kcd_mod><info><modid>{id}</modid></info></kcd_mod>"),
        )
        .unwrap();
    }
    let game = dir.to_string_lossy().into_owned();
    assert_eq!(mod_folder(&game, "bacchus"), dir.join("Mods/Bacchus_real"));
    assert_eq!(mod_folder(&game, "other_mod"), dir.join("Mods/bacchus"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mod_folder_duplicate_modid_resolves_to_scan_kept_folder() {
    let dir = crate::util::temp_dir("folder-duplicate");
    // Two folders declare same_mod; scan keeps the first
    // in sorted order (aaa), so resolution must too —
    // not the exact-name folder.
    for folder in ["aaa", "same_mod"] {
        std::fs::create_dir_all(dir.join("Mods").join(folder)).unwrap();
        std::fs::write(
            dir.join("Mods").join(folder).join("mod.manifest"),
            "<kcd_mod><info><modid>same_mod</modid></info></kcd_mod>",
        )
        .unwrap();
    }
    // A plain folder (no manifest) earlier in sorted
    // order likewise wins over a later manifest owner,
    // matching scan's folder-name identity for it.
    std::fs::create_dir_all(dir.join("Mods/plain_mod")).unwrap();
    std::fs::create_dir_all(dir.join("Mods/zzz")).unwrap();
    std::fs::write(
        dir.join("Mods/zzz/mod.manifest"),
        "<kcd_mod><info><modid>plain_mod</modid></info></kcd_mod>",
    )
    .unwrap();
    let game = dir.to_string_lossy().into_owned();
    assert_eq!(mod_folder(&game, "same_mod"), dir.join("Mods/aaa"));
    assert_eq!(mod_folder(&game, "plain_mod"), dir.join("Mods/plain_mod"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn declared_mod_id_matches_loaded_identity() {
    // Commented-out and prefix-tag ids are not the id;
    // UTF-16 manifests parse like load does; malformed
    // XML falls back to the folder name like load does.
    assert_eq!(
        manifest_modid(
            b"<kcd_mod><!-- <modid>old</modid> --><info><modidx>x</modidx><modid>real</modid></info></kcd_mod>"
        )
        .as_deref(),
        Some("real")
    );
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "<kcd_mod><info><modid>real</modid></info></kcd_mod>"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    assert_eq!(manifest_modid(&utf16).as_deref(), Some("real"));
    assert_eq!(manifest_modid(b"<kcd_mod><modid>real"), None);
    assert_eq!(manifest_modid(b"<kcd_mod/>"), None);
}

#[test]
fn canonical_casing() {
    assert_eq!(
        canonical_inner_path("libs/tables/rpg/perk.xml"),
        "Libs/Tables/rpg/perk.xml"
    );
    assert_eq!(
        canonical_inner_path(r"LIBS\UI\textures\ICONS\Perks\a.dds"),
        "Libs/UI/Textures/Icons/Perks/a.dds"
    );
    assert_eq!(
        canonical_inner_path("scripts/mods/my_mod.lua"),
        "Scripts/Mods/my_mod.lua"
    );
    assert_eq!(
        canonical_inner_path("localization/english/dialog/line.ogg"),
        "Localization/English/Dialog/line.ogg"
    );
    // Unknown segments and the file name stay verbatim.
    assert_eq!(
        canonical_inner_path("Objects/MyThing/Custom.XML"),
        "Objects/MyThing/Custom.XML"
    );
    assert_eq!(canonical_inner_path("readme.txt"), "readme.txt");
    // Context-free segments are not canonicalized.
    assert_eq!(canonical_inner_path("tables/items.tbl"), "tables/items.tbl");
    assert_eq!(canonical_pak_stem("tables"), Some("Tables"));
    assert_eq!(canonical_pak_stem("TABLES"), Some("Tables"));
    assert_eq!(canonical_pak_stem("ipl_gamedata"), Some("IPL_GameData"));
    assert_eq!(canonical_pak_stem("data"), Some("data"));
    assert_eq!(canonical_pak_stem("my_mod"), None);
}

#[test]
fn canonical_path_cross_platform_edges() {
    // Windows reserved names, long segments and
    // non-ASCII (NFC/NFD) file names pass through
    // verbatim: canonicalization only respells known
    // directory segments, it never renames user files.
    assert_eq!(
        canonical_inner_path("libs/tables/CON.xml"),
        "Libs/Tables/CON.xml"
    );
    assert_eq!(canonical_inner_path("Objects/NUL.dds"), "Objects/NUL.dds");
    let long = "a".repeat(200);
    assert_eq!(
        canonical_inner_path(&format!("libs/tables/{long}.xml")),
        format!("Libs/Tables/{long}.xml")
    );
    // NFC and NFD spellings stay distinct and untouched.
    let nfc = "Libs/Tables/caf\u{e9}.xml";
    let nfd = "Libs/Tables/cafe\u{301}.xml";
    assert_eq!(canonical_inner_path(nfc), nfc);
    assert_eq!(canonical_inner_path(nfd), nfd);
    assert_ne!(canonical_inner_path(nfc), canonical_inner_path(nfd));
    // Backslash separators normalize; mixed case known
    // segments canonicalize regardless of parent case.
    assert_eq!(
        canonical_inner_path(r"LiBs\TaBlEs\rpg\perk.xml"),
        "Libs/Tables/rpg/perk.xml"
    );
}

#[test]
fn canonical_path_single_pass_edges() {
    // Empty segments and trailing separators keep their
    // shape; only directory segments canonicalize.
    assert_eq!(canonical_inner_path(""), "");
    assert_eq!(canonical_inner_path("libs/tables/"), "Libs/Tables/");
    assert_eq!(
        canonical_inner_path("libs//tables/x.xml"),
        "Libs//tables/x.xml"
    );
    assert_eq!(
        canonical_inner_path("/libs/tables/x.xml"),
        "/Libs/Tables/x.xml"
    );
    // Language identity under Localization, any spelling
    // (Dialog only canonicalizes under the pak-stem
    // spelling, so `en/dialog` keeps its lowercase dialog).
    assert_eq!(
        canonical_inner_path("localization/en/dialog/line.ogg"),
        "Localization/English/dialog/line.ogg"
    );
    assert_eq!(
        canonical_inner_path("Localization/ENGLISH_XML/DIALOG/line.ogg"),
        "Localization/English_xml/Dialog/line.ogg"
    );
    // Non-ASCII parent identity is full Unicode lowercasing,
    // not ASCII folding: KELVIN SIGN lowercases to `k`, so
    // this is the Turkish folder and Dialog canonicalizes.
    assert_eq!(
        canonical_inner_path("localization/tur\u{212a}ish/dialog/line.ogg"),
        "Localization/Turkish/Dialog/line.ogg"
    );
}

#[test]
fn existing_child_ci_finds_lowercase_dirs() {
    let dir = crate::util::temp_dir("child-ci");
    std::fs::create_dir_all(dir.join("Mods/my_mod/data")).unwrap();
    std::fs::create_dir_all(dir.join("Mods/my_mod/localization")).unwrap();
    let game = dir.to_string_lossy().into_owned();
    // Case-insensitive filesystems resolve Data/ directly;
    // compare canonicalized paths.
    assert_eq!(
        std::fs::canonicalize(mod_data_dir(&game, "my_mod")).unwrap(),
        std::fs::canonicalize(dir.join("Mods/my_mod/data")).unwrap(),
        "existing lowercase dir is used, not duplicated"
    );
    assert_eq!(
        std::fs::canonicalize(mod_local_dir(&game, "my_mod")).unwrap(),
        std::fs::canonicalize(dir.join("Mods/my_mod/localization")).unwrap()
    );
    // Nothing on disk yet: canonical spelling.
    assert_eq!(
        mod_data_dir(&game, "new_mod"),
        dir.join("Mods/new_mod/Data")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_dirs_match_java() {
    let home = Path::new("/home/u");
    assert_eq!(
        config_dir_for(
            "windows",
            Some("C:\\Users\\u\\AppData\\Roaming"),
            None,
            home
        ),
        PathBuf::from("C:\\Users\\u\\AppData\\Roaming").join("ModForge")
    );
    assert_eq!(
        config_dir_for("windows", Some("  "), None, home),
        home.join("AppData/Roaming/ModForge")
    );
    assert_eq!(
        config_dir_for("macos", None, None, home),
        home.join("Library/Application Support/ModForge")
    );
    assert_eq!(
        config_dir_for("linux", None, Some("/xdg"), home),
        PathBuf::from("/xdg/modforge")
    );
    assert_eq!(
        config_dir_for("linux", None, None, home),
        home.join(".config/modforge")
    );
    assert_eq!(
        config_dir_for("freebsd", None, None, home),
        home.join(".config/modforge")
    );
}
