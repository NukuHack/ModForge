//! Tests for `user_config` (split out of `user_config.rs` for readability).

use super::*;

#[test]
fn round_trip_and_legacy() {
    let dir = crate::util::temp_dir("uc");
    let path = dir.join("userconfig.json");
    let cfg = UserConfig {
        game_dir: "/games/kcd2".into(),
        user_name: "nukuhack".into(),
        language: Language::from_iso_code("hu").unwrap(),
        auto_load_game_data: false,
        load_all_icons: false,
        load_materials: true,
        load_audio: true,
        load_lua: true,
        load_mods: false,
        load_files: true,
        load_adb: true,
        ..Default::default()
    };
    cfg.save(&path).unwrap();
    assert_eq!(UserConfig::load(&path), cfg);
    // legacy key is ignored, bad language -> English
    std::fs::write(
        &path,
        r#"{"gameDirectory":"/x","language":"xx","autoLoadGameData":"yes"}"#,
    )
    .unwrap();
    let cfg = UserConfig::load(&path);
    assert_eq!(cfg.game_dir, "");
    assert_eq!(cfg.language, Language::ENGLISH);
    assert!(cfg.auto_load_game_data);
    assert!(cfg.load_all_icons);
    assert!(cfg.load_mods, "load mods defaults on");
    assert!(cfg.preview_icons, "preview icons default on");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_keys_and_version_survive_save() {
    let dir = crate::util::temp_dir("uc-extra");
    let path = dir.join("userconfig.json");
    std::fs::write(
        &path,
        r#"{"version":2,"future":{"x":1},"gameDir":"/g","loadFiles":true}"#,
    )
    .unwrap();
    let mut cfg = UserConfig::load(&path);
    assert_eq!(cfg.version, 2);
    cfg.load_audio = true;
    cfg.save(&path).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(v["version"], 2);
    assert_eq!(v["future"]["x"], 1);
    assert_eq!(v["gameDir"], "/g");
    assert_eq!(v["loadAudio"], true);
    assert_eq!(UserConfig::load(&path), cfg);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_backs_up_corrupt_existing_config() {
    let dir = crate::util::temp_dir("uc-bak");
    let path = dir.join("userconfig.json");
    std::fs::write(&path, "{not json").unwrap();
    UserConfig::default().save(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("userconfig.json.bak")).unwrap(),
        "{not json"
    );
    serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bool_field_table_is_single_source() {
    // Every bool key in SETTING_KEYS is settable, saved and
    // reported, in the same order — the drift the field
    // table exists to prevent.
    let cfg = UserConfig::default();
    let table_keys: Vec<&str> = cfg.bool_fields().iter().map(|(k, _)| *k).collect();
    let setting_bool_keys: Vec<&str> = UserConfig::SETTING_KEYS
        .iter()
        .filter(|(_, shape)| *shape == "true/false")
        .map(|(k, _)| *k)
        .collect();
    assert_eq!(table_keys, setting_bool_keys);
    let reported: Vec<&str> = cfg
        .settings()
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| table_keys.contains(k))
        .collect();
    assert_eq!(reported, table_keys);
    for key in &table_keys {
        let mut cfg = UserConfig::default();
        let before = cfg.bool_value(key).unwrap();
        let flipped = if before { "false" } else { "true" };
        assert_eq!(
            cfg.set_setting(key, flipped).unwrap(),
            format!("{key}={flipped}")
        );
        assert_eq!(cfg.bool_value(key), Some(!before));
        assert!(cfg.to_json().contains(&format!("\"{key}\":{}", !before)));
        assert_eq!(cfg.newly_enabled(&UserConfig::default(), &[key]), !before);
    }
    assert_eq!(cfg.bool_value("gameDir"), None);
}

#[test]
fn set_one_setting_at_a_time() {
    let mut cfg = UserConfig::default();
    assert_eq!(
        cfg.set_setting("game-dir", "/games/kcd2").unwrap(),
        "gameDir=/games/kcd2"
    );
    assert_eq!(
        cfg.set_setting("loadAllIcons", "off").unwrap(),
        "loadAllIcons=false"
    );
    assert!(!cfg.load_all_icons);
    assert_eq!(cfg.set_setting("language", "hu").unwrap(), "language=hu");
    cfg.set_setting("language", "xx").unwrap_err();
    cfg.set_setting("autoLoadGameData", "maybe").unwrap_err();
    cfg.set_setting("nope", "1").unwrap_err();
    // untouched settings keep their values
    assert_eq!(cfg.game_dir, "/games/kcd2");
    assert!(cfg.auto_load_game_data);
}

#[test]
fn merge_loc_fallback_defaults_off_and_chain_validates() {
    let mut cfg = UserConfig::default();
    assert!(!cfg.merge_loc_fallback);
    assert_eq!(cfg.merge_loc_fallback_chain, "es, fr, de, en");
    assert_eq!(
        cfg.set_setting("merge-loc-fallback", "true").unwrap(),
        "mergeLocFallback=true"
    );
    assert_eq!(
        cfg.set_setting("mergeLocFallbackChain", "de, en").unwrap(),
        "mergeLocFallbackChain=de, en"
    );
    // A chain with an unknown language is refused, old kept.
    cfg.set_setting("mergeLocFallbackChain", "de, klingon")
        .unwrap_err();
    assert_eq!(cfg.merge_loc_fallback_chain, "de, en");
    let dir = crate::util::temp_dir("uc-loc-fallback");
    let path = dir.join("userconfig.json");
    cfg.save(&path).unwrap();
    let loaded = UserConfig::load(&path);
    assert!(loaded.merge_loc_fallback);
    assert_eq!(loaded.merge_loc_fallback_chain, "de, en");
    let _ = std::fs::remove_dir_all(&dir);
}
