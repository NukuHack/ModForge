#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may panic"
)]
//! Fixture tests carried over from the Java test resources: same files,
//! same expectations where the Java behavior was correct.

use modforge_core::cfg::load_config_file;
use modforge_core::image::{import_texture, FormatProfile};
use modforge_core::localization::parse_table;
use modforge_core::services::{
    index_icons_from_pak_mode, load_items, read_items_from_xml, IconLoading,
};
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
    std::fs::copy(
        fixture("item_xml/perk-data.pak"),
        dir.join("animations.pak"),
    )
    .unwrap();
    let items = load_items(&dir);
    assert!(!items.is_empty(), "perk-data.pak should yield items");
    assert!(items.iter().all(|i| i.path.pak() == Some("perk-data.pak")));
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
    assert_eq!(cfg.user_name, "tester");
}

#[test]
fn icon_pak_indexes_dds() {
    let icons = index_icons_from_pak_mode(&fixture("img/test.pak"), IconLoading::All);
    // fixture pak may or may not contain Libs/UI/Textures entries; either
    // way indexing must not panic and paths must be pak-prefixed
    for icon in &icons {
        assert!(
            icon.path
                .pak()
                .is_some_and(|p| modforge_core::util::ends_with_ignore_case(p, ".pak")),
            "{}",
            icon.path
        );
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
    assert!(result.converted_dds().is_some(), "{}", result.summary());
    assert!(result
        .converted_dds()
        .is_some_and(|b| b.starts_with(b"DDS ")));

    let garbage = import_texture("x_dif.png", b"not an image", None);
    assert!(garbage.converted_dds().is_none());
}

#[test]
fn dds_fixtures_decode() {
    for name in ["img/test-dxt1.dds", "img/test-dxt5.dds"] {
        let bytes = std::fs::read(fixture(name)).unwrap();
        let result = import_texture(name, &bytes, None);
        assert!(
            result.converted_dds().is_some(),
            "{name}: {}",
            result.summary()
        );
    }
}

#[test]
fn buff_params_preserve_flags_and_odd_numbers() {
    use modforge_core::model::{Attribute, BuffParam};
    let list =
        BuffParam::parse_list("LimitSprint,strength+5e2,agility+.5, vitality +3 ,junk segment!");
    let ser: Vec<String> = list.iter().map(BuffParam::serialize).collect();
    assert_eq!(ser[0], "LimitSprint");
    assert_eq!(ser[1], "strength+500.0");
    assert_eq!(ser[2], "agility+0.5");
    assert_eq!(ser[3], "vitality+3.0");
    assert_eq!(ser[4], "junk segment!");
    // attribute inference keeps lossy values verbatim
    assert_eq!(Attribute::create("weight", "007").serialize(), "007");
    assert_eq!(Attribute::create("weight", "1e999").serialize(), "1e999");
    assert_eq!(Attribute::create("weight", "+5").serialize(), "+5");
    assert_eq!(
        Attribute::create("weight", "0.000000001").serialize(),
        "0.000000001"
    );
    assert_eq!(
        Attribute::create("id", "44C61B30-0000-4000-8000-000000000000").serialize(),
        "44C61B30-0000-4000-8000-000000000000"
    );
}

#[test]
fn export_ignores_stale_stage_and_foreign_loc_folders() {
    use modforge_core::language::Language;
    use modforge_core::model::ModData;
    use modforge_core::services::export_mod;
    let base = std::env::temp_dir().join(format!("mf-export-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let game = base.join("game");
    let config = base.join("config");
    let stage = game.join("Mods/my_mod/Data/_stage/Stale/Libs/Tables");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join("old.xml"), "<old/>").unwrap();
    let german = game.join("Mods/my_mod/Localization/German_xml");
    std::fs::create_dir_all(&german).unwrap();
    std::fs::write(german.join("keep.txt"), "mine").unwrap();

    let mut m = ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01");
    let mut entries = indexmap::IndexMap::new();
    entries.insert("key1".to_owned(), String::new()); // blanking a string
    m.localizations.insert(Language::ENGLISH, entries);
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();

    assert!(
        !game.join("Mods/my_mod/Data/Stale.pak").exists(),
        "stale stage packed"
    );
    assert!(german.join("keep.txt").exists(), "foreign loc folder eaten");
    assert!(!game
        .join("Mods/my_mod/Localization/German_xml.pak")
        .exists());
    assert!(game
        .join("Mods/my_mod/Localization/English_xml.pak")
        .exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn localization_keeps_empty_values() {
    let xml = b"<Table><Row><Cell>k</Cell><Cell>k</Cell><Cell/></Row></Table>";
    let map = parse_table(xml);
    assert_eq!(map.get("k").map(String::as_str), Some(""));
}

#[test]
fn diff_and_export_parity() {
    use modforge_core::model::ModData;
    use modforge_core::services::{diff_table_rows, export_mod, read_items_from_xml};
    let mut reference = Vec::new();
    read_items_from_xml(
        br#"<database><perks version="1"><perk perk_id="p1" level="2"/><perk perk_id="p2" level="3"/></perks></database>"#,
        "Tables.pak:Libs/Tables/rpg/perk.xml",
        &mut reference,
    );
    let mut modified = Vec::new();
    read_items_from_xml(
        br#"<database><perks version="1"><perk perk_id="p1" level="9"/><perk perk_id="p2" level="3"/><perk perk_id="p3" level="1"/></perks></database>"#,
        "Tables.pak:Libs/Tables/rpg/perk.xml",
        &mut modified,
    );
    let diff = diff_table_rows(&modified, &reference);
    let ids: Vec<&str> = diff.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["p1", "p3"]);

    // export: voiceover ogg + loose data file pack alongside
    let dir = std::env::temp_dir().join(format!("modforge-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let game = dir.join("game");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Localization/Dialog")).unwrap();
    std::fs::write(mod_dir.join("Localization/Dialog/line.ogg"), b"OggSfake").unwrap();
    std::fs::create_dir_all(mod_dir.join("Data/Objects")).unwrap();
    std::fs::write(mod_dir.join("Data/Objects/thing.txt"), b"hello").unwrap();
    let m = ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01");
    export_mod(&m, &game.to_string_lossy(), &dir.join("config")).unwrap();
    assert!(mod_dir.join("Localization/English.pak").exists());
    assert!(mod_dir.join("Data/data.pak").exists());
    let names = modforge_core::pak::entry_names(&mod_dir.join("Localization/English.pak")).unwrap();
    assert_eq!(names, ["Dialog/line.ogg"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cfg_document_edge_cases() {
    use modforge_core::cfg::{cvar_catalog, cvar_info, CfgDocument, CfgLine};
    // empty / comments only / no trailing newline / CRLF-ish
    assert_eq!(CfgDocument::parse("").to_string(), "");
    assert_eq!(CfgDocument::parse("; only\n").to_string(), "; only\n");
    let doc = CfgDocument::parse("a = 1");
    assert_eq!(doc.get("a"), Some("1"));
    assert_eq!(doc.to_string(), "a=1\n");
    // duplicate keys: last assignment wins; set updates the effective line
    let mut doc = CfgDocument::parse("a = 1\nA = 2\n");
    assert_eq!(doc.get("a"), Some("2"));
    doc.set("a", "9", None);
    assert_eq!(doc.to_string(), "a=1\nA=9\n");
    assert_eq!(doc.remove_earlier_duplicates(), 1);
    assert_eq!(doc.to_string(), "A=9\n");
    doc.remove("a");
    assert_eq!(doc.get("a"), None);
    // value containing '=' and ';' in comment
    let doc = CfgDocument::parse("path = C:\\a=b ; note; more\n");
    assert_eq!(doc.get("path"), Some("C:\\a=b"));
    // invalid keys stay raw, preserved verbatim
    let doc = CfgDocument::parse("123 = x\nbad-key = y\n");
    assert!(doc.lines.iter().all(|l| matches!(l, CfgLine::Raw(_))));
    assert_eq!(doc.to_string(), "123 = x\nbad-key = y\n");
    // bundled English catalog sane and covers the modding cvars
    assert!(cvar_info("wh_sys_PreferredDB")
        .is_some_and(|info| info.documented_values.iter().any(|c| c.value == "XML")));
    assert!(cvar_catalog().len() >= 487);
    for info in cvar_catalog() {
        assert!(!info.description.is_empty(), "{}", info.key);
    }
    // save/load round trip
    let dir = std::env::temp_dir().join(format!("modforge-cfgdoc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("sub/user.cfg");
    let mut doc = CfgDocument::parse("; hi\nr_VSync = 1\n");
    doc.set("wh_sys_PreferredDB", "XML", Some("editor tables"));
    doc.save(&path).unwrap();
    assert_eq!(CfgDocument::load(&path), doc);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diff_table_rows_semantics() {
    use modforge_core::services::{diff_table_rows, read_items_from_xml};
    let load = |xml: &[u8]| {
        let mut items = Vec::new();
        read_items_from_xml(xml, "Tables.pak:Libs/Tables/rpg/perk.xml", &mut items);
        items
    };
    let reference =
        load(br#"<database><perks><perk perk_id="p1" level="2" name="A"/></perks></database>"#);
    // identical, attribute order shuffled -> no diff
    let same =
        load(br#"<database><perks><perk name="A" level="2" perk_id="p1"/></perks></database>"#);
    assert!(diff_table_rows(&same, &reference).is_empty());
    // empty modified / empty reference
    assert!(diff_table_rows(&[], &reference).is_empty());
    assert_eq!(diff_table_rows(&same, &[]).len(), 1);
    // changed value -> diff; removed row not expressible -> absent
    let changed =
        load(br#"<database><perks><perk perk_id="p1" level="3" name="A"/></perks></database>"#);
    assert_eq!(diff_table_rows(&changed, &reference).len(), 1);
}

#[test]
fn load_modified_tables_folder() {
    use modforge_core::services::load_modified_tables;
    let dir = std::env::temp_dir().join(format!("modforge-modtables-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("rpg")).unwrap();
    std::fs::write(
        dir.join("rpg/perk.xml"),
        r#"<database><perks><perk perk_id="p1" level="2"/></perks></database>"#,
    )
    .unwrap();
    std::fs::write(dir.join("notes.txt"), "ignore me").unwrap();
    let items = load_modified_tables(&dir);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "p1");
    assert_eq!(items[0].path.inner(), "Libs/Tables/rpg/perk.xml");
    assert!(load_modified_tables(&dir.join("missing")).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_parity_exclusions_and_languages() {
    use modforge_core::model::ModData;
    use modforge_core::pak::entry_names;
    use modforge_core::services::export_mod;
    let dir = std::env::temp_dir().join(format!("modforge-parity2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let game = dir.join("game");
    let mod_dir = game.join("Mods/my_mod");
    // German voiceover + non-ogg ignored
    std::fs::create_dir_all(mod_dir.join("Localization/German/Dialog/sub")).unwrap();
    std::fs::write(
        mod_dir.join("Localization/German/Dialog/sub/a.ogg"),
        b"OggS",
    )
    .unwrap();
    std::fs::write(mod_dir.join("Localization/German/Dialog/readme.txt"), b"x").unwrap();
    // loose data: vanilla-named table XML packs XML-only (a
    // generated 0-byte .tbl shadow crashes startup on 1.5.6);
    // paks + staging excluded, other files in
    std::fs::create_dir_all(mod_dir.join("Data/Libs/Tables/rpg")).unwrap();
    std::fs::write(mod_dir.join("Data/Libs/Tables/rpg/perk.xml"), b"<x/>").unwrap();
    std::fs::create_dir_all(mod_dir.join("Data/_stage")).unwrap();
    std::fs::write(mod_dir.join("Data/_stage/junk.txt"), b"x").unwrap();
    std::fs::create_dir_all(mod_dir.join("Data/Objects")).unwrap();
    std::fs::write(mod_dir.join("Data/Objects/a.dds"), b"DDS ").unwrap();
    std::fs::write(mod_dir.join("Data/existing.pak"), b"PK").unwrap();
    let m = ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01");
    export_mod(&m, &game.to_string_lossy(), &dir.join("config")).unwrap();
    assert_eq!(
        entry_names(&mod_dir.join("Localization/German.pak")).unwrap(),
        ["Dialog/sub/a.ogg"]
    );
    assert_eq!(
        entry_names(&mod_dir.join("Data/data.pak")).unwrap(),
        ["Libs/Tables/rpg/perk.xml", "Objects/a.dds"]
    );
    // packed loose sources are removed; data.pak is the copy now
    assert!(!mod_dir.join("Data/Objects/a.dds").exists());
    assert!(!mod_dir.join("Data/Libs/Tables/rpg/perk.xml").exists());
    // second export carries data.pak (not pruned), stale
    // voiceover pak prunes after its sources are removed
    std::fs::remove_dir_all(mod_dir.join("Localization/German")).unwrap();
    export_mod(&m, &game.to_string_lossy(), &dir.join("config")).unwrap();
    assert!(!mod_dir.join("Localization/German.pak").exists());
    assert_eq!(
        entry_names(&mod_dir.join("Data/data.pak")).unwrap(),
        ["Libs/Tables/rpg/perk.xml", "Objects/a.dds"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stored_media_not_deflated() {
    use modforge_core::pak::{stored_uncompressed, write_pak};
    assert!(stored_uncompressed("Dialog/a.OGG"));
    assert!(stored_uncompressed("video/intro.bk2"));
    assert!(!stored_uncompressed("Libs/Tables/perk.xml"));
    assert!(!stored_uncompressed("tex.dds"));
    let dir = std::env::temp_dir().join(format!("modforge-stored-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pak = dir.join("a.pak");
    write_pak(
        &pak,
        &[
            ("Dialog/a.ogg".into(), vec![0u8; 4096]),
            ("data.xml".into(), vec![0u8; 4096]),
        ],
    )
    .unwrap();
    let file = std::fs::File::open(&pak).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    assert_eq!(
        zip.by_name("Dialog/a.ogg").unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    assert_eq!(
        zip.by_name("data.xml").unwrap().compression(),
        zip::CompressionMethod::Deflated
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn slugify_normalized_name() {
    use modforge_core::mods::{mod_id_valid, slugify};
    assert_eq!(slugify("My Cool Mod!"), "my_cool_mod");
    assert!(mod_id_valid(&slugify("My Cool Mod!")));
    assert_eq!(slugify("  spaces  "), "spaces");
}
