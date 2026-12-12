//! Fixture tests carried over from the Java test resources: same files,
//! same expectations where the Java behavior was correct.

use modforge_core::cfg::load_config_file;
use modforge_core::image::{import_texture, FormatProfile};
use modforge_core::localization::parse_table;
use modforge_core::services::{index_icons_from_pak, load_items, read_items_from_xml};
use modforge_core::storm::Storm;
use modforge_core::user_config::UserConfig;
use std::path::PathBuf;

fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

#[test]
fn storm_fixture_round_trips() {
    let bytes = std::fs::read(fixture("item_xml/underwear.xml")).unwrap();
    let storm = Storm::parse_bytes(&bytes);
    assert_eq!(storm.rules.len(), 45);
    let again = Storm::parse_bytes(storm.serialize().as_bytes());
    assert_eq!(again.rules.len(), 45);
    assert_eq!(again.rules[0].name(), storm.rules[0].name());
}

#[test]
fn item_table_fixture_parses() {
    let bytes = std::fs::read(fixture("item_xml/item__lootinfo.xml")).unwrap();
    let mut items = Vec::new();
    read_items_from_xml(&bytes, "item__lootinfo.xml", &mut items);
    assert!(!items.is_empty());
    assert!(items
        .iter()
        .any(|i| i.id == "578c1e67-7c0f-4a9f-8f03-2735b6f81688"));
}

#[test]
fn perk_pak_loads_items() {
    let dir = std::env::temp_dir().join(format!("modforge-fixture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(fixture("item_xml/perk-data.pak"), dir.join("perk-data.pak")).unwrap();
    // ignored pak name must not be loaded
    std::fs::copy(fixture("item_xml/perk-data.pak"), dir.join("scripts.pak")).unwrap();
    let items = load_items(&dir);
    assert!(!items.is_empty(), "perk-data.pak should yield items");
    assert!(items.iter().all(|i| i.path.starts_with("perk-data.pak:")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn localization_fixture_parses() {
    let bytes = std::fs::read(fixture("lang_xml/eng-local.xml")).unwrap();
    let table = parse_table(&bytes);
    assert_eq!(
        table
            .get("ui_hud_butcher_withquestitem")
            .map(String::as_str),
        Some("Butcher «»")
    );
}

#[test]
fn cfg_fixtures_parse() {
    let autoexec = load_config_file(&fixture("cfg/autoexec.cfg"));
    assert_eq!(autoexec.get("sys_spec").map(String::as_str), Some("1"));
    // inline ; comment stripped
    assert_eq!(
        autoexec
            .get("sys_enable_budgetmonitoring")
            .map(String::as_str),
        Some("1")
    );
    let _mod_cfg = load_config_file(&fixture("cfg/mod.cfg"));
}

#[test]
fn legacy_userconfig_ignored_keys() {
    // fixture uses the legacy `gameDirectory` key, which current code
    // (Java and Rust) does not read
    let cfg = UserConfig::load(&fixture("json/userconfig.json"));
    assert_eq!(cfg.game_dir, "");
    assert_eq!(cfg.user_name, "nukuhack");
}

#[test]
fn icon_pak_indexes_dds() {
    let icons = index_icons_from_pak(&fixture("img/test.pak"));
    // fixture pak may or may not contain Libs/UI/Textures entries; either
    // way indexing must not panic and paths must be pak-prefixed
    for icon in &icons {
        assert!(icon.path.contains(".pak:"), "{}", icon.path);
    }
}

#[test]
fn texture_import_profiles() {
    assert_eq!(
        FormatProfile::detect("rock_dif.png"),
        FormatProfile::Diffuse
    );
    assert_eq!(FormatProfile::detect("rock_nrm.png"), FormatProfile::Normal);
    assert_eq!(FormatProfile::detect("rock_id.png"), FormatProfile::Id);
    assert_eq!(FormatProfile::detect("rock.png"), FormatProfile::Unknown);

    let png = std::fs::read(fixture("img/test.png")).unwrap();
    let result = import_texture("test_dif.png", &png, None);
    assert!(result.conversion_succeeded, "{}", result.summary());
    assert!(result
        .converted_dds
        .as_deref()
        .is_some_and(|b| b.starts_with(b"DDS ")));

    let garbage = import_texture("x_dif.png", b"not an image", None);
    assert!(!garbage.conversion_succeeded);
}

#[test]
fn dds_fixtures_decode() {
    for name in ["img/test-dxt1.dds", "img/test-dxt5.dds"] {
        let bytes = std::fs::read(fixture(name)).unwrap();
        let result = import_texture(name, &bytes, None);
        assert!(result.conversion_succeeded, "{name}: {}", result.summary());
    }
}
