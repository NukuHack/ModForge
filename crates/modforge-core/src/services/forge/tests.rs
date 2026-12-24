//! Tests for `forge` (split out of `forge.rs` for readability).

use super::Forge;

#[test]
fn loaded_flags_distinguish_not_loaded_from_loaded_empty() {
    let dir = std::env::temp_dir().join(format!("modforge-forge-flags-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let mut forge = Forge::new(dir.clone());
    forge.user_config.auto_load_game_data = false;
    forge.user_config.load_mods = false;
    forge.user_config.game_dir = dir.to_string_lossy().into_owned();
    forge.init();
    assert!(!forge.game_data_loaded, "toggle off: not loaded");
    assert!(!forge.mods_loaded, "toggle off: not loaded");
    // Explicit loads against an empty game dir: loaded, but empty.
    forge.load_game_data();
    forge.scan_mods();
    assert!(forge.game_data_loaded);
    assert!(forge.mods_loaded);
    assert!(forge.mods.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_creates_no_config_dir() {
    // Headless construction is side-effect free; the first
    // save creates the directory.
    let dir = std::env::temp_dir().join(format!("modforge-forge-nodir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let forge = Forge::new(dir.clone());
    assert!(!dir.exists(), "Forge::new created {}", dir.display());
    forge.save_user_config().expect("save creates parent");
    assert!(dir.is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scan_duplicate_modid_warns_instead_of_silent_skip() {
    let dir = std::env::temp_dir().join(format!("modforge-forge-dup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["aaa", "bbb"] {
        let mod_dir = dir.join("Mods").join(folder);
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        std::fs::write(
            mod_dir.join("mod.manifest"),
            "<kcd_mod><info><name>Same</name><modid>same_mod</modid></info></kcd_mod>",
        )
        .expect("manifest");
    }
    let mut forge = Forge::new(dir.clone());
    forge.user_config.game_dir = dir.to_string_lossy().into_owned();
    forge.scan_mods();
    assert_eq!(forge.mods.len(), 1);
    assert!(
        forge.mods[0]
            .load_warnings
            .iter()
            .any(|w| w.contains("same modid") && w.contains("bbb")),
        "{:?}",
        forge.mods[0].load_warnings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scan_orders_mods_by_name_with_folder_fallback() {
    let dir = std::env::temp_dir().join(format!("modforge-forge-order-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Folder order (aaa, mmm, zzz) is deliberately not name
    // order; the nameless mod sorts by its folder name.
    for (folder, name, id) in [
        ("aaa", "Zebra Mod", "zebra"),
        ("mmm", "", "nameless"),
        ("zzz", "apple mod", "apple"),
        ("bbb", "Banana", "banana"),
    ] {
        let mod_dir = dir.join("Mods").join(folder);
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        std::fs::write(
            mod_dir.join("mod.manifest"),
            format!("<kcd_mod><info><name>{name}</name><modid>{id}</modid></info></kcd_mod>"),
        )
        .expect("manifest");
    }
    let mut forge = Forge::new(dir.clone());
    forge.user_config.game_dir = dir.to_string_lossy().into_owned();
    forge.scan_mods();
    let ids: Vec<&str> = forge.mods.iter().map(|m| m.id.as_str()).collect();
    // apple (name) < Banana (name, case-insensitive) <
    // mmm (folder fallback) < Zebra Mod (name).
    assert_eq!(ids, ["apple", "banana", "nameless", "zebra"]);
    let _ = std::fs::remove_dir_all(&dir);
}
