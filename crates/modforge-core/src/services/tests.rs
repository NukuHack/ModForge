//! Tests for `mod` (split out of `mod.rs` for readability).

use super::export::{prune_stale_exported_paks, split_oversize_data_paks};
use super::items::output_file_in;
use super::*;
use crate::language::Language;
use crate::model::{Attribute, ItemEntry, ItemPath, ModData, ModItem};
use crate::pak::read_entries;
use crate::storm::Storm;
use indexmap::IndexMap;
use std::path::Path;
use std::path::PathBuf;

fn my_mod() -> ModData {
    ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01")
}

/// (temp root, created game dir inside it)
fn game_fixture(name: &str) -> (PathBuf, PathBuf) {
    let dir = crate::util::temp_dir(name);
    let game = dir.join("game");
    std::fs::create_dir_all(&game).unwrap();
    (dir, game)
}

#[test]
fn read_items_table_and_storm() {
    let xml = r#"<database><perks version="1">
      <perk perk_id="p1" perk_ui_name="xx_p1" buff_params="strength+5"/>
      <perk perk_id="p2"/>
    </perks><ItemClasses version="8">
      <MiscItem Id="aaaaaaaa-1111-2222-3333-444444444444" Name="apple" Price="10"/>
    </ItemClasses></database>"#;
    let mut items = Vec::new();
    read_items_from_xml(
        xml.as_bytes(),
        "Tables.pak:Libs/Tables/perk.xml",
        &mut items,
    );
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].entry.class, "Perk");
    assert_eq!(
        items[0].attr_string("buff_params").as_deref(),
        Some("strength+5.0")
    );

    let storm = r#"<storm><rules><rule name="r"><selectors><a/></selectors><operations><b/></operations></rule></rules></storm>"#;
    let mut items = Vec::new();
    read_items_from_xml(storm.as_bytes(), "x.pak:storm.xml", &mut items);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].storm().unwrap().rules.len(), 1);
}

#[test]
fn scan_all_paks_recursive_reports_parsed_and_failed() {
    let dir = crate::util::temp_dir("scanpaks");
    let data = dir.join("Data");
    std::fs::create_dir_all(data.join("sub")).unwrap();
    // pak in a subfolder (recursive), mixed content
    crate::pak::write_pak(
        &data.join("sub/mixed.pak"),
        &[
            (
                "Libs/Tables/perk.xml".to_owned(),
                br#"<database><perks><perk perk_id="p1" perk_name="P"/></perks></database>"#
                    .to_vec(),
            ),
            ("Scripts/main.lua".to_owned(), b"print('hi')".to_vec()),
            ("broken.xml".to_owned(), b"<database><unclosed>".to_vec()),
            ("tex/icon.dds".to_owned(), vec![0u8; 16]),
            ("tex/icon.dds.1".to_owned(), vec![0u8; 16]),
            ("tables/items.tbl".to_owned(), vec![0u8; 16]),
            ("notes".to_owned(), b"plain text, no extension".to_vec()),
            ("blob".to_owned(), vec![0u8, 1, 2, 3]),
            (
                "mat/rock.mtl".to_owned(),
                br#"<Material Name="rock"/>"#.to_vec(),
            ),
            ("anim/idle.dba".to_owned(), vec![0u8; 16]),
            ("tex/icon.dds.1a".to_owned(), vec![0u8; 16]),
            (
                "Animations/presets.json".to_owned(),
                br#"{"a": [1, 2,], "b": "x,]",}"#.to_vec(),
            ),
            (
                "Libs/FlowNodes/CameraShake.node".to_owned(),
                br#"<Node name="CameraShake"/>"#.to_vec(),
            ),
        ],
    )
    .unwrap();
    // loose files next to the paks
    std::fs::write(data.join("user.cfg"), "sys_MaxFPS=60\n").unwrap();
    std::fs::write(data.join("pic.png"), [0u8; 8]).unwrap();

    let mut reports = Vec::new();
    let totals = scan_all_paks(&data, &mut |report| reports.push(report.clone()));
    assert_eq!(reports.len(), 2);
    let pak = &reports[0];
    assert_eq!(pak.source, "sub/mixed.pak");
    assert_eq!(pak.parsed, 6, "{pak:?}"); // xml + lua + mtl + json + node + extensionless
    assert_eq!(pak.items, 2); // perk row + material
    assert_eq!(pak.failed.len(), 7, "{pak:?}");
    let failed_names: Vec<&str> = pak.failed.iter().map(|f| f.name.as_str()).collect();
    assert!(failed_names.contains(&"broken.xml"));
    assert!(failed_names.contains(&"tex/icon.dds"));
    assert!(failed_names.contains(&"tex/icon.dds.1"));
    assert!(failed_names.contains(&"tables/items.tbl"));
    assert!(failed_names.contains(&"blob"));
    let loose = &reports[1];
    assert_eq!(loose.source, "(loose files)");
    assert_eq!(loose.parsed, 1);
    assert_eq!(loose.failed.len(), 1);
    assert_eq!(totals.sources, 2);
    assert_eq!(totals.parsed, 7);
    assert_eq!(totals.failed, 8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn storm_filename_untouched_on_write() {
    let (dir, game) = game_fixture("stormname");
    let mut m = my_mod();
    let entry = ItemEntry::by_class("Storm").unwrap();
    let mut item = ModItem::new(entry, "s1", "x.pak:Libs/Storm/my__custom_storm.xml");
    item.body = crate::model::ItemBody::Storm(Storm::default());
    m.items.push(item);
    write_mod_items(&m, &game.to_string_lossy()).unwrap();
    let staged = game.join("Mods/my_mod/Data/_stage/my_mod/Libs/Storm/my__custom_storm.xml");
    assert!(staged.exists(), "{}", staged.display());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn generic_table_rows_round_trip() {
    // rpg/skill.xml is a typed table now; rows keep child
    // elements and write back merged.
    let xml = r#"<database><skills version="1">
      <skill skill_id="alchemy" name="Alchemy"><perk_ref id="p1"/></skill>
      <skill skill_id="combat" name="Combat"/>
    </skills></database>"#;
    let mut items = Vec::new();
    read_items_from_xml(
        xml.as_bytes(),
        "Tables.pak:Libs/Tables/rpg/skill.xml",
        &mut items,
    );
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].entry.class, "Skill");
    assert_eq!(items[0].id, "alchemy");
    assert_eq!(items[0].entry.parent_name, "skills");
    assert!(items[0].attributes().iter().any(|a| a.name == "perk_ref"));
    let (dir, game) = game_fixture("generic");
    let mut m = my_mod();
    m.items = items;
    write_mod_items(&m, &game.to_string_lossy()).unwrap();
    let staged = game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/skill__my_mod.xml");
    let text = std::fs::read_to_string(&staged).unwrap();
    assert!(text.contains("skill_id=\"alchemy\""), "{text}");
    assert!(text.contains("<perk_ref"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn generic_combat_rows_key_by_fragment_guid() {
    // combat_action_attack rows share action_type_id (46
    // rows under id 3 in Fast Combat Anims); the unique
    // row identity is mn_fragment_guid. Keying by
    // action_type_id collapsed distinct rows into one
    // item and merge conflicted the mod against itself.
    let xml = r#"<database><combat_action_attacks version="30">
      <combat_action_attack action_type_id="3" actor_class_hash="20967892" mn_fragment_guid="840a4cef-ab44-727a-03d4-d81a171dca77"/>
      <combat_action_attack action_type_id="3" actor_class_hash="20967892" mn_fragment_guid="8718fdfa-0638-d5ab-8b9e-8963081b24ba"/>
      <combat_action_attack action_type_id="3" actor_class_hash="1578932418" mn_fragment_guid="3ed26197-41eb-41eb-8ddb-97018fce7017"/>
    </combat_action_attacks></database>"#;
    let mut items = Vec::new();
    read_items_from_xml(
        xml.as_bytes(),
        "fast_cmb_anims.pak:Libs/Tables/combat/combat_action_attack.xml",
        &mut items,
    );
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].id, "840a4cef-ab44-727a-03d4-d81a171dca77");
    assert_eq!(items[1].id, "8718fdfa-0638-d5ab-8b9e-8963081b24ba");
    assert_eq!(items[0].entry.id_key, "mn_fragment_guid");
}

#[test]
fn composite_key_join_rows_load_and_merge() {
    // location2perk identity is (location_id, perk_id): rows
    // sharing one half must not dedupe or overwrite each other.
    let xml = r#"<database><location2perks version="1">
      <location2perk location_id="1" perk_id="10"/>
      <location2perk location_id="1" perk_id="11"/>
      <location2perk location_id="2" perk_id="10"/>
    </location2perks></database>"#;
    let mut items = Vec::new();
    read_items_from_xml(
        xml.as_bytes(),
        "Tables.pak:Libs/Tables/rpg/location2perk.xml",
        &mut items,
    );
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].id, "1+10");
    assert_eq!(items[1].id, "1+11");
    let (dir, game) = game_fixture("composite");
    let mut m = my_mod();
    m.items = items;
    write_mod_items(&m, &game.to_string_lossy()).unwrap();
    // writing again replaces by composite key, not appends
    write_mod_items(&m, &game.to_string_lossy()).unwrap();
    let staged =
        game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/location2perk__my_mod.xml");
    let text = std::fs::read_to_string(&staged).unwrap();
    assert_eq!(text.matches("<location2perk ").count(), 3, "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_rows_and_non_tree_children_survive() {
    // Duplicate class+id rows and an unknown child of a
    // flat row: both used to drop on load.
    let xml = r#"<database><perks version="1">
      <perk perk_id="p1" perk_name="One"><future_child x="1">text</future_child></perk>
      <perk perk_id="p1" perk_name="Two"/>
    </perks></database>"#;
    let mut items = Vec::new();
    read_items_from_xml(
        xml.as_bytes(),
        "Tables.pak:Libs/Tables/rpg/perk.xml",
        &mut items,
    );
    assert_eq!(items.len(), 2, "duplicate rows kept");
    let (dir, game) = game_fixture("dup-rows");
    let mut m = my_mod();
    m.items = items;
    write_mod_items(&m, &game.to_string_lossy()).unwrap();
    let main = std::fs::read_to_string(
        game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/perk__my_mod.xml"),
    )
    .unwrap();
    assert!(main.contains("perk_name=\"One\""), "{main}");
    assert!(
        main.contains("<future_child x=\"1\">text</future_child>"),
        "{main}"
    );
    let dup = std::fs::read_to_string(
        game.join("Mods/my_mod/Data/_stage/my_mod_dup2/Libs/Tables/rpg/perk__my_mod.xml"),
    )
    .unwrap();
    assert!(dup.contains("perk_name=\"Two\""), "{dup}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preserved_dup_stems_pad_past_nine_on_write() {
    // Merge output keeping source dup paks verbatim
    // (my_mod_dup2..dup12): staging must pad to dup02..dup12
    // or lexicographic pak order scrambles.
    let (dir, game) = game_fixture("dup-pad");
    let mut m = my_mod();
    for n in 2..=12 {
        let xml = format!(
            r#"<database><perks version="1"><perk perk_id="p1" perk_name="V{n}"/></perks></database>"#
        );
        read_items_from_xml(
            xml.as_bytes(),
            &format!("my_mod_dup{n}.pak:Libs/Tables/rpg/perk__my_mod.xml"),
            &mut m.items,
        );
    }
    assert_eq!(m.items.len(), 11);
    write_mod_items(&m, &game.to_string_lossy()).unwrap();
    let stage = game.join("Mods/my_mod/Data/_stage");
    let mut stems: Vec<String> = std::fs::read_dir(&stage)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    stems.sort();
    let expected: Vec<String> = (2..=12).map(|n| format!("my_mod_dup{n:02}")).collect();
    assert_eq!(stems, expected);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manifest_round_trip() {
    let mut m = ModData::new("my_mod", "My <Mod>", "desc", "me", "1.0", "2026-01-01");
    m.supports_game_versions = vec!["1.0".into(), "1.1".into()];
    m.modifies_level = true;
    let xml = render_manifest(&m);
    let back = parse_manifest(xml.as_bytes()).unwrap();
    assert_eq!(back.id, "my_mod");
    assert_eq!(back.name, "My <Mod>");
    assert!(back.modifies_level);
    assert_eq!(back.supports_game_versions, ["1.0", "1.1"]);
}

#[test]
fn manifest_patch_preserves_unknown_fields() {
    let (dir, game) = game_fixture("manifest-patch");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    let original = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- hand written -->\n<kcd_mod custom=\"kept\">\n  <info>\n    <name>Old</name>\n    <modid>my_mod</modid>\n    <future_field answer=\"42\">keep me</future_field>\n    <version>1.0</version>\n  </info>\n  <supports><version>1.0</version><future_support>x</future_support></supports>\n  <extra_section a=\"1\">text</extra_section>\n</kcd_mod>\n";
    std::fs::write(mod_dir.join("Mod.manifest"), original).unwrap();
    let mut m = load_mod_manifest(&mod_dir);
    assert_eq!(m.name, "Old");
    // Unedited save: byte-identical (comments too), and
    // the existing file casing is kept.
    assert!(write_manifest(game.to_str().unwrap(), &m)
        .unwrap()
        .is_empty());
    assert_eq!(
        std::fs::read_to_string(mod_dir.join("Mod.manifest")).unwrap(),
        original
    );
    #[cfg(target_os = "linux")]
    assert!(!mod_dir.join("mod.manifest").exists());
    // Edited save: known fields patched, unknown kept.
    m.name = "New".into();
    m.supports_game_versions = vec!["1.1".into(), "1.2".into()];
    // Stage 4: the edited save patches the original
    // document — comment and formatting survive, so
    // preview and save warn about nothing.
    let preview = manifest_lossy_warnings(game.to_str().unwrap(), &m);
    assert!(preview.is_empty(), "{preview:?}");
    assert_eq!(write_manifest(game.to_str().unwrap(), &m).unwrap(), preview);
    let text = std::fs::read_to_string(mod_dir.join("Mod.manifest")).unwrap();
    for kept in [
        "<!-- hand written -->",
        "custom=\"kept\"",
        "<future_field answer=\"42\">keep me</future_field>",
        "<future_support>x</future_support>",
        "<extra_section a=\"1\">text</extra_section>",
        "<name>New</name>",
        "<version>1.1</version>",
        "<version>1.2</version>",
    ] {
        assert!(text.contains(kept), "{kept} in {text}");
    }
    let back = load_mod_manifest(&mod_dir);
    assert_eq!(back.name, "New");
    assert_eq!(back.supports_game_versions, ["1.1", "1.2"]);
    // Unparseable manifest is refused, not overwritten.
    std::fs::write(mod_dir.join("Mod.manifest"), "not xml at all").unwrap();
    write_manifest(game.to_str().unwrap(), &m).unwrap_err();
    assert_eq!(
        std::fs::read_to_string(mod_dir.join("Mod.manifest")).unwrap(),
        "not xml at all"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manifest_text_edit_unknowns_survive_form_save() {
    let (dir, game) = game_fixture("manifest-text-edit");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    let original = "<kcd_mod custom=\"kept\">\n  <info>\n    <name>Old</name>\n    <modid>my_mod</modid>\n    <future_field answer=\"42\">keep me</future_field>\n    <version>1.0</version>\n  </info>\n  <supports><version>1.0</version><future_support>x</future_support></supports>\n  <extra_section a=\"1\">text</extra_section>\n</kcd_mod>\n";
    std::fs::write(mod_dir.join("mod.manifest"), original).unwrap();
    let m = load_mod_manifest(&mod_dir);
    // The text-mode seed shows the unknowns, not just
    // the form fields, and parses back warning-free.
    let seed = render_manifest(&m);
    for shown in ["custom=\"kept\"", "future_field", "extra_section"] {
        assert!(seed.contains(shown), "{shown} in seed {seed}");
    }
    let round_trip = manifest_from_xml_text(&seed).unwrap();
    assert!(round_trip.warnings.is_empty(), "{:?}", round_trip.warnings);
    assert_eq!(round_trip.mod_data.name, m.name);
    assert!(manifest_unknowns_equal(
        m.manifest_tree.as_ref(),
        round_trip.mod_data.manifest_tree.as_ref()
    ));
    // Text edit: change a known field and an unknown,
    // add a new unknown element/attr, delete another
    // unknown. Then a form edit on top, then save.
    let edited = seed
        .replace("<name>Old</name>", "<name lang=\"en\">Text Name</name>")
        .replace("answer=\"42\">keep me", "answer=\"43\">changed")
        .replace(
            "</kcd_mod>",
            "  <brand_new flag=\"yes\">added in text</brand_new>\n</kcd_mod>",
        )
        .replace("  <extra_section a=\"1\">text</extra_section>\n", "");
    assert_ne!(edited, seed);
    let parsed = manifest_from_xml_text(&edited).unwrap();
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let mut model = parsed.mod_data;
    assert_eq!(model.name, "Text Name");
    model.name = "Form Name".into();
    write_manifest(game.to_str().unwrap(), &model).unwrap();
    let text = std::fs::read_to_string(mod_dir.join("mod.manifest")).unwrap();
    for kept in [
        "custom=\"kept\"",
        "<future_field answer=\"43\">changed</future_field>",
        "<future_support>x</future_support>",
        "<brand_new flag=\"yes\">added in text</brand_new>",
        // Unknown attr on a known element survives too.
        "<name lang=\"en\">Form Name</name>",
    ] {
        assert!(text.contains(kept), "{kept} in {text}");
    }
    assert!(
        !text.contains("extra_section"),
        "deleted unknown stays deleted: {text}"
    );
    // Unknown-only edit (fields already match disk)
    // still writes instead of leaving the file alone.
    let reloaded = load_mod_manifest(&mod_dir);
    let seed = render_manifest(&reloaded);
    let edited = seed.replace("</kcd_mod>", "  <only_unknown>u</only_unknown>\n</kcd_mod>");
    let model = manifest_from_xml_text(&edited).unwrap().mod_data;
    write_manifest(game.to_str().unwrap(), &model).unwrap();
    let text = std::fs::read_to_string(mod_dir.join("mod.manifest")).unwrap();
    assert!(text.contains("<only_unknown>u</only_unknown>"), "{text}");
    // A model that never parsed a manifest (no carried
    // tree) still patches the disk tree instead of
    // dropping its unknowns, and leaves a matching
    // manifest byte-identical.
    let mut programmatic = ModData::new("my_mod", "Form Name", "", "", "1.0", "");
    programmatic.supports_game_versions = vec!["1.0".into()];
    let before = std::fs::read_to_string(mod_dir.join("mod.manifest")).unwrap();
    write_manifest(game.to_str().unwrap(), &programmatic).unwrap();
    assert_eq!(
        std::fs::read_to_string(mod_dir.join("mod.manifest")).unwrap(),
        before,
        "matching fields + no carried tree = byte-identical"
    );
    programmatic.name = "Programmatic".into();
    write_manifest(game.to_str().unwrap(), &programmatic).unwrap();
    let text = std::fs::read_to_string(mod_dir.join("mod.manifest")).unwrap();
    assert!(text.contains("<only_unknown>u</only_unknown>"), "{text}");
    assert!(
        text.contains("<name lang=\"en\">Programmatic</name>"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manifest_from_xml_text_errors_and_warnings() {
    // Invalid XML: line/column error, like the other
    // text editors.
    let err = manifest_from_xml_text("<kcd_mod>\n  <info>\n</kcd_mod>").unwrap_err();
    assert!(err.contains("line"), "{err}");
    // Wrong root is named, not silently accepted.
    let err = manifest_from_xml_text("<mod><info/></mod>").unwrap_err();
    assert!(err.contains("expected root element <kcd_mod>"), "{err}");
    // Lossy shapes warn; unknowns do not.
    let parsed = manifest_from_xml_text(
        "<!-- note --><kcd_mod><info><name>A</name><name>B</name><modid>m</modid>\
         <modifies_level>yes</modifies_level><future>x</future></info>\
         <supports><version>1.0</version><version>1.1</version></supports></kcd_mod>",
    )
    .unwrap();
    assert_eq!(parsed.mod_data.name, "A");
    assert!(!parsed.mod_data.modifies_level);
    assert_eq!(parsed.mod_data.supports_game_versions, ["1.0", "1.1"]);
    // The comment rides the trivia backing now; the
    // semantic drops still warn.
    assert!(
        !parsed.warnings.iter().any(|w| w.contains("comment")),
        "comment preserved by trivia: {:?}",
        parsed.warnings
    );
    for warned in ["2 <name>", "modifies_level"] {
        assert!(
            parsed.warnings.iter().any(|w| w.contains(warned)),
            "{warned} in {:?}",
            parsed.warnings
        );
    }
    assert!(
        !parsed.warnings.iter().any(|w| w.contains("future")),
        "unknowns are carried, not warned: {:?}",
        parsed.warnings
    );
    // Attrs on a supported-version element survive
    // while that version stays (the element is reused);
    // they warn only when patching would drop them.
    let parsed = manifest_from_xml_text(
        "<kcd_mod><info><modid>m</modid></info>\
         <supports><version channel=\"beta\">1.0</version></supports></kcd_mod>",
    )
    .unwrap();
    assert!(
        !parsed
            .warnings
            .iter()
            .any(|w| w.contains("<version>/<kcd_version>")),
        "reused version element keeps attrs: {:?}",
        parsed.warnings
    );
    assert!(render_manifest(&parsed.mod_data).contains("channel=\"beta\""));
    // Unknowns equality ignores known-field copies and
    // treats no-tree as the canonical manifest.
    let canonical = manifest_from_xml_text(&render_manifest(&my_mod()))
        .unwrap()
        .mod_data;
    assert!(manifest_unknowns_equal(
        None,
        canonical.manifest_tree.as_ref()
    ));
    let with_unknown =
        manifest_from_xml_text("<kcd_mod><info><modid>my_mod</modid></info><extra/></kcd_mod>")
            .unwrap()
            .mod_data;
    assert!(!manifest_unknowns_equal(
        None,
        with_unknown.manifest_tree.as_ref()
    ));
    let renamed = manifest_from_xml_text(
        "<kcd_mod><info><name>Other</name><modid>my_mod</modid></info><extra/></kcd_mod>",
    )
    .unwrap()
    .mod_data;
    assert!(
        manifest_unknowns_equal(
            with_unknown.manifest_tree.as_ref(),
            renamed.manifest_tree.as_ref()
        ),
        "known-field text is not unknown content"
    );
}

#[test]
fn manifest_unknowns_equal_matches_strip_clone_oracle() {
    // The borrowed compare must reproduce the old
    // clone-and-normalize reduction exactly, over every
    // pairing of these shapes (known/info/supports/plain,
    // attrs, whitespace and real text, nesting, None).
    fn oracle(a: Option<&crate::xml::XmlNode>, b: Option<&crate::xml::XmlNode>) -> bool {
        const KNOWN: [&str; 8] = [
            "name",
            "description",
            "author",
            "version",
            "created_on",
            "modid",
            "modifies_level",
            "kcd_version",
        ];
        fn normalize(node: &mut crate::xml::XmlNode) {
            for child in &mut node.children {
                normalize(child);
            }
            if KNOWN.contains(&node.tag.as_str()) || node.text.trim().is_empty() {
                node.text.clear();
            }
            node.children.retain(|c| {
                !((KNOWN.contains(&c.tag.as_str()) || c.tag == "info" || c.tag == "supports")
                    && c.attrs.is_empty()
                    && c.children.is_empty()
                    && c.text.is_empty())
            });
        }
        fn reduced(tree: Option<&crate::xml::XmlNode>) -> crate::xml::XmlNode {
            let mut root = tree.cloned().unwrap_or_else(|| {
                let mut root = crate::xml::XmlNode::new("kcd_mod");
                root.attrs.push((
                    "xmlns:xsd".into(),
                    "http://www.w3.org/2001/XMLSchema".into(),
                ));
                root.attrs.push((
                    "xmlns:xsi".into(),
                    "http://www.w3.org/2001/XMLSchema-instance".into(),
                ));
                root
            });
            normalize(&mut root);
            root
        }
        a == b || reduced(a) == reduced(b)
    }
    let shapes = [
        "<kcd_mod/>",
        "<kcd_mod><info><name>A</name></info></kcd_mod>",
        "<kcd_mod><info><name>B</name><modid>m</modid></info></kcd_mod>",
        "<kcd_mod><info><name lang=\"en\">A</name></info></kcd_mod>",
        "<kcd_mod><info><name lang=\"de\">A</name></info></kcd_mod>",
        "<kcd_mod><info>text</info></kcd_mod>",
        "<kcd_mod><info> </info></kcd_mod>",
        "<kcd_mod><supports><version>1.0</version></supports></kcd_mod>",
        "<kcd_mod><supports><version>2.0</version><extra/></supports></kcd_mod>",
        "<kcd_mod><extra/></kcd_mod>",
        "<kcd_mod><extra a=\"1\">x</extra></kcd_mod>",
        "<kcd_mod><extra a=\"1\">y</extra></kcd_mod>",
        "<kcd_mod><extra> </extra></kcd_mod>",
        "<kcd_mod><extra><name>A</name></extra></kcd_mod>",
        "<kcd_mod><extra><name a=\"1\">A</name></extra></kcd_mod>",
        "<kcd_mod><info><info><name>A</name></info></info></kcd_mod>",
        "<kcd_mod><info><extra/></info><name>A</name></kcd_mod>",
        "<kcd_mod custom=\"1\"><info/></kcd_mod>",
        "<kcd_mod xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"/>",
        "<kcd_mod>hello<extra/></kcd_mod>",
        "<kcd_mod> <extra/></kcd_mod>",
        "<other><info/></other>",
    ];
    let trees: Vec<Option<crate::xml::XmlNode>> = std::iter::once(None)
        .chain(
            shapes
                .iter()
                .map(|shape| Some(crate::xml::parse_str(shape).unwrap())),
        )
        .collect();
    for a in &trees {
        for b in &trees {
            assert_eq!(
                manifest_unknowns_equal(a.as_ref(), b.as_ref()),
                oracle(a.as_ref(), b.as_ref()),
                "{a:?} vs {b:?}"
            );
        }
    }
}

#[test]
fn corrupt_manifest_load_warns_instead_of_silent_defaults() {
    let (dir, game) = game_fixture("manifest-corrupt");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    // Missing manifest: plain folder mod, no warning.
    let m = load_mod_manifest(&mod_dir);
    assert_eq!(m.id, "my_mod");
    assert!(m.load_warnings.is_empty(), "{:?}", m.load_warnings);
    // Unparseable: folder-name defaults, but surfaced.
    std::fs::write(mod_dir.join("mod.manifest"), "not xml at all").unwrap();
    let m = load_mod_manifest(&mod_dir);
    assert_eq!(m.id, "my_mod");
    assert_eq!(m.load_warnings.len(), 1, "{:?}", m.load_warnings);
    assert!(
        m.load_warnings[0].contains("does not parse")
            && m.load_warnings[0].contains("mod.manifest"),
        "{}",
        m.load_warnings[0]
    );
    // Empty: same, named as empty.
    std::fs::write(mod_dir.join("mod.manifest"), "  \n").unwrap();
    let m = load_mod_manifest(&mod_dir);
    assert!(
        m.load_warnings[0].contains("is empty"),
        "{:?}",
        m.load_warnings
    );
    // Blank/invalid modid: parsed fields survive, only the
    // id falls back to the folder name, with a warning.
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>Kept Name</name><modid>../evil</modid><version>2.0</version></info></kcd_mod>",
    )
    .unwrap();
    let m = load_mod_manifest(&mod_dir);
    assert_eq!(m.id, "my_mod");
    assert_eq!(m.name, "Kept Name");
    assert_eq!(m.mod_version, "2.0");
    assert!(
        m.load_warnings[0].contains("invalid modid"),
        "{:?}",
        m.load_warnings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn output_paths() {
    let p = output_file_in(
        Path::new("/game/Mods/my_mod"),
        &ItemPath::parse("Weapons.pak:libs/tables/item.xml"),
        "my_mod",
    );
    assert!(
        p.ends_with("Mods/my_mod/Data/_stage/my_mod/Libs/Tables/item.xml"),
        "{}",
        p.display()
    );
    let p = output_file_in(
        Path::new("/game/Mods/my_mod"),
        &ItemPath::parse(""),
        "my_mod",
    );
    assert!(p.ends_with("_stage/my_mod/apple.txt"), "{}", p.display());
}

#[test]
fn output_file_cannot_escape_stage() {
    let p = output_file_in(
        Path::new("/game/Mods/my_mod"),
        &ItemPath::parse("x.pak:Libs/UI/Textures/../../../../pwn.dds"),
        "my_mod",
    );
    assert!(p.ends_with("_stage/my_mod/apple.txt"), "{}", p.display());
    let p = output_file_in(
        Path::new("/game/Mods/my_mod"),
        &ItemPath::parse("x.pak:/etc/passwd"),
        "my_mod",
    );
    assert!(p.to_string_lossy().contains("_stage"), "{}", p.display());
}

#[test]
fn export_end_to_end() {
    let (dir, game) = game_fixture("export");
    let config = dir.join("config");
    std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
    let mut m = my_mod();
    let entry = ItemEntry::by_class("MiscItem").unwrap();
    let mut item = ModItem::new(
        entry,
        "aaaaaaaa-1111-2222-3333-444444444444",
        "Tables.pak:Libs/Tables/item/item.xml",
    );
    item.attributes_mut().unwrap().push(Attribute::string(
        "Id",
        "aaaaaaaa-1111-2222-3333-444444444444",
    ));
    item.attributes_mut()
        .unwrap()
        .push(Attribute::string("Name", "my_apple"));
    m.items.push(item);
    let mut lang = IndexMap::new();
    lang.insert("xx_my_apple".to_owned(), "My Apple".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    write_manifest(game.to_str().unwrap(), &m).unwrap();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let pak = game.join("Mods/my_mod/Data/Tables.pak");
    assert!(pak.exists(), "pak missing");
    let entries = read_entries(&pak).unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.name == "Libs/Tables/item/item__my_mod.xml"),
        "{:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    let loc_pak = game.join("Mods/my_mod/Localization/English_xml.pak");
    assert!(loc_pak.exists());
    // reload the mod from disk
    let loaded = load_mod(&game.join("Mods/my_mod"));
    assert_eq!(loaded.items.len(), 1);
    assert_eq!(
        loaded.localizations[&Language::ENGLISH]["xx_my_apple"],
        "My Apple"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn full_export_fixture(name: &str) -> (PathBuf, PathBuf, PathBuf, ModData) {
    let (dir, game) = game_fixture(name);
    let config = dir.join("config");
    std::fs::create_dir_all(game.join("Mods/my_mod/Data/Scripts")).unwrap();
    std::fs::write(
        game.join("Mods/my_mod/Data/Scripts/extra.lua"),
        "print(1)\n",
    )
    .unwrap();
    let mut m = my_mod();
    m.items.push(perk_item("p1", "Tables.pak"));
    let mut lang = IndexMap::new();
    lang.insert("xx_p1".to_owned(), "Perk One".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    (dir, game, config, m)
}

fn tree_bytes(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    files
        .iter()
        .map(|f| {
            (
                f.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                std::fs::read(f).unwrap(),
            )
        })
        .collect()
}

#[test]
fn export_full_matches_manual_gui_sequence() {
    // The old GUI sequence (manifest, mod.cfg, packing) and
    // export_mod_full must produce the identical folder:
    // headless export builds on the latter.
    let (dir_a, game_a, config_a, mut m_a) = full_export_fixture("export-full-a");
    let (dir_b, game_b, config_b, m_b) = full_export_fixture("export-full-b");
    let done = export_mod_full(
        &mut m_a,
        game_a.to_str().unwrap(),
        &config_a,
        ExportOptions::default(),
        None,
    )
    .unwrap();
    write_manifest(game_b.to_str().unwrap(), &m_b).unwrap();
    crate::cfg::save_mod_config(&game_b.join("Mods/my_mod"), &m_b.id, &m_b.config).unwrap();
    export_mod(&m_b, game_b.to_str().unwrap(), &config_b).unwrap();
    assert_eq!(done.bumped_version, None, "first export never bumps");
    assert_eq!(
        tree_bytes(&game_a.join("Mods/my_mod")),
        tree_bytes(&game_b.join("Mods/my_mod"))
    );
    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn export_full_version_bump_semantics() {
    let (dir, game, config, mut m) = full_export_fixture("export-full-bump");
    let game_dir = game.to_str().unwrap();
    let first = export_mod_full(&mut m, game_dir, &config, ExportOptions::default(), None).unwrap();
    assert_eq!(first.bumped_version, None);
    assert_eq!(m.mod_version, "1.0");
    // Unchanged re-export: same fingerprint, no bump.
    let again = export_mod_full(&mut m, game_dir, &config, ExportOptions::default(), None).unwrap();
    assert_eq!(again.bumped_version, None, "unchanged paks must not bump");
    assert_eq!(m.mod_version, "1.0");
    // Changed content: bump exactly once, manifest follows.
    m.items.push(perk_item("p2", "Tables.pak"));
    let changed =
        export_mod_full(&mut m, game_dir, &config, ExportOptions::default(), None).unwrap();
    assert_eq!(changed.bumped_version.as_deref(), Some("1.1"));
    assert_eq!(m.mod_version, "1.1");
    let manifest = std::fs::read_to_string(game.join("Mods/my_mod/mod.manifest")).unwrap();
    assert!(manifest.contains("1.1"), "{manifest}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_full_manifest_refusal_aborts_before_packing() {
    let (dir, game, config, mut m) = full_export_fixture("export-full-abort");
    std::fs::write(game.join("Mods/my_mod/mod.manifest"), "<not xml").unwrap();
    let err = export_mod_full(
        &mut m,
        game.to_str().unwrap(),
        &config,
        ExportOptions::default(),
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("manifest not written"), "{err}");
    assert!(
        !game.join("Mods/my_mod/Data/Tables.pak").exists(),
        "nothing packed after a manifest refusal"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_full_merge_prefiles_and_post_merge_check() {
    let (dir, game, config, mut m) = full_export_fixture("export-full-merge");
    let copies = vec![crate::mod_merge::LooseCopy {
        dest: PathBuf::from("Data/Scripts/merged.lua"),
        kind: crate::mod_merge::LooseCopyKind::Generated(b"print(2)\n".to_vec()),
        pack_into: None,
    }];
    let done = export_mod_full(
        &mut m,
        game.to_str().unwrap(),
        &config,
        ExportOptions::default(),
        Some(MergePrefiles {
            copies: &copies,
            provenance: "merged from a, b\n",
        }),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(game.join("Mods/my_mod/merge-provenance.txt")).unwrap(),
        "merged from a, b\n"
    );
    assert!(
        done.outcome
            .warnings
            .iter()
            .any(|w| w.starts_with("Post-merge check:")),
        "{:?}",
        done.outcome.warnings
    );
    // The merged loose script packed into data.pak.
    let entries = read_entries(&game.join("Mods/my_mod/Data/data.pak")).unwrap();
    assert!(
        entries.iter().any(|e| e.name == "Scripts/merged.lua"),
        "{:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A merged mod as `build` hands it over: model + loose
/// copies, no source folder, nothing in the game yet.
fn merged_fixture() -> (ModData, Vec<crate::mod_merge::LooseCopy>) {
    let mut m = my_mod();
    m.items.push(perk_item("p1", "Tables.pak"));
    let mut lang = IndexMap::new();
    lang.insert("xx_p1".to_owned(), "Perk One".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    let copies = vec![crate::mod_merge::LooseCopy {
        dest: PathBuf::from("Data/Scripts/Mods/my_mod.lua"),
        kind: crate::mod_merge::LooseCopyKind::Generated(b"print(2)\n".to_vec()),
        pack_into: None,
    }];
    (m, copies)
}

#[test]
fn export_merged_to_folder_bundles_outside_the_game() {
    let (dir, game) = game_fixture("merge-output-folder");
    let config = dir.join("config");
    let root = dir.join("bundles");
    let (m, copies) = merged_fixture();
    let exported = export_merged_to_folder(
        &m,
        game.to_str().unwrap(),
        &config,
        &root,
        MergePrefiles {
            copies: &copies,
            provenance: "merged from a, b\n",
        },
        ExportOptions::default(),
    )
    .unwrap();
    assert_eq!(exported.dest, root.join("my_mod"));
    assert!(
        !game.join("Mods/my_mod").exists(),
        "nothing installed into the game"
    );
    assert_eq!(
        std::fs::read_to_string(exported.dest.join("merge-provenance.txt")).unwrap(),
        "merged from a, b\n"
    );
    assert!(
        exported
            .outcome
            .outcome
            .warnings
            .iter()
            .any(|w| w.starts_with("Post-merge check:")),
        "{:?}",
        exported.outcome.outcome.warnings
    );
    // The bundle reopens as a mod: manifest identity and
    // packed loose script both there.
    let reopened = load_mod_metadata(&exported.dest);
    assert_eq!(reopened.id, "my_mod");
    let entries = read_entries(&exported.dest.join("Data/data.pak")).unwrap();
    assert!(
        entries.iter().any(|e| e.name == "Scripts/Mods/my_mod.lua"),
        "{:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    let report = crate::validate::validate_mod_folder(&exported.dest).unwrap();
    assert_eq!(report.mod_id.as_deref(), Some("my_mod"));
    assert_eq!(report.counts().0, 0, "{:?}", report.findings);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_merged_to_folder_refuses_unsafe_destinations() {
    let (dir, game) = game_fixture("merge-output-refuse");
    let config = dir.join("config");
    let (m, copies) = merged_fixture();
    let prefiles = MergePrefiles {
        copies: &copies,
        provenance: "merged\n",
    };
    // Non-empty destination: refused, content untouched.
    let root = dir.join("bundles");
    std::fs::create_dir_all(root.join("my_mod")).unwrap();
    std::fs::write(root.join("my_mod/keep.txt"), "keep\n").unwrap();
    let err = export_merged_to_folder(
        &m,
        game.to_str().unwrap(),
        &config,
        &root,
        prefiles,
        ExportOptions::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("not empty"), "{err}");
    assert_eq!(
        std::fs::read_to_string(root.join("my_mod/keep.txt")).unwrap(),
        "keep\n"
    );
    assert!(!root.join("my_mod/mod.manifest").exists());
    // Inside the game folder is an install, not a bundle.
    let err = merge_output_dest(game.to_str().unwrap(), &game.join("Mods"), "my_mod")
        .unwrap_err()
        .to_string();
    assert!(err.contains("inside the game folder"), "{err}");
    // The modid names the folder, so a path-shaped id refuses.
    let err = merge_output_dest(game.to_str().unwrap(), &root, "../evil")
        .unwrap_err()
        .to_string();
    assert!(err.contains("not a valid mod id"), "{err}");
    assert!(!dir.join("evil").exists());
    // An existing *empty* destination folder is fine.
    let empty_root = dir.join("empty");
    std::fs::create_dir_all(empty_root.join("my_mod")).unwrap();
    let exported = export_merged_to_folder(
        &m,
        game.to_str().unwrap(),
        &config,
        &empty_root,
        prefiles,
        ExportOptions::default(),
    )
    .unwrap();
    assert!(exported.dest.join("mod.manifest").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_merged_output_checks_without_installing() {
    let (dir, game) = game_fixture("merge-validate");
    let config = dir.join("config");
    let (m, _copies) = merged_fixture();
    // A script under Scripts/Mods/ with no <modid>.lua
    // entry point: the checker warning must surface
    // before any export writes the merged mod anywhere.
    let copies = vec![crate::mod_merge::LooseCopy {
        dest: PathBuf::from("Data/Scripts/Mods/other.lua"),
        kind: crate::mod_merge::LooseCopyKind::Generated(b"print(3)\n".to_vec()),
        pack_into: None,
    }];
    let report = validate_merged_output(
        &m,
        game.to_str().unwrap(),
        &config,
        MergePrefiles {
            copies: &copies,
            provenance: "merged\n",
        },
        ExportOptions::default(),
    )
    .unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == crate::validate::FindingKind::MissingLuaEntryPoint),
        "{:?}",
        report.findings
    );
    assert!(!game.join("Mods/my_mod").exists(), "nothing installed");
    let scratch = config.join("merge-validate");
    assert!(
        !scratch.exists() || std::fs::read_dir(&scratch).is_ok_and(|mut e| e.next().is_none()),
        "scratch export cleaned up"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_warns_lossy_shapes_in_regenerated_entries_once() {
    let (dir, game) = game_fixture("export-lossy");
    let config = dir.join("config");
    let data = game.join("Mods/my_mod/Data");
    let local = game.join("Mods/my_mod/Localization");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&local).unwrap();
    // Foreign/hand-written entries export regenerates:
    // comments + CRLF must be named, in the preview plan
    // and the outcome. Carried entries keep theirs.
    crate::pak::write_pak(
        &data.join("Tables.pak"),
        &[
            (
                "Libs/Tables/item/item__my_mod.xml".to_owned(),
                b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!-- hand tuned -->\r\n<database><ItemClasses><MiscItem Id=\"aaaaaaaa-1111-2222-3333-444444444444\" Name=\"my_apple\"/></ItemClasses></database>\r\n".to_vec(),
            ),
            (
                "Scripts/notes.xml".to_owned(),
                b"<!-- carried verbatim --><notes/>".to_vec(),
            ),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &local.join("English_xml.pak"),
        &[
            (
                "text__my_mod.xml".to_owned(),
                b"<!-- translator note --><Table><Row><Cell>xx_my_apple</Cell><Cell>Old</Cell></Row></Table>".to_vec(),
            ),
            ("keep.xml".to_owned(), b"<!-- carried --><keep/>".to_vec()),
        ],
    )
    .unwrap();
    let mut m = my_mod();
    let entry = ItemEntry::by_class("MiscItem").unwrap();
    let mut item = ModItem::new(
        entry,
        "aaaaaaaa-1111-2222-3333-444444444444",
        "Tables.pak:Libs/Tables/item/item.xml",
    );
    item.attributes_mut()
        .unwrap()
        .push(Attribute::string("Name", "my_apple"));
    m.items.push(item);
    let mut lang = IndexMap::new();
    lang.insert("xx_my_apple".to_owned(), "My Apple".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert_eq!(plan.lossy_warnings.len(), 2, "{:?}", plan.lossy_warnings);
    assert!(
        plan.lossy_warnings[0].starts_with("English_xml.pak:text__my_mod.xml"),
        "{:?}",
        plan.lossy_warnings
    );
    assert!(
        plan.lossy_warnings[1].starts_with("Tables.pak:Libs/Tables/item/item__my_mod.xml")
            && plan.lossy_warnings[1].contains("1 XML comment(s) dropped")
            && plan.lossy_warnings[1].contains("CRLF"),
        "{:?}",
        plan.lossy_warnings
    );
    let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert_eq!(outcome.lossy_warnings, plan.lossy_warnings);
    // ModForge's own canonical output warns never again.
    let again = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        again.lossy_warnings.is_empty(),
        "{:?}",
        again.lossy_warnings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn perk_item(id: &str, pak: &str) -> ModItem {
    let entry = ItemEntry::by_class("Perk").unwrap();
    let mut item = ModItem::new(entry, id, format!("{pak}:Libs/Tables/perk.xml"));
    item.attributes_mut()
        .unwrap()
        .push(Attribute::string("perk_id", id));
    item
}

#[test]
fn export_staged_stem_case_collision_refused() {
    // Mod id `tables`: vanilla-origin rows stage into
    // Tables.pak while source-mod rows consolidate into
    // tables.pak — one destination on Windows/macOS.
    let (dir, game) = game_fixture("export-stem-collision");
    let config = dir.join("config");
    std::fs::create_dir_all(game.join("Mods/tables")).unwrap();
    let mut m = ModData::new("tables", "Tables", "", "me", "1.0", "2026-01-01");
    m.items.push(perk_item("p1", "Tables.pak"));
    m.items.push(perk_item("p2", "some_mod.pak"));
    let err = export_mod(&m, game.to_str().unwrap(), &config)
        .unwrap_err()
        .to_string();
    assert!(err.contains("collision"), "{err}");
    assert!(
        !game.join("Mods/tables/Data").exists(),
        "no pak/staging written on collision"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_staged_data_and_loose_merge_or_collide() {
    let (dir, game) = game_fixture("export-data-merge");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data/Scripts")).unwrap();
    std::fs::write(mod_dir.join("Data/Scripts/extra.lua"), "print(1)").unwrap();
    let mut m = my_mod();
    // Origin stem `data`: staged into data.pak, merging
    // deliberately with the loose script.
    m.items.push(perk_item("p1", "data.pak"));
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let entries = read_entries(&mod_dir.join("Data/data.pak")).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"Scripts/extra.lua"), "{names:?}");
    assert!(
        names.iter().any(|n| n.ends_with("perk__my_mod.xml")),
        "{names:?}"
    );
    // A loose file claiming the staged entry's inner path
    // with different content must error, not overwrite,
    // and the existing pak + loose file stay untouched.
    let loose = mod_dir.join("Data/Libs/Tables/perk__my_mod.xml");
    std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
    std::fs::write(&loose, "<database/>").unwrap();
    let before = std::fs::read(mod_dir.join("Data/data.pak")).unwrap();
    let err = export_mod(&m, game.to_str().unwrap(), &config)
        .unwrap_err()
        .to_string();
    assert!(err.contains("collision"), "{err}");
    assert_eq!(
        std::fs::read(mod_dir.join("Data/data.pak")).unwrap(),
        before
    );
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "<database/>");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_voiceover_bare_and_english_merge_or_collide() {
    let (dir, game) = game_fixture("export-voice-merge");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Localization/Dialog")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Localization/English/Dialog")).unwrap();
    std::fs::write(mod_dir.join("Localization/Dialog/a.ogg"), "aaa").unwrap();
    std::fs::write(mod_dir.join("Localization/English/Dialog/b.ogg"), "bbb").unwrap();
    let m = my_mod();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let entries = read_entries(&mod_dir.join("Localization/English.pak")).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"Dialog/a.ogg"), "{names:?}");
    assert!(names.contains(&"Dialog/b.ogg"), "{names:?}");
    // Same Dialog entry from both folders, different
    // content: error before packing, pak untouched.
    std::fs::write(mod_dir.join("Localization/English/Dialog/a.ogg"), "other").unwrap();
    let before = std::fs::read(mod_dir.join("Localization/English.pak")).unwrap();
    let err = export_mod(&m, game.to_str().unwrap(), &config)
        .unwrap_err()
        .to_string();
    assert!(err.contains("collision"), "{err}");
    assert_eq!(
        std::fs::read(mod_dir.join("Localization/English.pak")).unwrap(),
        before
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_refuses_incomplete_load_unless_confirmed() {
    let (dir, game) = game_fixture("export-incomplete");
    let config = dir.join("config");
    std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
    let mut m = my_mod();
    m.items.push(perk_item("p1", "Tables.pak"));
    m.skipped_pak_entries = 2;
    let err = export_mod(&m, game.to_str().unwrap(), &config)
        .unwrap_err()
        .to_string();
    assert!(err.contains("incomplete load"), "{err}");
    assert!(
        !game.join("Mods/my_mod/Data/Tables.pak").exists(),
        "refused export writes nothing"
    );
    export_mod_with_options(
        &m,
        game.to_str().unwrap(),
        &config,
        ExportOptions {
            allow_incomplete_load: true,
            single_data_pak: false,
            pak_split_limit: None,
            loose_overrides_last: false,
        },
    )
    .unwrap();
    assert!(game.join("Mods/my_mod/Data/Tables.pak").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn starting_inventory_only_export_packs_and_survives_reexport() {
    // No items at all, only the starting-inventory
    // sidecar: export must still pack the preset table
    // (was a silent no-op that pruned the old pak).
    let (dir, game) = game_fixture("export-starting-inventory");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    crate::mods::starting_inventory_write(&mod_dir, &["apple".into()]).unwrap();
    let m = my_mod();
    assert!(m.items.is_empty());
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let pak = mod_dir.join("Data/my_mod.pak");
    assert!(pak.exists(), "inventory-only export wrote no pak");
    let entries = read_entries(&pak).unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.name.ends_with("InventoryPreset__my_mod.xml")),
        "{:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    // Second export must not prune it as stale.
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(pak.exists(), "re-export pruned the inventory pak");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn localization_export_keeps_user_loose_files() {
    let (dir, game) = game_fixture("export-loc-notes");
    let config = dir.join("config");
    let loc_dir = game.join("Mods/my_mod/Localization/English_xml");
    std::fs::create_dir_all(&loc_dir).unwrap();
    std::fs::write(loc_dir.join("notes.txt"), "mine").unwrap();
    let mut m = my_mod();
    let mut lang = IndexMap::new();
    lang.insert("xx_a".to_owned(), "A".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert_eq!(
        std::fs::read_to_string(loc_dir.join("notes.txt")).unwrap(),
        "mine",
        "user loose file must survive localization export"
    );
    assert!(!loc_dir.join("text__my_mod.xml").exists());
    assert!(game
        .join("Mods/my_mod/Localization/English_xml.pak")
        .exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn vietnamese_localization_loads_and_exports_like_any_language() {
    let (dir, game) = game_fixture("export-loc-vietnamese");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    // Mod-added language, lowercase folder + pak name.
    std::fs::create_dir_all(mod_dir.join("localization")).unwrap();
    crate::pak::write_pak(
        &mod_dir.join("localization/vietnamese_xml.pak"),
        &[(
            "text__my_mod.xml".to_owned(),
            b"<Table><Row><Cell>xx_a</Cell><Cell/><Cell>Xin chao</Cell></Row></Table>".to_vec(),
        )],
    )
    .unwrap();
    let vietnamese = Language::from_any("vietnamese").unwrap();
    let mut m = load_mod(&mod_dir);
    assert_eq!(m.localizations[&vietnamese]["xx_a"], "Xin chao");
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    // Unchanged pak is preserved byte-for-byte under its
    // authored spelling; identity is canonical regardless.
    assert!(mod_dir.join("localization/vietnamese_xml.pak").exists());
    let reloaded = load_mod(&mod_dir);
    assert_eq!(reloaded.localizations[&vietnamese]["xx_a"], "Xin chao");
    // An edit regenerates under the canonical file
    // spelling (authored folder kept) and the lowercase
    // variant does not shadow it.
    m.localizations
        .get_mut(&vietnamese)
        .unwrap()
        .insert("xx_a".to_owned(), "Xin chao!".to_owned());
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        mod_dir.join("localization/Vietnamese_xml.pak").exists(),
        "canonical Vietnamese pak written"
    );
    // Exactly one pak remains, under the canonical spelling
    // (exists() cannot distinguish case on Windows/macOS).
    let pak_names: Vec<String> = std::fs::read_dir(mod_dir.join("localization"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    assert_eq!(pak_names, ["Vietnamese_xml.pak"]);
    let reloaded = load_mod(&mod_dir);
    assert_eq!(reloaded.localizations[&vietnamese]["xx_a"], "Xin chao!");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A keybind profile (`Libs/Config/*.xml`, root
/// `profile`) is not a table: its `<action>` rows share
/// `consoleCmd="1"`, so classifying them as generic
/// items made export regenerate the file as a
/// `database` patch under a `__<mod>` name and split
/// the second action into a `_dup2` pak — the Lua that
/// loads the profile by its exact path then failed.
/// Non-table XML (profile, UI layout) and the startup
/// Lua carry verbatim in the same single pak, even
/// when a real table in that pak forces a rewrite.
#[test]
fn export_carries_keybind_profile_and_lua_verbatim() {
    let (dir, game) = game_fixture("export-profile");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid></info></kcd_mod>",
    )
    .unwrap();
    let profile = br#"<profile version="0"><actionmap name="fast_forward" priority="platform_interrupt_active" exclusivity="0"><action consoleCmd="1" name="FastForwardStart" onHold="1" keyboard="y"/><action consoleCmd="1" name="FastForwardStop" onRelease="1" keyboard="y"/></actionmap></profile>"#.to_vec();
    let lua =
        b"ActionMapManager.LoadFromXML(\"Data/Libs/Config/fastForwardProfile.xml\")\n".to_vec();
    let ui = br#"<UI><elements><element name="a"/><element name="b"/></elements></UI>"#.to_vec();
    crate::pak::write_pak(
        &mod_dir.join("Data/my_mod.pak"),
        &[
            (
                "Libs/Tables/rpg/perk.xml".into(),
                br#"<database><perks version="1"><perk perk_id="p1"/></perks></database>"#.to_vec(),
            ),
            ("Libs/Config/fastForwardProfile.xml".into(), profile.clone()),
            ("Scripts/Startup/fastforward.lua".into(), lua.clone()),
            ("Libs/UI/layout.xml".into(), ui.clone()),
        ],
    )
    .unwrap();
    let m = load_mod(&mod_dir);
    assert_eq!(
        m.items.len(),
        1,
        "only the perk row is an item: {:?}",
        m.items.len()
    );
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        !mod_dir.join("Data/my_mod_dup2.pak").exists(),
        "keybind actions split into a dup pak"
    );
    let entries = read_entries(&mod_dir.join("Data/my_mod.pak")).unwrap();
    let by_name: std::collections::BTreeMap<&str, &[u8]> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.data.as_slice()))
        .collect();
    assert_eq!(
        by_name.get("Libs/Config/fastForwardProfile.xml"),
        Some(&profile.as_slice()),
        "{by_name:?}"
    );
    assert_eq!(
        by_name.get("Scripts/Startup/fastforward.lua"),
        Some(&lua.as_slice())
    );
    assert_eq!(by_name.get("Libs/UI/layout.xml"), Some(&ui.as_slice()));
    assert!(
        by_name.contains_key("Libs/Tables/rpg/perk__my_mod.xml"),
        "{by_name:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The shipped fast-forward mod shape: digit modid, a
/// `Data/*.pak` holding only a keybind profile + startup
/// Lua (nothing the model represents), and a localization
/// pak. Exporting it left an empty `Data/` — the manifest
/// write created `Data/` unconditionally and a stale
/// exported-paks record from the old split-into-`_dup2`
/// export made the pak a prune candidate. Load -> export
/// (the GUI sequence: manifest first) must keep the pak
/// byte-identical and leave no empty directory anywhere
/// in the mod folder, on repeat exports too. A
/// localization-only mod must not grow a `Data/` at all,
/// and pruning the last stale pak must not leave an
/// empty `Data/` behind.
#[test]
fn export_fast_forward_shape_keeps_pak_and_no_empty_dirs() {
    let (dir, game) = game_fixture("export-fast-forward");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/zfast_forward_r3");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Localization")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>zfast_forward_r3</name><modid>zfast_forward_r3</modid><version>1.1</version></info></kcd_mod>",
    )
    .unwrap();
    let profile = br#"<profile version="0"><actionmap name="fast_forward"><action consoleCmd="1" name="FastForwardStart" keyboard="y"/><action consoleCmd="1" name="FastForwardStop" keyboard="y"/></actionmap></profile>"#.to_vec();
    let lua =
        b"ActionMapManager.LoadFromXML(\"Data/Libs/Config/fastForwardProfile.xml\")\n".to_vec();
    crate::pak::write_pak(
        &mod_dir.join("Data/zfast_forward_r3.pak"),
        &[
            ("Scripts/Startup/fastforward.lua".into(), lua),
            ("Libs/Config/fastForwardProfile.xml".into(), profile),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Localization/English_xml.pak"),
        &[(
            "text_fastforward.xml".into(),
            b"<Table><Row><Cell>ui_fast_forward_start</Cell><Cell>Fast-forwarding time</Cell><Cell>Fast-forwarding time</Cell></Row></Table>".to_vec(),
        )],
    )
    .unwrap();
    // Record left by the old buggy export that split the
    // keybind actions into a `_dup2` pak.
    std::fs::create_dir_all(config.join("exported-paks")).unwrap();
    std::fs::write(
        config.join("exported-paks/zfast_forward_r3.txt"),
        "Data/zfast_forward_r3.pak\nData/zfast_forward_r3_dup2.pak\nLocalization/English_xml.pak",
    )
    .unwrap();
    let pak_before = std::fs::read(mod_dir.join("Data/zfast_forward_r3.pak")).unwrap();
    let empty_dirs = |root: &PathBuf| {
        let mut found = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            let entries: Vec<PathBuf> = std::fs::read_dir(&d)
                .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
                .unwrap_or_default();
            let is_empty = entries.is_empty() && d != *root;
            stack.extend(entries.into_iter().filter(|p| p.is_dir()));
            if is_empty {
                found.push(d);
            }
        }
        found
    };
    for _ in 0..2 {
        let m = load_mod(&mod_dir);
        assert!(m.items.is_empty(), "profile/Lua are not items");
        // GUI export sequence: manifest write, then export.
        write_manifest(game.to_str().unwrap(), &m).unwrap();
        export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        assert_eq!(
            std::fs::read(mod_dir.join("Data/zfast_forward_r3.pak")).unwrap(),
            pak_before,
            "unrepresented pak must survive export byte-identical"
        );
        let entries = read_entries(&mod_dir.join("Data/zfast_forward_r3.pak")).unwrap();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert!(
            !mod_dir.join("Data/zfast_forward_r3_dup2.pak").exists(),
            "no dup pak recreated"
        );
        assert!(
            empty_dirs(&mod_dir).is_empty(),
            "empty dirs left: {:?}",
            empty_dirs(&mod_dir)
        );
    }
    // Localization-only mod: no Data/ is created.
    let loc_only = game.join("Mods/loc_only");
    std::fs::create_dir_all(loc_only.join("Localization")).unwrap();
    std::fs::write(
        loc_only.join("mod.manifest"),
        "<kcd_mod><info><name>Loc</name><modid>loc_only</modid></info></kcd_mod>",
    )
    .unwrap();
    let mut m = ModData::new("loc_only", "Loc", "", "me", "1.0", "2026-01-01");
    let mut lang = IndexMap::new();
    lang.insert("xx_a".to_owned(), "A".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    write_manifest(game.to_str().unwrap(), &m).unwrap();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        !loc_only.join("Data").exists(),
        "localization-only export created an empty Data/"
    );
    assert!(empty_dirs(&loc_only).is_empty());
    // Pruning the last stale pak removes the emptied Data/.
    let stale_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(stale_dir.join("Data")).unwrap();
    crate::pak::write_pak(
        &stale_dir.join("Data/Tables.pak"),
        &[(
            "Libs/Tables/rpg/perk__my_mod.xml".into(),
            br#"<database><perks version="1"><perk perk_id="p1"/></perks></database>"#.to_vec(),
        )],
    )
    .unwrap();
    std::fs::write(config.join("exported-paks/my_mod.txt"), "Data/Tables.pak").unwrap();
    export_mod(&my_mod(), game.to_str().unwrap(), &config).unwrap();
    assert!(
        !stale_dir.join("Data/Tables.pak").exists(),
        "stale pak pruned"
    );
    assert!(
        !stale_dir.join("Data").exists(),
        "empty Data/ left after pruning the last pak"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Editing the modid (zfast_forward_r3 -> zfast_forward,
/// as forced by the old digit ban) must not orphan the
/// loaded folder: save/export used to resolve the folder
/// by the *new* id, creating a fresh empty folder and
/// exporting only in-memory represented content there —
/// Data pak and mod.xml left behind, localization
/// regenerated, empty mod.cfg invented.
#[test]
fn export_after_modid_rename_keeps_original_folder() {
    let (dir, game) = game_fixture("export-rename-id");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/zfast_forward_r3");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Localization")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>zfast_forward_r3</name><modid>zfast_forward_r3</modid><version>1.1</version></info></kcd_mod>",
    )
    .unwrap();
    std::fs::write(mod_dir.join("mod.xml"), "<url>example</url>").unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Data/zfast_forward_r3.pak"),
        &[
            (
                "Scripts/Startup/fastforward.lua".into(),
                b"FastForwardStart()".to_vec(),
            ),
            (
                "Libs/Config/fastForwardProfile.xml".into(),
                br#"<profile><actionmap name="fast_forward"><action consoleCmd="1" name="FastForwardStart"/></actionmap></profile>"#.to_vec(),
            ),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Localization/English_xml.pak"),
        &[(
            "text_fastforward.xml".into(),
            b"<Table><Row><Cell>ui_fast_forward_start</Cell><Cell>Fast-forwarding time</Cell><Cell>Fast-forwarding time</Cell></Row></Table>".to_vec(),
        )],
    )
    .unwrap();
    let data_before = std::fs::read(mod_dir.join("Data/zfast_forward_r3.pak")).unwrap();
    let loc_before = std::fs::read(mod_dir.join("Localization/English_xml.pak")).unwrap();

    let mut m = load_mod(&mod_dir);
    m.id = "zfast_forward".into();
    // Export preview must already point at the real folder.
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert!(
        plan.writes.iter().all(|p| p.starts_with(&mod_dir)),
        "plan writes outside original folder: {:?}",
        plan.writes
    );
    // GUI sequence: manifest, mod.cfg, export.
    write_manifest(game.to_str().unwrap(), &m).unwrap();
    crate::cfg::save_mod_config(&m.folder_in(game.to_str().unwrap()), &m.id, &m.config).unwrap();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();

    assert!(
        !game.join("Mods/zfast_forward").exists(),
        "rename created a fresh folder"
    );
    // The old-identity pak folds into <modid>.pak (entries
    // preserved) and the old name prunes — no shadowing pair.
    assert!(
        !mod_dir.join("Data/zfast_forward_r3.pak").exists(),
        "old-stem pak survived the rename"
    );
    let renamed = read_entries(&mod_dir.join("Data/zfast_forward.pak")).unwrap();
    let before_entries: Vec<(String, Vec<u8>)> = {
        let tmp = dir.join("before.pak");
        std::fs::write(&tmp, &data_before).unwrap();
        read_entries(&tmp)
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.data))
            .collect()
    };
    let renamed_entries: Vec<(String, Vec<u8>)> =
        renamed.into_iter().map(|e| (e.name, e.data)).collect();
    assert_eq!(
        renamed_entries, before_entries,
        "Data pak entries lost/changed"
    );
    assert_eq!(
        std::fs::read(mod_dir.join("Localization/English_xml.pak")).unwrap(),
        loc_before,
        "localization pak regenerated instead of preserved"
    );
    assert!(mod_dir.join("mod.xml").exists(), "mod.xml lost");
    assert!(!mod_dir.join("mod.cfg").exists(), "empty mod.cfg invented");
    let manifest = std::fs::read_to_string(mod_dir.join("mod.manifest")).unwrap();
    assert!(
        manifest.contains("<modid>zfast_forward</modid>"),
        "{manifest}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Localization duplicated across files in one pak
/// (hand-named + both generated spellings) loads once
/// (text__<mod> wins) and exports once.

#[test]
fn export_as_copies_loose_merges_case_dirs_parsed_wins() {
    let (dir, game) = game_fixture("export-as");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    // Stupid-mod layout: lowercase data/ with a pak,
    // canonical Data/ with loose files, loose table XML
    // colliding with the parsed perk patch, readme.
    std::fs::create_dir_all(mod_dir.join("data")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Data/Libs/Tables/rpg")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Data/Scripts")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Localization")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid></info></kcd_mod>",
    )
    .unwrap();
    std::fs::write(mod_dir.join("README.txt"), "hello").unwrap();
    crate::pak::write_pak(
        &mod_dir.join("data/my_mod.pak"),
        &[
            (
                "Libs/Tables/rpg/perk.xml".into(),
                br#"<database><perks><perk perk_id="p1" perk_name="Parsed"/></perks></database>"#
                    .to_vec(),
            ),
            ("Animations/x.adb".into(), b"<AnimDB/>".to_vec()),
        ],
    )
    .unwrap();
    std::fs::write(
        mod_dir.join("Data/Libs/Tables/rpg/perk__my_mod.xml"),
        "<database><perks><perk perk_id=\"p1\" perk_name=\"LooseStale\"/></perks></database>",
    )
    .unwrap();
    std::fs::write(mod_dir.join("Data/Scripts/loose.lua"), "print('loose')").unwrap();
    std::fs::write(mod_dir.join("Localization/notes.txt"), "translator").unwrap();

    let m = load_mod(&mod_dir);
    assert_eq!(m.items.len(), 1);
    let dest = dir.join("elsewhere/my_mod_copy");
    let plan = export_as_plan(&m, game.to_str().unwrap(), &config, &dest).unwrap();
    assert!(
        plan.warnings.iter().any(|w| w.contains("case-variant")),
        "{:?}",
        plan.warnings
    );
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.contains("parsed version wins")),
        "{:?}",
        plan.warnings
    );
    let outcome = export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &dest,
        ExportOptions::default(),
    )
    .unwrap();
    assert!(!outcome.warnings.is_empty());
    // One canonical Data/, loose lua packed, adb carried,
    // parsed perk wins over the stale loose patch. (Not
    // `!dest.join("data").exists()`: on case-insensitive
    // filesystems that is the same folder as Data/.)
    let data_variants: Vec<String> = std::fs::read_dir(&dest)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.eq_ignore_ascii_case("data"))
        .collect();
    assert_eq!(data_variants, ["Data"], "one canonical Data/ only");
    assert_eq!(
        std::fs::read_to_string(dest.join("README.txt")).unwrap(),
        "hello"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("Localization/notes.txt")).unwrap(),
        "translator"
    );
    let entries = read_entries(&dest.join("Data/my_mod.pak")).unwrap();
    let perk = entries
        .iter()
        .find(|e| {
            e.name
                .eq_ignore_ascii_case("Libs/Tables/rpg/perk__my_mod.xml")
        })
        .expect("parsed patch packed");
    assert!(String::from_utf8_lossy(&perk.data).contains("Parsed"));
    assert!(!String::from_utf8_lossy(&perk.data).contains("LooseStale"));
    assert!(entries.iter().any(|e| e.name == "Animations/x.adb"));
    let loose_pak = read_entries(&dest.join("Data/data.pak")).unwrap();
    assert!(
        loose_pak
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case("Scripts/loose.lua")),
        "{loose_pak:?}"
    );
    // Sidelined loose copy preserved, source untouched.
    assert!(dest
        .join("modforge-loose-backups/Data/Libs/Tables/rpg/perk__my_mod.xml")
        .exists());
    assert!(mod_dir.join("data/my_mod.pak").exists());
    assert!(mod_dir.join("Data/Scripts/loose.lua").exists());
    assert!(dest.join("mod.manifest").exists());
}

#[test]
fn export_as_destination_collisions_preserved() {
    let (dir, game) = game_fixture("export-as-collide");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid></info></kcd_mod>",
    )
    .unwrap();
    std::fs::write(mod_dir.join("notes.txt"), "source notes").unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Data/my_mod.pak"),
        &[("Scripts/a.lua".into(), b"source".to_vec())],
    )
    .unwrap();
    let dest = dir.join("dest");
    std::fs::create_dir_all(dest.join("Data")).unwrap();
    std::fs::write(dest.join("notes.txt"), "dest notes").unwrap();
    crate::pak::write_pak(
        &dest.join("Data/my_mod.pak"),
        &[
            ("Scripts/a.lua".into(), b"dest".to_vec()),
            ("Scripts/only_dest.lua".into(), b"keep me".to_vec()),
        ],
    )
    .unwrap();
    let m = load_mod(&mod_dir);
    let outcome = export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &dest,
        ExportOptions::default(),
    )
    .unwrap();
    // Dest notes kept, source preserved renamed, pak
    // entry-merged (dest-only entry survives).
    assert_eq!(
        std::fs::read_to_string(dest.join("notes.txt")).unwrap(),
        "dest notes"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("notes.txt.modforge-export-as")).unwrap(),
        "source notes"
    );
    let entries = read_entries(&dest.join("Data/my_mod.pak")).unwrap();
    assert!(entries.iter().any(|e| e.name == "Scripts/only_dest.lua"));
    assert!(
        outcome.warnings.iter().any(|w| w.contains("entry-merged")),
        "{:?}",
        outcome.warnings
    );
    // Destination inside source is refused.
    export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &mod_dir.join("copy"),
        ExportOptions::default(),
    )
    .unwrap_err();
}

/// A mod loaded from outside `Mods/` (import source)
/// exports into `Mods/<id>`: the destination folder is
/// fresh, so unrepresented pak entries (startup Lua +
/// keybind profile XML — nothing the model represents)
/// must be generated into a pak there, not dropped
/// because no staged item forced a pak write. The
/// in-place plan must also name that pak: export
/// exports the XML/Lua, it does not silently skip it.
#[test]
fn export_from_import_source_generates_lua_and_profile_pak() {
    let (dir, game) = game_fixture("export-import-source");
    let config = dir.join("config");
    let source = dir.join("import/zfast_forward_r3");
    std::fs::create_dir_all(source.join("Data")).unwrap();
    std::fs::create_dir_all(source.join("Localization")).unwrap();
    std::fs::write(
        source.join("mod.manifest"),
        "<kcd_mod><info><name>zfast_forward_r3</name><modid>zfast_forward_r3</modid><version>1.1</version></info></kcd_mod>",
    )
    .unwrap();
    std::fs::write(source.join("mod.xml"), "<url>example</url>").unwrap();
    std::fs::write(source.join("README.txt"), "hello").unwrap();
    let profile = br#"<profile version="0"><actionmap name="fast_forward"><action consoleCmd="1" name="FastForwardStart" keyboard="y"/></actionmap></profile>"#.to_vec();
    let lua =
        b"ActionMapManager.LoadFromXML(\"Data/Libs/Config/fastForwardProfile.xml\")\n".to_vec();
    crate::pak::write_pak(
        &source.join("Data/zfast_forward_r3.pak"),
        &[
            ("Scripts/Startup/fastforward.lua".into(), lua.clone()),
            ("Libs/Config/fastForwardProfile.xml".into(), profile.clone()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &source.join("Localization/English_xml.pak"),
        &[(
            "text_fastforward.xml".into(),
            b"<Table><Row><Cell>ui_fast_forward_start</Cell><Cell>Fast</Cell><Cell>Fast</Cell></Row></Table>".to_vec(),
        )],
    )
    .unwrap();
    let source_pak_before = std::fs::read(source.join("Data/zfast_forward_r3.pak")).unwrap();

    let m = load_mod(&source);
    assert!(m.items.is_empty());
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    let dest = game.join("Mods/zfast_forward_r3");
    assert!(
        plan.writes
            .contains(&dest.join("Data/zfast_forward_r3.pak")),
        "export plan does not export the Lua/profile pak: {:?}",
        plan.writes
    );
    // GUI sequence: manifest, mod.cfg, export.
    write_manifest(game.to_str().unwrap(), &m).unwrap();
    crate::cfg::save_mod_config(&m.folder_in(game.to_str().unwrap()), &m.id, &m.config).unwrap();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();

    let entries = read_entries(&dest.join("Data/zfast_forward_r3.pak")).unwrap();
    let by_name: std::collections::BTreeMap<&str, &[u8]> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.data.as_slice()))
        .collect();
    assert_eq!(by_name.len(), 2, "{by_name:?}");
    assert_eq!(
        by_name.get("Scripts/Startup/fastforward.lua"),
        Some(&lua.as_slice())
    );
    assert_eq!(
        by_name.get("Libs/Config/fastForwardProfile.xml"),
        Some(&profile.as_slice())
    );
    let loc = read_entries(&dest.join("Localization/English_xml.pak")).unwrap();
    assert_eq!(loc.len(), 1, "{loc:?}");
    assert!(String::from_utf8_lossy(&loc[0].data).contains("fast_forward_start"));
    assert!(dest.join("mod.xml").exists(), "non-loadable file carried");
    assert!(dest.join("README.txt").exists(), "readme carried");
    assert_eq!(
        std::fs::read(source.join("Data/zfast_forward_r3.pak")).unwrap(),
        source_pak_before,
        "import source untouched"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export as is the load+export pipeline into a chosen
/// folder, not a tree copy: source paks are regenerated
/// (represented entries from the model, unrepresented
/// Lua/profile carried inside), loose Data files are
/// packed (not left loose), localization is generated
/// once, and only non-loadable loose files (readme,
/// mod.xml, translator notes) are carried as files.
#[test]
fn export_as_generates_paks_instead_of_copying_tree() {
    let (dir, game) = game_fixture("export-as-generate");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/zfast_forward_r3");
    std::fs::create_dir_all(mod_dir.join("Data/Scripts")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Localization")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>zfast_forward_r3</name><modid>zfast_forward_r3</modid></info></kcd_mod>",
    )
    .unwrap();
    std::fs::write(mod_dir.join("mod.xml"), "<url>example</url>").unwrap();
    std::fs::write(mod_dir.join("README.txt"), "hello").unwrap();
    std::fs::write(mod_dir.join("Data/Scripts/loose.lua"), "print('loose')").unwrap();
    std::fs::write(mod_dir.join("Localization/notes.txt"), "translator").unwrap();
    let profile = br#"<profile version="0"><actionmap name="fast_forward"><action consoleCmd="1" name="FastForwardStart" keyboard="y"/></actionmap></profile>"#.to_vec();
    let lua = b"FastForwardStart()\n".to_vec();
    crate::pak::write_pak(
        &mod_dir.join("Data/zfast_forward_r3.pak"),
        &[
            ("Scripts/Startup/fastforward.lua".into(), lua.clone()),
            ("Libs/Config/fastForwardProfile.xml".into(), profile.clone()),
            (
                "Libs/Tables/rpg/perk.xml".into(),
                br#"<database><perks><perk perk_id="p1" perk_name="Parsed"/></perks></database>"#
                    .to_vec(),
            ),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Localization/English_xml.pak"),
        &[(
            "text_fastforward.xml".into(),
            b"<Table><Row><Cell>ui_fast_forward_start</Cell><Cell>Fast</Cell><Cell>Fast</Cell></Row></Table>".to_vec(),
        )],
    )
    .unwrap();
    let source_pak_before = std::fs::read(mod_dir.join("Data/zfast_forward_r3.pak")).unwrap();

    let m = load_mod(&mod_dir);
    assert_eq!(m.items.len(), 1);
    let dest = dir.join("elsewhere/zfast_forward_r3");
    export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &dest,
        ExportOptions::default(),
    )
    .unwrap();

    let dest_pak = dest.join("Data/zfast_forward_r3.pak");
    assert_ne!(
        std::fs::read(&dest_pak).unwrap(),
        source_pak_before,
        "export-as copied the source pak instead of generating it"
    );
    let entries = read_entries(&dest_pak).unwrap();
    let by_name: std::collections::BTreeMap<&str, &[u8]> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.data.as_slice()))
        .collect();
    assert_eq!(
        by_name.get("Scripts/Startup/fastforward.lua"),
        Some(&lua.as_slice()),
        "{by_name:?}"
    );
    assert_eq!(
        by_name.get("Libs/Config/fastForwardProfile.xml"),
        Some(&profile.as_slice())
    );
    let perk = by_name
        .get("Libs/Tables/rpg/perk__zfast_forward_r3.xml")
        .expect("parsed perk regenerated as patch");
    assert!(String::from_utf8_lossy(perk).contains("Parsed"));
    assert!(
        !by_name.contains_key("Libs/Tables/rpg/perk.xml"),
        "represented entry copied verbatim: {by_name:?}"
    );
    // Loose Data file packed, not copied loose.
    assert!(!dest.join("Data/Scripts/loose.lua").exists());
    let loose_pak = read_entries(&dest.join("Data/data.pak")).unwrap();
    assert!(
        loose_pak.iter().any(|e| e.name == "Scripts/loose.lua"),
        "{loose_pak:?}"
    );
    // Localization generated once.
    let loc = read_entries(&dest.join("Localization/English_xml.pak")).unwrap();
    assert_eq!(loc.len(), 1, "{loc:?}");
    assert_eq!(loc[0].name, "text__zfast_forward_r3.xml");
    // Non-loadable loose files carried; source untouched.
    assert_eq!(
        std::fs::read_to_string(dest.join("README.txt")).unwrap(),
        "hello"
    );
    assert!(dest.join("mod.xml").exists());
    assert_eq!(
        std::fs::read_to_string(dest.join("Localization/notes.txt")).unwrap(),
        "translator"
    );
    assert!(dest.join("mod.manifest").exists());
    assert_eq!(
        std::fs::read(mod_dir.join("Data/zfast_forward_r3.pak")).unwrap(),
        source_pak_before
    );
    assert!(mod_dir.join("Data/Scripts/loose.lua").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn localization_duplicates_dedupe_on_load_and_export() {
    let (dir, game) = game_fixture("loc-dedupe");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Localization")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My</name><modid>my_mod</modid></info></kcd_mod>",
    )
    .unwrap();
    let table = |v: &str| {
        format!("<Table><Row><Cell>xx_dup</Cell><Cell/><Cell>{v}</Cell></Row></Table>").into_bytes()
    };
    crate::pak::write_pak(
        &mod_dir.join("Localization/English_xml.pak"),
        &[
            ("text_hand.xml".into(), table("hand")),
            ("english_xml__my_mod.xml".into(), table("twin")),
            ("text__my_mod.xml".into(), table("items")),
        ],
    )
    .unwrap();
    let m = load_mod(&mod_dir);
    assert_eq!(m.localizations[&Language::ENGLISH].len(), 1);
    assert_eq!(m.localizations[&Language::ENGLISH]["xx_dup"], "items");
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let entries = read_entries(&mod_dir.join("Localization/English_xml.pak")).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].name, "text__my_mod.xml");
    assert!(
        String::from_utf8_lossy(&entries[0].data).contains("items"),
        "{}",
        String::from_utf8_lossy(&entries[0].data)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Load -> export must not lose anything the model does
/// not represent: split DDS, audio, .mtl/.adb/.ent/.lua,
/// unknown entries in a staged pak, other localization
/// entries, packed voiceover entries. Unedited
/// localization pak bytes are preserved exactly, pak
/// stems/inner paths come out canonical, and deleting
/// the last item rescues the pak's other entries instead
/// of pruning the pak whole.
#[test]
fn export_carries_unrepresented_entries() {
    let (dir, game) = game_fixture("export-carry");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::create_dir_all(mod_dir.join("Localization/Dialog")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid></info></kcd_mod>",
    )
    .unwrap();
    let perk_xml =
        br#"<database><perks version="1"><perk perk_id="p1" perk_name="P"/></perks></database>"#
            .to_vec();
    crate::pak::write_pak(
        &mod_dir.join("Data/tables.pak"),
        &[
            ("libs/tables/rpg/perk.xml".into(), perk_xml),
            ("Objects/tex.dds".into(), b"DDS-main".to_vec()),
            ("Objects/tex.dds.1".into(), b"DDS-mip".to_vec()),
            ("Objects/tex.dds.a".into(), b"DDS-alpha".to_vec()),
            ("audio/hit.wav".into(), b"WAV".to_vec()),
            ("Objects/thing.mtl".into(), b"<Material/>".to_vec()),
            (
                "Animations/Mannequin/ADB/x.adb".into(),
                b"<AnimDB/>".to_vec(),
            ),
            ("Objects/thing.ent".into(), b"<Entity/>".to_vec()),
            ("Scripts/Mods/my_mod.lua".into(), b"print(1)".to_vec()),
            ("unknown/blob.zzz".into(), vec![0u8, 1, 2]),
            ("libs/ui/textures/icons/a.dds".into(), b"ICON".to_vec()),
        ],
    )
    .unwrap();
    let loc_table = b"<!-- keep me --><Table><Row><Cell>k2</Cell><Cell>extra</Cell><Cell>v2</Cell><Cell>cell4</Cell></Row><Row><Cell>k1</Cell><Cell/><Cell>v1</Cell></Row></Table>".to_vec();
    crate::pak::write_pak(
        &mod_dir.join("Localization/English_xml.pak"),
        &[
            ("text__my_mod.xml".into(), loc_table),
            (
                "other.xml".into(),
                b"<Table><Row><Cell>k3</Cell><Cell/><Cell>v3</Cell></Row></Table>".to_vec(),
            ),
            ("notes.txt".into(), b"translator notes".to_vec()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Localization/English.pak"),
        &[
            ("Dialog/packed.ogg".into(), b"PACKED".to_vec()),
            ("Dialog/notes.txt".into(), b"voice notes".to_vec()),
            ("music.bank".into(), b"BANK".to_vec()),
        ],
    )
    .unwrap();
    std::fs::write(mod_dir.join("Localization/Dialog/loose.ogg"), b"LOOSE").unwrap();
    let loc_bytes_before = std::fs::read(mod_dir.join("Localization/English_xml.pak")).unwrap();

    let mut m = load_mod(&mod_dir);
    assert_eq!(m.items.len(), 1, "{:?}", m.items.len());
    assert_eq!(m.icons().len(), 1);
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();

    // Canonical pak stem, old casing gone (on
    // case-sensitive filesystems), nothing lost.
    #[cfg(target_os = "linux")]
    assert!(!mod_dir.join("Data/tables.pak").exists());
    let entries = read_entries(&mod_dir.join("Data/Tables.pak")).unwrap();
    let by_name: std::collections::BTreeMap<&str, &[u8]> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.data.as_slice()))
        .collect();
    for (name, bytes) in [
        ("Objects/tex.dds", &b"DDS-main"[..]),
        ("Objects/tex.dds.1", &b"DDS-mip"[..]),
        ("Objects/tex.dds.a", &b"DDS-alpha"[..]),
        ("audio/hit.wav", &b"WAV"[..]),
        ("Objects/thing.mtl", &b"<Material/>"[..]),
        ("Animations/Mannequin/ADB/x.adb", &b"<AnimDB/>"[..]),
        ("Objects/thing.ent", &b"<Entity/>"[..]),
        ("Scripts/Mods/my_mod.lua", &b"print(1)"[..]),
        ("unknown/blob.zzz", &b"\x00\x01\x02"[..]),
        ("Libs/UI/Textures/Icons/a.dds", &b"ICON"[..]),
    ] {
        assert_eq!(by_name.get(name), Some(&bytes), "{name} in {by_name:?}");
    }
    assert!(
        by_name.contains_key("Libs/Tables/rpg/perk__my_mod.xml"),
        "{by_name:?}"
    );
    // Unedited localization pak: byte-identical.
    assert_eq!(
        std::fs::read(mod_dir.join("Localization/English_xml.pak")).unwrap(),
        loc_bytes_before
    );
    // Voiceover: loose packed, packed/non-ogg carried.
    let voice = read_entries(&mod_dir.join("Localization/English.pak")).unwrap();
    let voice_names: Vec<&str> = voice.iter().map(|e| e.name.as_str()).collect();
    for name in [
        "Dialog/loose.ogg",
        "Dialog/packed.ogg",
        "Dialog/notes.txt",
        "music.bank",
    ] {
        assert!(voice_names.contains(&name), "{name} in {voice_names:?}");
    }

    // Edited localization: keys regenerate once in
    // text__<mod>.xml (other.xml's keys consolidate into
    // it, not duplicated); non-table entries carry.
    m.localizations
        .get_mut(&Language::ENGLISH)
        .unwrap()
        .insert("k1".into(), "v1-edited".into());
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let loc = read_entries(&mod_dir.join("Localization/English_xml.pak")).unwrap();
    let loc_names: Vec<&str> = loc.iter().map(|e| e.name.as_str()).collect();
    assert!(!loc_names.contains(&"other.xml"), "{loc_names:?}");
    assert!(loc_names.contains(&"notes.txt"), "{loc_names:?}");
    let generated = loc.iter().find(|e| e.name == "text__my_mod.xml").unwrap();
    assert!(
        String::from_utf8_lossy(&generated.data).contains("v1-edited")
            && String::from_utf8_lossy(&generated.data).contains("k3"),
        "{}",
        String::from_utf8_lossy(&generated.data)
    );

    // Deleting the last item/icon must not prune the pak
    // whole: represented entries go, the rest stays.
    m.items.clear();
    m.set_icons(vec![]);
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let entries = read_entries(&mod_dir.join("Data/Tables.pak")).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(
        !names.contains(&"Libs/Tables/rpg/perk__my_mod.xml"),
        "{names:?}"
    );
    for name in [
        "Objects/tex.dds.1",
        "Scripts/Mods/my_mod.lua",
        "unknown/blob.zzz",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_plan_matches_real_export() {
    let (dir, game) = game_fixture("export-plan");
    let config = dir.join("config");
    std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
    let mut m = my_mod();
    let entry = ItemEntry::by_class("MiscItem").unwrap();
    // Duplicate class+id row: stages into my_mod_dup2.pak,
    // which the old hand-derived plan missed entirely.
    for _ in 0..2 {
        m.items.push(ModItem::new(
            entry,
            "aaaaaaaa-1111-2222-3333-444444444444",
            "Tables.pak:Libs/Tables/item/item.xml",
        ));
    }
    // Icon in its own (vanilla) stem.
    m.push_icon(crate::model::Icon {
        data: b"ICON".to_vec(),
        path: ItemPath::new(Some("Textures.pak"), "Libs/UI/Textures/Icons/apple.dds"),
    });
    let mut lang = IndexMap::new();
    lang.insert("xx_my_apple".to_owned(), "My Apple".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    // Voiceovers: bare Dialog/ and English/Dialog/ merge
    // into one English.pak.
    let bare = game.join("Mods/my_mod/Localization/Dialog");
    let english = game.join("Mods/my_mod/Localization/English/Dialog");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&english).unwrap();
    std::fs::write(bare.join("bare.ogg"), b"BARE").unwrap();
    std::fs::write(english.join("line.ogg"), b"LINE").unwrap();
    // Loose Data file packs into data.pak.
    let loose = game.join("Mods/my_mod/Data/Scripts/loose.lua");
    std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
    std::fs::write(&loose, b"print(1)").unwrap();
    // Starting inventory sidecar stages my_mod.pak.
    std::fs::write(
        game.join("Mods/my_mod/modforge-starting-items.txt"),
        "apple\n",
    )
    .unwrap();
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert_eq!(
        plan.writes,
        vec![
            game.join("Mods/my_mod/Data/Tables.pak"),
            game.join("Mods/my_mod/Data/Textures.pak"),
            game.join("Mods/my_mod/Data/data.pak"),
            game.join("Mods/my_mod/Data/my_mod.pak"),
            game.join("Mods/my_mod/Data/my_mod_dup2.pak"),
            game.join("Mods/my_mod/Localization/English.pak"),
            game.join("Mods/my_mod/Localization/English_xml.pak"),
        ]
    );
    assert!(plan.prunes.is_empty());
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    for pak in &plan.writes {
        assert!(pak.exists(), "planned pak missing: {}", pak.display());
    }
    // The recorded export set is exactly the planned set:
    // no pak written that the plan did not name, none named
    // that export did not record.
    let recorded: std::collections::BTreeSet<String> =
        std::fs::read_to_string(config.join("exported-paks/my_mod.txt"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
    let planned: std::collections::BTreeSet<String> = plan
        .writes
        .iter()
        .map(|pak| {
            pak.strip_prefix(game.join("Mods/my_mod"))
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(recorded, planned);
    let names = |pak: &str| {
        read_entries(&game.join(pak))
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect::<Vec<_>>()
    };
    assert!(names("Mods/my_mod/Data/Textures.pak")
        .contains(&"Libs/UI/Textures/Icons/apple.dds".to_owned()));
    let voice = names("Mods/my_mod/Localization/English.pak");
    assert!(voice.contains(&"Dialog/bare.ogg".to_owned()), "{voice:?}");
    assert!(voice.contains(&"Dialog/line.ogg".to_owned()), "{voice:?}");
    assert!(names("Mods/my_mod/Data/data.pak").contains(&"Scripts/loose.lua".to_owned()));
    assert!(!loose.exists(), "packed loose source removed");
    assert!(names("Mods/my_mod/Data/my_mod.pak")
        .iter()
        .any(|n| n.contains("InventoryPreset__my_mod.xml")));
    assert!(!names("Mods/my_mod/Data/my_mod_dup2.pak").is_empty());
    // Removing the localization makes its pak a planned prune.
    m.localizations.clear();
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert_eq!(
        plan.prunes,
        vec![game.join("Mods/my_mod/Localization/English_xml.pak")]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zero_byte_tbl_only_packs_for_patch_tables() {
    let (dir, game) = game_fixture("tbl-override");
    let config = dir.join("config");
    let tables = game.join("Mods/my_mod/Data/Libs/Tables");
    std::fs::create_dir_all(&tables).unwrap();
    // Vanilla-named 0-byte .tbl crashes startup on game
    // 1.5.6 (perk2perk_exclusivity, verified 2026-12-17):
    // neither a loose one nor a generated shadow may pack.
    std::fs::write(tables.join("perk.tbl"), b"").unwrap();
    std::fs::write(tables.join("skill.xml"), b"<database/>").unwrap();
    std::fs::write(tables.join("real.tbl"), b"not empty").unwrap();
    // Patch tables (<table>__<mod>) keep the shadow: a loose
    // 0-byte .tbl packs, and patch XML gets one generated.
    std::fs::write(tables.join("buff__my_mod.tbl"), b"").unwrap();
    std::fs::write(tables.join("perk__my_mod.xml"), b"<database/>").unwrap();
    let m = my_mod();
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert!(
        plan.writes
            .contains(&game.join("Mods/my_mod/Data/data.pak")),
        "{:?}",
        plan.writes
    );
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let entries = read_entries(&game.join("Mods/my_mod/Data/data.pak")).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(!names.contains(&"Libs/Tables/perk.tbl"), "{names:?}");
    assert!(!names.contains(&"Libs/Tables/skill.tbl"), "{names:?}");
    assert!(!names.contains(&"Libs/Tables/real.tbl"), "{names:?}");
    assert!(names.contains(&"Libs/Tables/skill.xml"), "{names:?}");
    assert!(names.contains(&"Libs/Tables/buff__my_mod.tbl"), "{names:?}");
    assert!(names.contains(&"Libs/Tables/perk__my_mod.xml"), "{names:?}");
    let shadow = entries
        .iter()
        .find(|e| e.name == "Libs/Tables/perk__my_mod.tbl")
        .expect("generated patch-table .tbl shadow");
    assert!(shadow.data.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_backup_failure_warns_but_exports() {
    let (dir, game) = game_fixture("export-backup-fail");
    let config = dir.join("config");
    std::fs::create_dir_all(game.join("Mods/my_mod/Data")).unwrap();
    // An existing pak makes export_backup want to copy; a file
    // where the Backups dir should be makes that copy fail.
    std::fs::write(game.join("Mods/my_mod/Data/old.pak"), b"old").unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("Backups"), b"not a dir").unwrap();
    let m = my_mod();
    let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    let warning = outcome.backup_warning.expect("backup failure reported");
    assert!(warning.contains("rollback backup failed"), "{warning}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_mid_sequence_failure_records_written_paks() {
    // Fault injection: rows from two vanilla origin paks stage into
    // Animations.pak + Tables.pak; a folder where
    // Tables.pak must land fails the second pack, after
    // Animations.pak was written.
    // The written pak must be recorded (else it is never
    // pruned and keeps loading), the previous record must
    // survive (no prune on failure), and no temp files or
    // half-written Tables.pak may remain.
    let (dir, game) = game_fixture("export-mid-fail");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data/Tables.pak")).unwrap();
    std::fs::create_dir_all(config.join("exported-paks")).unwrap();
    std::fs::write(config.join("exported-paks/my_mod.txt"), "Data/previous.pak").unwrap();
    std::fs::write(mod_dir.join("Data/previous.pak"), b"previous").unwrap();
    let mut m = my_mod();
    m.items.push(perk_item("p1", "Animations.pak"));
    m.items.push(perk_item("p2", "Tables.pak"));
    let err = export_mod(&m, game.to_str().unwrap(), &config)
        .unwrap_err()
        .to_string();
    assert!(!err.is_empty());
    assert!(
        mod_dir.join("Data/Animations.pak").is_file(),
        "first pak written before the failure"
    );
    assert!(
        mod_dir.join("Data/Tables.pak").is_dir(),
        "blocker untouched"
    );
    assert!(
        mod_dir.join("Data/previous.pak").exists(),
        "failure must not prune previous paks"
    );
    let record = std::fs::read_to_string(config.join("exported-paks/my_mod.txt")).unwrap();
    assert!(
        record.contains("Data/Animations.pak"),
        "written pak recorded: {record}"
    );
    assert!(
        record.contains("Data/previous.pak"),
        "previous record kept: {record}"
    );
    let leftovers: Vec<String> = std::fs::read_dir(mod_dir.join("Data"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
    // Removing the blocker lets the same export succeed and
    // prune the now-stale previous pak.
    std::fs::remove_dir(mod_dir.join("Data/Tables.pak")).unwrap();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(mod_dir.join("Data/Tables.pak").is_file());
    assert!(
        !mod_dir.join("Data/previous.pak").exists(),
        "recorded stale pak pruned on success"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_localization_failure_records_table_pak() {
    // Fault injection one step later: table pak packs, then
    // localization packing fails (folder where the
    // English_xml.pak must land). Same recording contract.
    let (dir, game) = game_fixture("export-loc-fail");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Localization/English_xml.pak")).unwrap();
    let mut m = my_mod();
    m.items.push(perk_item("p1", "Tables.pak"));
    let mut lang = IndexMap::new();
    lang.insert("xx_p1".to_owned(), "Perk".to_owned());
    m.localizations.insert(Language::ENGLISH, lang);
    export_mod(&m, game.to_str().unwrap(), &config).unwrap_err();
    assert!(mod_dir.join("Data/Tables.pak").is_file());
    let record = std::fs::read_to_string(config.join("exported-paks/my_mod.txt")).unwrap();
    assert!(
        record.contains("Data/Tables.pak"),
        "table pak recorded despite later failure: {record}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn crafted_export_record_cannot_delete_outside_mod() {
    let (dir, game) = game_fixture("prune");
    let config = dir.join("config");
    let folder = game.join("Mods/my_mod");
    std::fs::create_dir_all(folder.join("Data")).unwrap();
    std::fs::create_dir_all(config.join("exported-paks")).unwrap();
    // Legit stale pak (must be pruned) + current pak (kept).
    std::fs::write(folder.join("Data/stale.pak"), "stale").unwrap();
    std::fs::write(folder.join("Data/keep.pak"), "keep").unwrap();
    std::fs::write(folder.join("Data/notes.txt"), "notes").unwrap();
    // Victims outside the mod folder.
    let victim = game.join("Mods/victim.pak");
    std::fs::write(&victim, "victim").unwrap();
    let victim2 = dir.join("victim2.pak");
    std::fs::write(&victim2, "victim2").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&dir, folder.join("Data/link")).unwrap();
    let record = [
        "Data/stale.pak".to_owned(),
        "Data/keep.pak".to_owned(),
        "Data/notes.txt".to_owned(),
        "../victim.pak".to_owned(),
        "..\\victim.pak".to_owned(),
        "../../victim2.pak".to_owned(),
        victim.to_string_lossy().into_owned(),
        "C:\\victim.pak".to_owned(),
        "/etc/passwd.pak".to_owned(),
        "Data/link/victim2.pak".to_owned(),
        String::new(),
    ]
    .join("\n");
    std::fs::write(config.join("exported-paks/my_mod.txt"), record).unwrap();
    let m = my_mod();
    let exported = vec![folder.join("Data/keep.pak")];
    prune_stale_exported_paks(&m, game.to_str().unwrap(), &config, false, &exported).unwrap();
    assert!(!folder.join("Data/stale.pak").exists(), "stale pak pruned");
    assert!(folder.join("Data/keep.pak").exists(), "current pak kept");
    assert!(folder.join("Data/notes.txt").exists(), "non-pak kept");
    assert!(victim.exists(), ".. escape must not delete");
    assert!(victim2.exists(), "absolute/symlink escape must not delete");
    // Record rewritten atomically to exactly the current set.
    let written = std::fs::read_to_string(config.join("exported-paks/my_mod.txt")).unwrap();
    assert_eq!(written, "Data/keep.pak");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn item_xml_text_round_trip_flat_deep_and_unknown() {
    // Flat Buff-like row.
    let mut items = Vec::new();
    read_items_from_xml(
        br#"<database><buffs version="1"><buff buff_id="b1" buff_params="strength+5" duration="30"/></buffs></database>"#,
        "Tables.pak:Libs/Tables/buff.xml",
        &mut items,
    );
    let buff = items.into_iter().next().unwrap();
    let text = item_to_xml_text(&buff);
    assert!(text.starts_with("<buff "), "{text}");
    let back = item_from_xml_text(&text, &buff).unwrap();
    assert!(back.item.same_content(&buff), "{text}");
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);

    // Deep InventoryPreset-like tree: duplicate sibling
    // tags, unknown child/attribute, text nodes.
    let xml = r#"<database><InventoryPresets version="2">
      <InventoryPreset Name="guard" CustomAttr="keep-me">
        <Item Id="sword" Count="1"/>
        <Item Id="shield" Count="1"/>
        <Bag><Item Id="potion" Count="3"/><Note>deep text</Note></Bag>
        <UnknownThing foo="bar"><Nested x="1"/></UnknownThing>
      </InventoryPreset>
    </InventoryPresets></database>"#;
    let mut items = Vec::new();
    read_items_from_xml(
        xml.as_bytes(),
        "Tables.pak:Libs/Tables/InventoryPreset.xml",
        &mut items,
    );
    let preset = items
        .into_iter()
        .find(|i| i.entry.class == "InventoryPreset")
        .unwrap();
    let text = item_to_xml_text(&preset);
    let back = item_from_xml_text(&text, &preset).unwrap();
    assert!(back.item.same_content(&preset), "{text}");
    // And once more: indexed duplicate names regenerate.
    let text2 = item_to_xml_text(&back.item);
    assert_eq!(text, text2);
    assert!(text.contains("CustomAttr=\"keep-me\""), "{text}");
    assert!(text.contains("deep text"), "{text}");

    // Editing in text: add a whole nested structure, rename id.
    let edited = text
        .replace("Name=\"guard\"", "Name=\"guard_captain\"")
        .replace(
            "</InventoryPreset>",
            "<Item Id=\"helmet\" Count=\"1\"/></InventoryPreset>",
        );
    let parsed = item_from_xml_text(&edited, &preset).unwrap();
    assert_eq!(parsed.item.id, "guard_captain");
    assert!(item_to_xml_text(&parsed.item).contains("helmet"));
    // Path (incl. prefix) is the template's, not the text's.
    assert_eq!(parsed.item.path, preset.path);
}

#[test]
fn item_xml_text_errors_and_warnings() {
    let mut items = Vec::new();
    read_items_from_xml(
        br#"<database><perks version="1"><perk perk_id="p1"/></perks></database>"#,
        "Tables.pak:Libs/Tables/perk.xml",
        &mut items,
    );
    let perk = items.into_iter().next().unwrap();

    for (text, needle) in [
        ("", "empty document"),
        ("<perk perk_id=\"p1\"><unclosed>", "unclosed"),
        // Two sibling rows are a fragment: the single-row
        // editor rejects by count, the merge editor ships both.
        (
            "<perk perk_id=\"p1\"/><perk perk_id=\"p2\"/>",
            "expected one <perk> row, found 2 rows",
        ),
        ("<perk perk_id=\"p1\"/> junk", "outside any element"),
        ("<buff buff_id=\"b1\"/>", "expected <perk> row(s)"),
        ("<perk/>", "missing id attribute `perk_id`"),
        ("<perk perk_id=\"\"/>", "must not be empty"),
        (
            "<perk perk_id=\"p1\" perk_id=\"p2\"/>",
            "duplicate attribute",
        ),
    ] {
        let err = item_from_xml_text(text, &perk).unwrap_err();
        assert!(err.0.contains(needle), "{text:?} -> {err}");
    }

    // Composite id: every part required.
    let mut items = Vec::new();
    read_items_from_xml(
        br#"<database><perk_buffs version="1"><perk_buff perk_id="p1" buff_id="b1"/></perk_buffs></database>"#,
        "Tables.pak:Libs/Tables/perk_buff.xml",
        &mut items,
    );
    let join = items
        .into_iter()
        .next()
        .expect("composite perk_buff row loads");
    let err = item_from_xml_text("<perk_buff perk_id=\"p1\"/>", &join).unwrap_err();
    assert!(err.0.contains("buff_id"), "{err}");
    let ok = item_from_xml_text("<perk_buff perk_id=\"p2\" buff_id=\"b2\"/>", &join).unwrap();
    assert_eq!(ok.item.id, "p2+b2");

    // PerkCompanion: identity perk_id+forward_perk_id (not
    // companion_type_id), both parts required, and a manual
    // fragment of two rows yields two distinct ids.
    let mut items = Vec::new();
    read_items_from_xml(
        br#"<database><perk_companions version="1"><perk_companion companion_type_id="0" forward_perk_id="f1" perk_id="p1"/></perk_companions></database>"#,
        "galahad_perks.pak:Libs/Tables/rpg/perk_companion__galahad_perks.xml",
        &mut items,
    );
    let companion = items
        .into_iter()
        .next()
        .expect("perk_companion row loads as an item");
    assert_eq!(companion.entry.class, "PerkCompanion");
    assert_eq!(companion.id, "p1+f1");
    let err = item_from_xml_text(
        "<perk_companion companion_type_id=\"0\" perk_id=\"p1\"/>",
        &companion,
    )
    .unwrap_err();
    assert!(err.0.contains("forward_perk_id"), "{err}");
    let rows = items_from_xml_text(
        "<perk_companion companion_type_id=\"0\" forward_perk_id=\"f1\" perk_id=\"p1\"/>\n\
         <perk_companion companion_type_id=\"0\" forward_perk_id=\"f2\" perk_id=\"p2\"/>",
        &companion,
    )
    .unwrap();
    let ids: Vec<&str> = rows.items.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["p1+f1", "p2+f2"]);

    // Comments / root text: parsed, but warned — not silent.
    let parsed =
        item_from_xml_text("<!-- note --><perk perk_id=\"p9\">loose text</perk>", &perk).unwrap();
    assert_eq!(parsed.item.id, "p9");
    assert!(
        parsed.warnings.iter().any(|w| w.contains("comment")),
        "{:?}",
        parsed.warnings
    );
    assert!(
        parsed
            .warnings
            .iter()
            .any(|w| w.contains("directly inside <perk>")),
        "{:?}",
        parsed.warnings
    );
}

#[test]
fn metadata_load_inventory_and_ensure_preserves_edits() {
    let (dir, game, config, mut m) = full_export_fixture("metadata-load");
    m.config.insert("x".to_owned(), "1".to_owned());
    write_manifest(game.to_str().unwrap(), &m).unwrap();
    export_mod_full(
        &mut m,
        game.to_str().unwrap(),
        &config,
        ExportOptions::default(),
        None,
    )
    .unwrap();
    let mod_dir = game.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data/Animations/Mannequin/ADB")).unwrap();
    std::fs::write(
        mod_dir.join("Data/Animations/Mannequin/ADB/human.adb"),
        "adb",
    )
    .unwrap();

    // Metadata: manifest + config + inventory, no pools.
    let mut meta = load_mod_metadata(&mod_dir);
    assert!(meta.is_metadata());
    assert!(meta.items.is_empty());
    assert!(meta.localizations.is_empty());
    assert!(meta.icons().is_empty());
    assert_eq!(meta.config.get("x").map(String::as_str), Some("1"));
    assert!(
        meta.content[crate::inventory::ContentKind::TableXml] >= 1,
        "{:?}",
        meta.content
    );
    assert_eq!(meta.content[crate::inventory::ContentKind::Script], 1);
    assert_eq!(meta.content[crate::inventory::ContentKind::Adb], 1);
    assert!(
        meta.content[crate::inventory::ContentKind::Localization] >= 1,
        "{:?}",
        meta.content
    );
    assert!(meta.has_any_content());

    // Exporting the metadata mod must not lose table/loc
    // content (represented-drop regression): the export
    // backstop full-loads first.
    let plan = export_plan(&meta, game.to_str().unwrap(), &config);
    assert!(!plan.writes.is_empty(), "plan from metadata pool");
    export_mod(&meta, game.to_str().unwrap(), &config).unwrap();
    let reloaded = load_mod(&mod_dir);
    assert_eq!(reloaded.items.len(), 1);
    assert_eq!(
        reloaded.localizations[&Language::ENGLISH]["xx_p1"],
        "Perk One"
    );

    // Ensure preserves form/config edits and pool rows
    // added before the load.
    meta.name = "Edited Name".to_owned();
    meta.config.insert("x".to_owned(), "2".to_owned());
    meta.items.push(perk_item("p2", "Tables.pak"));
    meta.ensure_content_loaded(IconLoading::All);
    assert!(!meta.is_metadata());
    assert_eq!(meta.name, "Edited Name");
    assert_eq!(meta.config.get("x").map(String::as_str), Some("2"));
    assert_eq!(meta.items.len(), 2, "disk row + in-memory row");
    assert_eq!(meta.localizations[&Language::ENGLISH]["xx_p1"], "Perk One");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scan_mods_snapshot_is_metadata_only() {
    let (dir, game, config, mut m) = full_export_fixture("metadata-scan");
    write_manifest(game.to_str().unwrap(), &m).unwrap();
    export_mod_full(
        &mut m,
        game.to_str().unwrap(),
        &config,
        ExportOptions::default(),
        None,
    )
    .unwrap();
    let user_config = crate::user_config::UserConfig {
        game_dir: game.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let mods = Forge::scan_mods_snapshot(&user_config);
    assert_eq!(mods.len(), 1);
    assert!(mods[0].is_metadata());
    assert!(mods[0].items.is_empty());
    assert_eq!(mods[0].content[crate::inventory::ContentKind::Script], 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_single_data_pak_consolidates_and_prunes() {
    let (dir, game) = game_fixture("export-single-pak");
    let config = dir.join("config");
    let folder = game.join("Mods/my_mod");
    let data = folder.join("Data");
    std::fs::create_dir_all(data.join("Scripts")).unwrap();
    std::fs::write(
        folder.join("mod.manifest"),
        "<mod><modid>my_mod</modid><name>My Mod</name><version>1.0</version></mod>",
    )
    .unwrap();
    crate::pak::write_pak(
        &data.join("Tables.pak"),
        &[
            (
                "Libs/Tables/perk__my_mod.xml".to_owned(),
                br#"<database><perks><perk perk_id="p1" perk_name="P"/></perks></database>"#
                    .to_vec(),
            ),
            ("Scripts/from_tables.lua".to_owned(), b"-- tables".to_vec()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &data.join("extra.pak"),
        &[
            ("Scripts/from_extra.lua".to_owned(), b"-- extra".to_vec()),
            ("Objects/thing.mtl".to_owned(), b"<Material/>".to_vec()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &data.join("data.pak"),
        &[("Scripts/from_data.lua".to_owned(), b"-- data".to_vec())],
    )
    .unwrap();
    std::fs::write(data.join("Scripts/loose.lua"), "-- loose").unwrap();

    let m = load_mod(&folder);
    let options = ExportOptions {
        allow_incomplete_load: false,
        single_data_pak: true,
        pak_split_limit: None,
        loose_overrides_last: false,
    };
    let plan = export_plan_with_options(&m, game.to_str().unwrap(), &config, options);
    let write_names: Vec<String> = plan
        .writes
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        write_names,
        ["my_mod.pak"],
        "plan writes: {:?}",
        plan.writes
    );
    assert_eq!(plan.prunes.len(), 3, "plan prunes: {:?}", plan.prunes);

    let outcome = export_mod_with_options(&m, game.to_str().unwrap(), &config, options).unwrap();
    assert!(
        !outcome
            .warnings
            .iter()
            .any(|w| w.contains("single-Data-pak export left")),
        "{:?}",
        outcome.warnings
    );
    let paks: Vec<String> = std::fs::read_dir(&data)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    assert_eq!(paks, ["my_mod.pak"]);
    let entries = read_entries(&data.join("my_mod.pak")).unwrap();
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    for want in [
        "Libs/Tables/perk__my_mod.xml",
        "Scripts/from_tables.lua",
        "Scripts/from_extra.lua",
        "Objects/thing.mtl",
        "Scripts/from_data.lua",
        "Scripts/loose.lua",
    ] {
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case(want)),
            "missing {want}: {names:?}"
        );
    }
    // Second single export is stable: still exactly one pak.
    let m = load_mod(&folder);
    export_mod_with_options(&m, game.to_str().unwrap(), &config, options).unwrap();
    let paks: Vec<String> = std::fs::read_dir(&data)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    assert_eq!(paks, ["my_mod.pak"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pak entry snapshot of a mod folder: relative pak path
/// -> (inner path -> bytes), for byte-identical compares.
fn pak_snapshot(
    root: &Path,
) -> std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<u8>>> {
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    let mut snapshot = std::collections::BTreeMap::new();
    for file in files {
        if !file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
        {
            continue;
        }
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let entries = read_entries(&file)
            .unwrap()
            .into_iter()
            .map(|e| (e.name.to_lowercase(), e.data))
            .collect();
        snapshot.insert(rel, entries);
    }
    snapshot
}

fn rich_mod(folder: &Path) {
    std::fs::create_dir_all(folder.join("Data")).unwrap();
    std::fs::create_dir_all(folder.join("Localization")).unwrap();
    std::fs::write(
        folder.join("mod.manifest"),
        "<mod><modid>rich_mod</modid><name>Rich Mod</name><version>1.0</version></mod>",
    )
    .unwrap();
    crate::pak::write_pak(
        &folder.join("Data/Tables.pak"),
        &[
            (
                "Libs/Tables/perk__rich_mod.xml".into(),
                br#"<database><perks><perk perk_id="p1" perk_name="P"/></perks></database>"#
                    .to_vec(),
            ),
            (
                "Libs/UI/Textures/Icons/p1.dds".into(),
                b"DDS-icon-bytes".to_vec(),
            ),
            (
                "Libs/Tables/perk__rich_mod.tbl".into(),
                b"TBLPATCH".to_vec(),
            ),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &folder.join("Data/rich_mod.pak"),
        &[
            ("Scripts/Mods/rich.lua".into(), b"-- rich lua".to_vec()),
            ("Animations/rich.adb".into(), b"<adb/>".to_vec()),
            ("Objects/rich.mtl".into(), b"<Material/>".to_vec()),
            ("Objects/rich.ent".into(), b"<Entity/>".to_vec()),
            ("Sounds/rich.ogg".into(), b"OggS-rich".to_vec()),
            ("Sounds/rich.bank".into(), b"BANK".to_vec()),
            (
                "Libs/Config/profile.xml".into(),
                b"<profile><actionmap name=\"x\"/></profile>".to_vec(),
            ),
            ("Textures/rich.dds".into(), b"DDS-texture".to_vec()),
            ("Textures/rich.dds.1".into(), b"DDS-part1".to_vec()),
            ("Textures/rich.dds.2".into(), b"DDS-part2".to_vec()),
            ("Misc/blob.bin".into(), vec![0u8, 1, 2, 3, 255]),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &folder.join("Localization/English_xml.pak"),
        &[
            (
                "text_rich.xml".into(),
                b"<Table><Row><Cell>ui_rich</Cell><Cell>Rich</Cell><Cell>Rich</Cell></Row></Table>"
                    .to_vec(),
            ),
            ("notes.bin".into(), b"loc-notes".to_vec()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &folder.join("Localization/English.pak"),
        &[("Dialog/voice.ogg".into(), b"OggS-voice".to_vec())],
    )
    .unwrap();
}

#[test]
fn full_load_holds_carried_metadata_holds_nothing() {
    let (dir, game) = game_fixture("carried-load-levels");
    let folder = game.join("Mods/rich_mod");
    rich_mod(&folder);
    let meta = load_mod_metadata(&folder);
    assert!(meta.carried.is_empty(), "metadata scan must not hold bytes");
    assert!(meta.pak_bytes > 0 && meta.largest_pak.is_some());
    let full = load_mod(&folder);
    let dests: Vec<&str> = full.carried.iter().map(|e| e.dest.as_str()).collect();
    for want in [
        "Data/Scripts/Mods/rich.lua",
        "Data/Animations/rich.adb",
        "Data/Textures/rich.dds",
        "Data/Textures/rich.dds.1",
        "Data/Sounds/rich.bank",
        "Data/Libs/Tables/perk__rich_mod.tbl",
        "Localization/notes.bin",
        "Localization/Dialog/voice.ogg",
    ] {
        assert!(dests.contains(&want), "missing carried {want}: {dests:?}");
    }
    // Pool-represented entries are not held twice.
    assert!(
        !dests.iter().any(|d| d.contains("perk__rich_mod.xml")),
        "{dests:?}"
    );
    assert!(
        !dests.iter().any(|d| d.contains("text_rich.xml")),
        "{dests:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_as_after_source_deleted_matches_pre_delete() {
    let (dir, game) = game_fixture("carried-export-deleted");
    let config = dir.join("config");
    let folder = game.join("Mods/rich_mod");
    rich_mod(&folder);
    let m = load_mod(&folder);
    let before_dest = dir.join("before/rich_mod");
    export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &before_dest,
        ExportOptions::default(),
    )
    .unwrap();
    let before = pak_snapshot(&before_dest);
    assert!(!before.is_empty());

    // The reported shape: folder deleted while loaded.
    std::fs::remove_dir_all(&folder).unwrap();
    let after_dest = dir.join("after/rich_mod");
    let outcome = export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &after_dest,
        ExportOptions::default(),
    )
    .unwrap();
    assert!(
        outcome
            .warnings
            .iter()
            .any(|w| w.contains("exporting the mod from memory")),
        "{:?}",
        outcome.warnings
    );
    assert_eq!(pak_snapshot(&after_dest), before);

    // Single-Data-pak variant from memory too.
    let single = ExportOptions {
        allow_incomplete_load: false,
        single_data_pak: true,
        pak_split_limit: None,
        loose_overrides_last: false,
    };
    let single_dest = dir.join("single/rich_mod");
    export_mod_as(&m, game.to_str().unwrap(), &config, &single_dest, single).unwrap();
    let snapshot = pak_snapshot(&single_dest);
    let data_paks: Vec<&String> = snapshot
        .keys()
        .filter(|k| k.to_lowercase().starts_with("data/"))
        .collect();
    assert_eq!(data_paks, ["Data/rich_mod.pak"]);
    let entries = &snapshot["Data/rich_mod.pak"];
    for want in [
        "textures/rich.dds",
        "scripts/mods/rich.lua",
        "animations/rich.adb",
        "misc/blob.bin",
    ] {
        assert!(
            entries.contains_key(want),
            "missing {want}: {:?}",
            entries.keys().collect::<Vec<_>>()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Loose-rich mod: every loose shape export handles
/// (packable Data, generated collision, excluded binary,
/// language-folder tables represented + not, Dialog
/// voice, notes, root files, starting-items sidecar).
fn loose_rich_mod(folder: &Path) {
    rich_mod(folder);
    let write = |rel: &str, bytes: &[u8]| {
        let path = folder.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    write("Data/Scripts/Mods/loose.lua", b"-- loose lua");
    write("Data/Textures/loose.dds", b"DDS-loose");
    write("Data/Textures/loose.dds.1", b"DDS-loose-part");
    write(
        "Data/Objects/loose.mtl",
        b"<Material Name=\"loose\" Shader=\"Illum\"/>",
    );
    write("Data/Animations/loose.adb", b"<AnimDB/>");
    write("Data/Sounds/loose.ogg", b"OggS-loose");
    write("Data/Entities/Loose.ent", b"<Entity Name=\"Loose\"/>");
    write(
        "Data/Libs/Tables/perk__rich_mod.xml",
        br#"<database><perks><perk perk_id="stale"/></perks></database>"#,
    );
    write("Data/Libs/Tables/binary__rich_mod.tbl", b"TBLBINARY");
    write(
        "Localization/English_xml/extra.xml",
        b"<Table><Row><Cell>ui_extra</Cell><Cell>Extra</Cell><Cell>Extra</Cell></Row></Table>",
    );
    write(
        "Localization/English_xml/represented.xml",
        b"<Table><Row><Cell>ui_rich</Cell><Cell>Rich</Cell><Cell>Rich</Cell></Row></Table>",
    );
    write("Localization/English/Dialog/line.ogg", b"OggS-line");
    write("Localization/notes.txt", b"translator notes");
    write("README.txt", b"readme");
    write("mod.xml", b"<mod/>");
    write("modforge-starting-items.txt", b"apple\n");
}

fn tree_snapshot(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    files
        .iter()
        .map(|file| {
            (
                file.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                std::fs::read(file).unwrap(),
            )
        })
        .collect()
}

#[test]
fn loose_hold_delete_export_as_byte_identical_and_kinds_list() {
    let (dir, game) = game_fixture("loose-hold-delete");
    let config = dir.join("config");
    let folder = game.join("Mods/rich_mod");
    loose_rich_mod(&folder);
    let meta = load_mod_metadata(&folder);
    assert!(meta.held_loose.is_empty(), "metadata holds no loose bytes");
    assert!(meta.loose_bytes > 0 && meta.largest_loose.is_some());
    let m = load_mod(&folder);
    let held: Vec<&str> = m.held_loose.iter().map(|h| h.dest.as_str()).collect();
    for want in [
        "Data/Scripts/Mods/loose.lua",
        "Data/Textures/loose.dds.1",
        "Localization/English/Dialog/line.ogg",
        "README.txt",
    ] {
        assert!(held.contains(&want), "missing held {want}: {held:?}");
    }
    assert!(
        !held
            .iter()
            .any(|d| crate::util::ends_with_ignore_case(d, ".pak") || *d == "mod.manifest"),
        "paks/manifest are not held loose: {held:?}"
    );

    let before_dest = dir.join("before/rich_mod");
    export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &before_dest,
        ExportOptions::default(),
    )
    .unwrap();
    let before = tree_snapshot(&before_dest);
    assert!(
        before.contains_key("Data/data.pak"),
        "{:?}",
        before.keys().collect::<Vec<_>>()
    );
    assert!(before.contains_key("README.txt"));

    // Delete the folder: export-as from held bytes must
    // reproduce the pre-delete destination byte for byte
    // (pak files included — write_pak sorts entries).
    std::fs::remove_dir_all(&folder).unwrap();
    let after_dest = dir.join("after/rich_mod");
    let outcome = export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &after_dest,
        ExportOptions::default(),
    )
    .unwrap();
    assert!(
        outcome
            .warnings
            .iter()
            .any(|w| w.contains("loose files held")),
        "{:?}",
        outcome.warnings
    );
    let after = tree_snapshot(&after_dest);
    let only_after: Vec<_> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let only_before: Vec<_> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    let differing: Vec<_> = after
        .iter()
        .filter(|(k, v)| before.get(*k).is_some_and(|b| b != *v))
        .map(|(k, _)| k)
        .collect();
    assert!(
        only_after.is_empty() && only_before.is_empty() && differing.is_empty(),
        "only_after={only_after:?} only_before={only_before:?} differing={differing:?}"
    );

    // Browser kinds list from held bytes with disk gone.
    let snap = crate::held_kinds::HeldSnapshot::of(&m);
    let (files, skipped) = crate::files::collect_file_index(&folder);
    assert_eq!(skipped, 1, "disk collector sees the missing folder");
    let files = crate::held_kinds::merge_held_files(files, &snap);
    let inners: Vec<&str> = files.iter().map(|f| f.inner.as_str()).collect();
    for want in [
        "Scripts/Mods/loose.lua",
        "Textures/loose.dds",
        "Localization/English/Dialog/line.ogg",
        "README.txt",
    ] {
        assert!(inners.contains(&want), "files missing {want}: {inners:?}");
    }
    let loose_dds = files
        .iter()
        .find(|f| f.inner == "Textures/loose.dds")
        .unwrap();
    assert_eq!(crate::files::read_indexed(loose_dds).unwrap(), b"DDS-loose");
    let (materials, _) = crate::held_kinds::merge_held_materials(Vec::new(), &snap);
    assert!(
        materials.iter().any(|e| e.inner == "Objects/loose.mtl"),
        "{:?}",
        materials.iter().map(|e| &e.inner).collect::<Vec<_>>()
    );
    let (adbs, _) = crate::held_kinds::merge_held_adbs(Vec::new(), &snap);
    assert!(
        adbs.iter().any(|e| e.inner == "Animations/loose.adb"),
        "{:?}",
        adbs.iter().map(|e| &e.inner).collect::<Vec<_>>()
    );
    let audio = crate::held_kinds::merge_held_audio(Vec::new(), &snap);
    assert!(
        audio
            .iter()
            .any(|e| e.inner == "Localization/English/Dialog/line.ogg"),
        "{:?}",
        audio.iter().map(|e| &e.inner).collect::<Vec<_>>()
    );
    assert!(audio.iter().any(|e| e.inner == "Data/Sounds/loose.ogg"));
    let scripts = crate::held_kinds::merge_held_scripts(Vec::new(), &snap);
    let loose_lua = scripts
        .iter()
        .find(|s| s.inner == "Scripts/Mods/loose.lua")
        .expect("held loose script lists");
    assert_eq!(loose_lua.read().unwrap(), "-- loose lua");
    let entities = crate::held_kinds::merge_held_entities(Vec::new(), &snap);
    assert!(entities.iter().any(|e| e.name == "Loose"), "{entities:?}");

    // Disk present again: held rows never duplicate disk.
    loose_rich_mod(&folder);
    let (files, _) = crate::files::collect_file_index(&folder);
    let merged = crate::held_kinds::merge_held_files(files.clone(), &snap);
    let extras: Vec<_> = merged[files.len()..]
        .iter()
        .map(|f| (f.inner.clone(), f.source.clone()))
        .collect();
    assert_eq!(
        merged.len(),
        files.len(),
        "disk wins, no held duplicates: {extras:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ensure_metadata_with_deleted_folder_warns_and_export_refuses() {
    let (dir, game) = game_fixture("carried-ensure-deleted");
    let config = dir.join("config");
    let folder = game.join("Mods/rich_mod");
    rich_mod(&folder);
    let mut m = load_mod_metadata(&folder);
    std::fs::remove_dir_all(&folder).unwrap();
    m.ensure_content_loaded(IconLoading::All);
    assert!(m.is_metadata(), "must not silently mark Full");
    assert!(
        m.load_warnings
            .iter()
            .any(|w| w.contains("no longer exists")),
        "{:?}",
        m.load_warnings
    );
    let err = export_mod(&m, game.to_str().unwrap(), &config).unwrap_err();
    assert!(err.to_string().contains("not loaded into memory"), "{err}");
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.contains("export will refuse")),
        "{:?}",
        plan.warnings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn size_guards_thresholds_and_checked_load() {
    // Warning boundary: exactly 100 MiB silent, one byte over warns.
    let at = Some(("big.pak".to_owned(), LARGE_PAK_BYTES));
    assert!(large_pak_warning(&at).is_none());
    let over = Some(("big.pak".to_owned(), LARGE_PAK_BYTES + 1));
    let warning = large_pak_warning(&over).unwrap();
    assert!(
        warning.contains("big.pak") && warning.contains("100.0 MiB"),
        "{warning}"
    );
    assert_eq!(format_bytes(HUGE_MOD_BYTES), "1.00 GiB");

    // Over-limit refusal without creating a 1 GiB fixture:
    // a metadata mod with recorded totals over the limit.
    let (dir, game) = game_fixture("carried-size-guard");
    let folder = game.join("Mods/rich_mod");
    rich_mod(&folder);
    let mut m = load_mod_metadata(&folder);
    m.pak_bytes = HUGE_MOD_BYTES + 1;
    m.largest_pak = Some(("rich_mod.pak".into(), HUGE_MOD_BYTES + 1));
    let err = m
        .ensure_content_loaded_checked(IconLoading::All)
        .unwrap_err();
    assert_eq!(err.pak_bytes, HUGE_MOD_BYTES + 1);
    assert!(m.is_metadata() && m.carried.is_empty());
    assert!(err.to_string().contains("rich_mod.pak"), "{err}");
    // Loose bytes count toward the same guard.
    let mut loose_huge = load_mod_metadata(&folder);
    loose_huge.pak_bytes = 0;
    loose_huge.loose_bytes = HUGE_MOD_BYTES + 1;
    loose_huge.largest_loose = Some(("Data/big.bin".into(), HUGE_MOD_BYTES + 1));
    let err = loose_huge
        .ensure_content_loaded_checked(IconLoading::All)
        .unwrap_err();
    assert_eq!(err.load_bytes(), HUGE_MOD_BYTES + 1);
    assert!(err.to_string().contains("Data/big.bin"), "{err}");
    assert!(large_loose_warning(&loose_huge.largest_loose).is_some());
    // Confirmed: loads.
    m.allow_large_load = true;
    m.ensure_content_loaded_checked(IconLoading::All).unwrap();
    assert!(!m.is_metadata() && !m.carried.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// automatic_greetings -> auto_greeting (real artifact
/// 2026-12-24): export-as regenerated the storm under the
/// old suffix (never loads) and split the quest XMLs into
/// a second, old-named Data pak. One pak, renamed outer
/// storm file only (contexts + source path untouched),
/// quests byte-identical.
#[test]
fn export_as_renames_storm_and_folds_old_stem_pak() {
    let (dir, game) = game_fixture("export-as-storm-rename");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/automatic_greetings");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>Automatic Greetings</name><modid>auto_greeting</modid><version>1.0</version></info></kcd_mod>",
    )
    .unwrap();
    let quests: Vec<(String, Vec<u8>)> = (0..5)
        .map(|i| {
            (
                format!("Quests/Final/Barbora/open_world/reakce/quest_{i}/quest_{i}.xml"),
                format!("<quest id=\"q{i}\"><objective/></quest>").into_bytes(),
            )
        })
        .collect();
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        (
            "libs/Storm/storm__automatic_greetings.xml".into(),
            br#"<?xml version="1.0"?><storm><tasks><task name="contexts" class="contexts"><source path="contexts\automatic_greetings.xml" /></task></tasks></storm>"#
                .to_vec(),
        ),
        (
            "libs/Storm/contexts/automatic_greetings.xml".into(),
            br#"<?xml version="1.0"?><storm><rules><rule name="automatic_greetings_enable_human_chat"><selectors><isHuman /></selectors><operations><addContext name="crime_alwaysGreetPlayerWithChat" /></operations></rule></rules></storm>"#
                .to_vec(),
        ),
    ];
    entries.extend(quests.iter().cloned());
    crate::pak::write_pak(&mod_dir.join("Data/automatic_greetings.pak"), &entries).unwrap();

    // Validate warns on the original shape.
    let report = crate::validate::validate_mod_folder(&mod_dir).unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == crate::validate::FindingKind::StormSuffixMismatch),
        "{:?}",
        report.findings
    );

    let m = load_mod(&mod_dir);
    let dest = dir.join("elsewhere/auto_greeting");
    export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &dest,
        ExportOptions::default(),
    )
    .unwrap();

    let data_paks: Vec<PathBuf> = std::fs::read_dir(dest.join("Data"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "pak"))
        .collect();
    assert_eq!(data_paks, [dest.join("Data/auto_greeting.pak")]);
    let exported = read_entries(&data_paks[0]).unwrap();
    let by_name: std::collections::HashMap<String, Vec<u8>> = exported
        .into_iter()
        .map(|e| (e.name.to_lowercase(), e.data))
        .collect();
    let storm = String::from_utf8(by_name["libs/storm/storm__auto_greeting.xml"].clone()).unwrap();
    // Source path still points at the unrenamed contexts file.
    assert!(
        storm.contains(r#"path="contexts\automatic_greetings.xml""#),
        "{storm}"
    );
    let contexts =
        String::from_utf8(by_name["libs/storm/contexts/automatic_greetings.xml"].clone()).unwrap();
    // Rule names are identifiers: untouched.
    assert!(
        contexts.contains("automatic_greetings_enable_human_chat"),
        "{contexts}"
    );
    assert!(
        !by_name.contains_key("libs/storm/storm__automatic_greetings.xml"),
        "{:?}",
        by_name.keys().collect::<Vec<_>>()
    );
    for (name, data) in &quests {
        assert_eq!(&by_name[&name.to_lowercase()], data, "{name}");
    }
    // Exported shape validates silent on storm suffix.
    let report = crate::validate::validate_mod_folder(&dest).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == crate::validate::FindingKind::StormSuffixMismatch),
        "{:?}",
        report.findings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// In-place export after a modid rename folds the old pak
/// into `<modid>.pak` and prunes the old one, instead of
/// leaving a shadowing pair.
#[test]
fn export_in_place_rename_prunes_old_stem_pak() {
    let (dir, game) = game_fixture("export-rename-prune");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/automatic_greetings");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>Automatic Greetings</name><modid>auto_greeting</modid><version>1.0</version></info></kcd_mod>",
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Data/automatic_greetings.pak"),
        &[
            (
                "libs/Storm/storm__automatic_greetings.xml".into(),
                br#"<storm><tasks><task name="contexts" class="contexts"><source path="contexts\automatic_greetings.xml" /></task></tasks></storm>"#
                    .to_vec(),
            ),
            (
                "libs/Storm/contexts/automatic_greetings.xml".into(),
                br#"<storm><rules><rule name="r"><selectors/><operations/></rule></rules></storm>"#
                    .to_vec(),
            ),
            (
                "Quests/q.xml".into(),
                b"<quest id=\"q\"/>".to_vec(),
            ),
            // Genuinely foreign stem in the same folder stays.
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Data/data.pak"),
        &[("Scripts/loose.lua".into(), b"print(1)".to_vec())],
    )
    .unwrap();
    let m = load_mod(&mod_dir);
    let plan = export_plan(&m, game.to_str().unwrap(), &config);
    assert!(
        plan.prunes
            .contains(&mod_dir.join("Data/automatic_greetings.pak")),
        "plan prunes: {:?}",
        plan.prunes
    );
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(!mod_dir.join("Data/automatic_greetings.pak").exists());
    let exported = read_entries(&mod_dir.join("Data/auto_greeting.pak")).unwrap();
    let names: Vec<String> = exported.iter().map(|e| e.name.to_lowercase()).collect();
    assert!(
        names.contains(&"libs/storm/storm__auto_greeting.xml".to_owned()),
        "{names:?}"
    );
    assert!(names.contains(&"quests/q.xml".to_owned()), "{names:?}");
    // Foreign data.pak preserved.
    assert!(mod_dir.join("Data/data.pak").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn patch_tbl_shadows_rename_on_export_and_export_as() {
    let (dir, game) = game_fixture("tbl-rename-export");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    let tables = mod_dir.join("Data/Libs/Tables/rpg");
    std::fs::create_dir_all(&tables).unwrap();
    // Carried in a pak under old suffixes (big_perks shape)
    // plus a loose binary patch .tbl.
    crate::pak::write_pak(
        &mod_dir.join("Data/old.pak"),
        &[
            (
                "Libs/Tables/rpg/perk__merged_mod_aqmltcvt.tbl".into(),
                Vec::new(),
            ),
            (
                "Libs/Tables/rpg/buff__merged_mod_aqmltcvt.tbl".into(),
                b"binary-buff".to_vec(),
            ),
            ("Libs/Tables/rpg/perk.tbl".into(), b"vanilla".to_vec()),
        ],
    )
    .unwrap();
    std::fs::write(tables.join("skill__old_mod.tbl"), b"binary-skill").unwrap();
    let mut m = my_mod();
    m.source_folder = Some(mod_dir.clone());
    let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        outcome
            .warnings
            .iter()
            .any(|w| w.contains("patch .tbl") && w.contains("perk__my_mod.tbl")),
        "{:?}",
        outcome.warnings
    );
    let entries = read_entries(&mod_dir.join("Data/old.pak")).unwrap();
    let by_name: std::collections::HashMap<&str, &[u8]> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.data.as_slice()))
        .collect();
    assert!(
        by_name.contains_key("Libs/Tables/rpg/perk__my_mod.tbl"),
        "{by_name:?}"
    );
    assert_eq!(
        by_name.get("Libs/Tables/rpg/buff__my_mod.tbl"),
        Some(&b"binary-buff".as_slice())
    );
    assert!(
        !by_name.keys().any(|n| n.contains("merged_mod_aqmltcvt")),
        "{by_name:?}"
    );
    // Vanilla-named binary .tbl carries verbatim, unrenamed.
    assert_eq!(
        by_name.get("Libs/Tables/rpg/perk.tbl"),
        Some(&b"vanilla".as_slice())
    );
    // Loose binary patch .tbl renamed in place.
    assert_eq!(
        std::fs::read(tables.join("skill__my_mod.tbl")).unwrap(),
        b"binary-skill"
    );
    assert!(!tables.join("skill__old_mod.tbl").exists());

    // Export-as to a fresh folder renames the same way.
    let dest = dir.join("elsewhere/my_mod_copy");
    export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &dest,
        ExportOptions::default(),
    )
    .unwrap();
    let mut names: Vec<String> = Vec::new();
    let mut tree = Vec::new();
    crate::pak::collect_files(&dest, &mut tree);
    for pak in
        std::fs::read_dir(dest.join("Data")).unwrap_or_else(|e| panic!("dest tree {tree:?}: {e}"))
    {
        let pak = pak.unwrap().path();
        if pak.extension().is_some_and(|e| e == "pak") {
            names.extend(read_entries(&pak).unwrap().into_iter().map(|e| e.name));
        }
    }
    assert!(
        names
            .iter()
            .any(|n| n == "Libs/Tables/rpg/perk__my_mod.tbl"),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n.contains("merged_mod_aqmltcvt")),
        "{names:?}"
    );
    assert!(
        dest.join("Data/Libs/Tables/rpg/skill__my_mod.tbl").exists(),
        "loose binary .tbl carried renamed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn template_rows_and_entry_lua_on_rename_export() {
    // Single-mod shape of nukuhack's merged_perks bugs:
    // template rows must not stage `_dup` paks, and a
    // modid rename must rename the entry Lua (the game
    // auto-runs only Scripts/Mods/<modid>.lua).
    let (dir, game) = game_fixture("template-lua-export");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/some_folder");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<mod><modid>old_perks</modid><name>Old</name><version>1.0</version></mod>",
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Data/old_perks.pak"),
        &[
            (
                "Libs/Tables/rpg/perk__old_perks.xml".into(),
                b"<database><perks><perk perk_id=\"p1\" perk_name=\"real\"/>\
                  <perk perk_id=\"\" perk_name=\"\"/><perk perk_id=\"\"/></perks></database>"
                    .to_vec(),
            ),
            (
                "Libs/Tables/rpg/perk_companion__old_perks.xml".into(),
                b"<database><perk_companions>\
                  <perk_companion companion_type_id=\"\" forward_perk_id=\"\" perk_id=\"\"/>\
                  </perk_companions></database>"
                    .to_vec(),
            ),
            ("Scripts/Mods/old_perks.lua".into(), b"-- entry\n".to_vec()),
            (
                "Scripts/Mods/old_perks_extra.lua".into(),
                b"-- sibling\n".to_vec(),
            ),
        ],
    )
    .unwrap();
    let mut m = load_mod(&mod_dir);
    assert_eq!(m.items.len(), 1, "templates dropped at load");
    assert!(
        m.load_warnings
            .iter()
            .any(|w| w.contains("3 empty-id template rows ignored")),
        "{:?}",
        m.load_warnings
    );
    // In-memory template (editor path): export filters it
    // too, counted in the outcome warnings.
    let entry = ItemEntry::by_class("Perk").unwrap();
    for _ in 0..2 {
        m.items.push(ModItem::with_attributes(
            entry,
            "",
            "old_perks.pak:Libs/Tables/rpg/perk__old_perks.xml",
            vec![Attribute::string("perk_id", "")],
        ));
    }
    m.id = "new_perks".into();
    let dest = dir.join("elsewhere/new_perks");
    let outcome = export_mod_as(
        &m,
        game.to_str().unwrap(),
        &config,
        &dest,
        ExportOptions::default(),
    )
    .unwrap();
    assert!(
        outcome
            .warnings
            .iter()
            .any(|w| w.contains("2 empty-id template rows ignored")),
        "{:?}",
        outcome.warnings
    );
    let mut pak_names: Vec<String> = Vec::new();
    let mut entry_names: Vec<String> = Vec::new();
    for pak in std::fs::read_dir(dest.join("Data")).unwrap() {
        let pak = pak.unwrap().path();
        if pak.extension().is_some_and(|e| e == "pak") {
            pak_names.push(pak.file_name().unwrap().to_string_lossy().into_owned());
            entry_names.extend(read_entries(&pak).unwrap().into_iter().map(|e| e.name));
        }
    }
    assert!(
        !pak_names.iter().any(|n| n.contains("_dup")),
        "no _dup paks: {pak_names:?}"
    );
    assert!(
        entry_names
            .iter()
            .any(|n| n == "Scripts/Mods/new_perks.lua"),
        "entry renamed: {entry_names:?}"
    );
    assert!(
        !entry_names
            .iter()
            .any(|n| n == "Scripts/Mods/old_perks.lua"),
        "old entry gone: {entry_names:?}"
    );
    assert!(
        entry_names
            .iter()
            .any(|n| n == "Scripts/Mods/old_perks_extra.lua"),
        "sibling untouched: {entry_names:?}"
    );
    assert!(
        !entry_names.iter().any(|n| n.contains("perk_companion__")),
        "template-only table absent: {entry_names:?}"
    );
    let report = crate::validate::validate_mod_folder(&dest).unwrap();
    assert!(
        !report.findings.iter().any(|f| matches!(
            f.kind,
            crate::validate::FindingKind::MissingLuaEntryPoint
                | crate::validate::FindingKind::DummyEmptyIdRow
        )),
        "{:?}",
        report.findings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn count_items_in_root_matches_read_and_dedupe() {
    use super::items::{count_items_in_root, dedupe_items, read_items_from_root, GenericItems};
    let shapes: &[(&str, &str)] = &[
        (
            "Libs/Tables/perk.xml",
            r#"<database><perks><perk perk_id="p1"/><perk perk_id="p1"/><perk perk_id="p2"/><perk perk_id=""/><perk/></perks></database>"#,
        ),
        (
            "Libs/Tables/custom.xml",
            r#"<database><things><thing guid="g1"/><thing guid="g1"/><thing thing_id="t1"/><thing name="n1"/><thing/></things></database>"#,
        ),
        (
            "Libs/Config/profile.xml",
            r#"<profile><bindings><bind key="a"/></bindings></profile>"#,
        ),
        (
            "Libs/Tables/profile.xml",
            r#"<profile><bindings><bind key="a"/><bind key="a"/><bind key="b"/></bindings></profile>"#,
        ),
        ("Libs/Tables/perk.xml", r#"<perk perk_id="solo"/>"#),
        ("Libs/Tables/perk.xml", r"<perk/>"),
        ("x.xml", r"<database/>"),
    ];
    for (name, xml) in shapes {
        let root = crate::xml::parse_str(xml).unwrap();
        let path = ItemPath::new(None, name);
        let mut items = Vec::new();
        read_items_from_root(&root, &path, &mut items, GenericItems::Include);
        let expected = dedupe_items(items).len();
        assert_eq!(count_items_in_root(&root, &path), expected, "{name} {xml}");
    }
}

#[test]
fn pak_split_parts_deterministic_and_oversize_named() {
    let (dir, game) = game_fixture("export-pak-split");
    let config = dir.join("config");
    let folder = game.join("Mods/my_mod");
    let data = folder.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    // Stored (incompressible-ish) entries: 3 x 4000 bytes
    // + one 9000-byte entry over a 6000 limit.
    let blob = |seed: u8, n: usize| -> Vec<u8> {
        (0..n).map(|i| seed.wrapping_add((i % 251) as u8)).collect()
    };
    let pak = data.join("my_mod.pak");
    crate::pak::write_pak(
        &pak,
        &[
            ("Libs/b.ogg".to_owned(), blob(2, 4000)),
            ("Libs/a.ogg".to_owned(), blob(1, 4000)),
            ("Libs/big.ogg".to_owned(), blob(3, 9000)),
            ("Libs/c.ogg".to_owned(), blob(4, 4000)),
        ],
    )
    .unwrap();
    let m = my_mod();
    let mut exported = vec![pak.clone()];
    let mut warnings = Vec::new();
    split_oversize_data_paks(&m, &folder, &config, 6000, &mut exported, &mut warnings).unwrap();
    assert!(!pak.exists(), "unsplit pak replaced");
    let names: Vec<String> = exported
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "my_mod-part0.pak",
            "my_mod-part1.pak",
            "my_mod-part2.pak",
            "my_mod-part3.pak"
        ],
        "{warnings:?}"
    );
    // Deterministic entry order a, b, big, c.
    let first = read_entries(&exported[0]).unwrap();
    assert_eq!(first[0].name, "Libs/a.ogg");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("Libs/big.ogg") && w.contains("over")),
        "{warnings:?}"
    );
    // A foreign part file is never clobbered.
    let pak2 = data.join("other.pak");
    crate::pak::write_pak(
        &pak2,
        &[
            ("Libs/a.ogg".to_owned(), blob(1, 4000)),
            ("Libs/b.ogg".to_owned(), blob(2, 4000)),
        ],
    )
    .unwrap();
    std::fs::write(data.join("other-part0.pak"), b"foreign").unwrap();
    let mut exported = vec![pak2.clone()];
    let mut warnings = Vec::new();
    split_oversize_data_paks(&m, &folder, &config, 6000, &mut exported, &mut warnings).unwrap();
    assert!(pak2.exists(), "unsplit kept when part would clobber");
    assert_eq!(
        std::fs::read(data.join("other-part0.pak")).unwrap(),
        b"foreign"
    );
    assert!(
        warnings.iter().any(|w| w.contains("refusing")),
        "{warnings:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn table_trivia_single_file_export_patches_source() {
    // Stage 4: rows loaded from one table file export by
    // patching that document — root/group attrs, non-row
    // children, comments, row order and verbatim numbers
    // survive; only the edited attribute changes, and no
    // lossy warning claims otherwise.
    let (dir, game) = game_fixture("table-trivia");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    let data = mod_dir.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid><version>1.0</version></info><supports><version>1.*</version></supports></kcd_mod>",
    )
    .unwrap();
    let source = "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\r\n<!-- hand tuned -->\r\n<database name=\"custom\" xmlns:xsi=\"urn:x\">\r\n\t<perks version=\"7\" custom=\"kept\">\r\n\t\t<!-- zeta first -->\r\n\t\t<perk perk_id=\"zeta\" perk_name=\"Z\" weight=\"1.50\"/>\r\n\t\t<perk perk_id=\"alpha\" perk_name=\"A\" weight=\"2.500\"/>\r\n\t</perks>\r\n\t<note>non-row</note>\r\n</database>\r\n";
    crate::pak::write_pak(
        &data.join("my_mod.pak"),
        &[(
            "Libs/Tables/rpg/perk__my_mod.xml".to_owned(),
            source.as_bytes().to_vec(),
        )],
    )
    .unwrap();
    let mut m = load_mod(&mod_dir);
    assert_eq!(m.items.len(), 2, "{:?}", m.load_warnings);
    assert_eq!(m.table_trivia.len(), 1);
    // Unedited export is byte-identical.
    let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        outcome.lossy_warnings.is_empty(),
        "{:?}",
        outcome.lossy_warnings
    );
    let entries = read_entries(&data.join("my_mod.pak")).unwrap();
    let entry = entries
        .iter()
        .find(|e| e.name.ends_with("perk__my_mod.xml"))
        .unwrap();
    assert_eq!(entry.data, source.as_bytes());
    // Edit one attribute; everything else stays authored.
    let zeta = m.items.iter_mut().find(|i| i.id == "zeta").unwrap();
    for attr in zeta.attributes_mut().unwrap() {
        if attr.name == "perk_name" {
            attr.value = crate::model::AttrValue::Str("Z2".to_owned());
        }
    }
    let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        outcome.lossy_warnings.is_empty(),
        "{:?}",
        outcome.lossy_warnings
    );
    let entries = read_entries(&data.join("my_mod.pak")).unwrap();
    let text = String::from_utf8(
        entries
            .iter()
            .find(|e| e.name.ends_with("perk__my_mod.xml"))
            .unwrap()
            .data
            .clone(),
    )
    .unwrap();
    assert_eq!(text, source.replace("perk_name=\"Z\"", "perk_name=\"Z2\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn table_trivia_duplicate_rows_split_documented() {
    // Duplicate-id rows in one source file: the first
    // occurrence patches the source document (extra slot
    // removed, comment kept), the extra stages canonical
    // into the `_dup` pak — trivia is per file, the split
    // file has no source document of its own.
    let (dir, game) = game_fixture("table-trivia-dup");
    let mod_dir = game.join("Mods/my_mod");
    let data = mod_dir.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid><version>1.0</version></info><supports><version>1.*</version></supports></kcd_mod>",
    )
    .unwrap();
    let source = "<database><perks version=\"1\">\n<!-- first --><perk perk_id=\"p1\" perk_name=\"one\"/>\n<!-- extra --><perk perk_id=\"p1\" perk_name=\"two\"/>\n</perks></database>\n";
    crate::pak::write_pak(
        &data.join("my_mod.pak"),
        &[(
            "Libs/Tables/rpg/perk__my_mod.xml".to_owned(),
            source.as_bytes().to_vec(),
        )],
    )
    .unwrap();
    let m = load_mod(&mod_dir);
    assert_eq!(m.items.len(), 2);
    write_mod_items(&m, game.to_str().unwrap()).unwrap();
    let stage = data.join("_stage");
    let main =
        std::fs::read_to_string(stage.join("my_mod/Libs/Tables/rpg/perk__my_mod.xml")).unwrap();
    assert!(main.contains("<!-- first -->"), "{main}");
    assert!(main.contains("<!-- extra -->"), "comment kept: {main}");
    assert!(main.contains("perk_name=\"one\""), "{main}");
    assert!(!main.contains("perk_name=\"two\""), "{main}");
    let dup = std::fs::read_to_string(stage.join("my_mod_dup2/Libs/Tables/rpg/perk__my_mod.xml"))
        .unwrap();
    assert!(dup.contains("perk_name=\"two\""), "{dup}");
    assert!(!dup.contains("<!--"), "dup file canonical: {dup}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn localization_trivia_edited_export_patches_source() {
    // Stage 4: a single-source localization table exports
    // by patching the source document into the generated
    // text__<mod>.xml — comment, row order and unused
    // cells survive, no lossy warning.
    let (dir, game) = game_fixture("loc-trivia");
    let config = dir.join("config");
    let mod_dir = game.join("Mods/my_mod");
    let loc = mod_dir.join("Localization");
    std::fs::create_dir_all(&loc).unwrap();
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid><version>1.0</version></info><supports><version>1.*</version></supports></kcd_mod>",
    )
    .unwrap();
    let source = "<Table>\n<!-- hand strings -->\n<Row><Cell>zeta</Cell><Cell>unused</Cell><Cell>Z</Cell></Row>\n<Row><Cell>alpha</Cell><Cell>unused</Cell><Cell>A</Cell></Row>\n</Table>\n";
    crate::pak::write_pak(
        &loc.join("English_xml.pak"),
        &[("text_hand.xml".to_owned(), source.as_bytes().to_vec())],
    )
    .unwrap();
    let mut m = load_mod(&mod_dir);
    assert!(m.localization_trivia.contains_key(&Language::ENGLISH));
    m.localizations
        .get_mut(&Language::ENGLISH)
        .unwrap()
        .insert("zeta".to_owned(), "Z2".to_owned());
    let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(
        outcome.lossy_warnings.is_empty(),
        "{:?}",
        outcome.lossy_warnings
    );
    let entries = read_entries(&loc.join("English_xml.pak")).unwrap();
    let generated = entries
        .iter()
        .find(|e| e.name.ends_with("text__my_mod.xml"))
        .unwrap();
    assert_eq!(
        generated.data,
        source
            .replace("<Cell>Z</Cell>", "<Cell>Z2</Cell>")
            .as_bytes()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loose_overrides_last_packs_zzz_and_toggles_back() {
    let (dir, game) = game_fixture("zzz-loose");
    let config = dir.join("config");
    let loose = game.join("Mods/my_mod/Data/Scripts/loose.lua");
    std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
    std::fs::write(&loose, b"print(1)").unwrap();
    let m = my_mod();
    let zzz = ExportOptions {
        loose_overrides_last: true,
        ..ExportOptions::default()
    };
    // Plan names the zzz pak + honest inference warning.
    let plan = export_plan_with_options(&m, game.to_str().unwrap(), &config, zzz);
    assert!(
        plan.writes
            .contains(&game.join("Mods/my_mod/Data/zzz_my_mod_loose.pak")),
        "{:?}",
        plan.writes
    );
    assert!(
        plan.warnings.iter().any(|w| w.contains("unproven")),
        "{:?}",
        plan.warnings
    );
    export_mod_with_options(&m, game.to_str().unwrap(), &config, zzz).unwrap();
    assert!(!game.join("Mods/my_mod/Data/data.pak").exists());
    let entries = read_entries(&game.join("Mods/my_mod/Data/zzz_my_mod_loose.pak")).unwrap();
    assert!(entries.iter().any(|e| e.name == "Scripts/loose.lua"));
    // Re-export with the option off and a new loose file:
    // zzz entries carry into data.pak, zzz prunes — the
    // toggle never ships both copies racing.
    std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
    std::fs::write(&loose, b"print(2)").unwrap();
    export_mod(&m, game.to_str().unwrap(), &config).unwrap();
    assert!(!game.join("Mods/my_mod/Data/zzz_my_mod_loose.pak").exists());
    let entries = read_entries(&game.join("Mods/my_mod/Data/data.pak")).unwrap();
    let script = entries
        .iter()
        .find(|e| e.name == "Scripts/loose.lua")
        .expect("loose script carried");
    assert_eq!(script.data, b"print(2)");
    // On again with no loose files: existing data.pak is
    // the loose pak and renames to the zzz form.
    export_mod_with_options(&m, game.to_str().unwrap(), &config, zzz).unwrap();
    assert!(!game.join("Mods/my_mod/Data/data.pak").exists());
    let entries = read_entries(&game.join("Mods/my_mod/Data/zzz_my_mod_loose.pak")).unwrap();
    assert!(entries.iter().any(|e| e.name == "Scripts/loose.lua"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loose_overrides_last_refuses_single_data_pak() {
    let (dir, game) = game_fixture("zzz-single");
    let config = dir.join("config");
    let m = my_mod();
    let both = ExportOptions {
        single_data_pak: true,
        loose_overrides_last: true,
        ..ExportOptions::default()
    };
    let plan = export_plan_with_options(&m, game.to_str().unwrap(), &config, both);
    assert!(
        plan.warnings.iter().any(|w| w.contains("contradict")),
        "{:?}",
        plan.warnings
    );
    let error = export_mod_with_options(&m, game.to_str().unwrap(), &config, both)
        .unwrap_err()
        .to_string();
    assert!(error.contains("contradict"), "{error}");
    assert_eq!(loose_pak_stem("my_mod", false), "data");
    assert_eq!(loose_pak_stem("my_mod", true), "zzz_my_mod_loose");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_progress_and_cancel() {
    let (dir, game, config, mut m) = full_export_fixture("export-progress");
    let game_dir = game.to_str().unwrap();
    // Cancel at the first checkpoint: named error, no
    // version bump, retry without cancel succeeds.
    let cancel: ExportProgressSink = std::sync::Arc::new(|_, _, _| false);
    let err = export_mod_full_progress(
        &mut m,
        game_dir,
        &config,
        ExportOptions::default(),
        None,
        Some(&cancel),
    )
    .unwrap_err();
    assert!(err.to_string().contains("export cancelled"), "{err}");
    assert_eq!(m.mod_version, "1.0");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen2 = std::sync::Arc::clone(&seen);
    let sink: ExportProgressSink = std::sync::Arc::new(move |phase, done, total| {
        seen2.lock().unwrap().push((phase, done, total));
        true
    });
    export_mod_full_progress(
        &mut m,
        game_dir,
        &config,
        ExportOptions::default(),
        None,
        Some(&sink),
    )
    .unwrap();
    let phases = seen.lock().unwrap().clone();
    assert!(
        phases.iter().any(|(p, _, _)| *p == "Packing Data paks"),
        "{phases:?}"
    );
    assert!(phases.iter().all(|(_, done, total)| done <= total));
    let _ = std::fs::remove_dir_all(&dir);
}
