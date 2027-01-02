//! Merge tests, split out of `mod_merge.rs` (a quarter of
//! the file was tests): conflict picks, loose-file
//! strategies, ADB smart merge, export round-trip.

use super::*;

#[test]
fn unreadable_file_src_is_not_empty() {
    let missing = FileSrc {
        mod_index: 0,
        dest: PathBuf::from("Data/x.txt"),
        size: 5,
        kind: FileSrcKind::Loose(PathBuf::from("/nonexistent-modforge/x.txt")),
    };
    assert_eq!(missing.read(), None);
    assert_eq!(missing.content_hash(), None);
}

fn cfg_mod(id: &str, kv: &[(&str, &str)]) -> ModData {
    let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
    for (k, v) in kv {
        m.config.insert((*k).to_owned(), (*v).to_owned());
    }
    m
}

#[test]
fn config_conflict_pick_and_custom() {
    let a = cfg_mod("a", &[("x", "3"), ("only_a", "1")]);
    let b = cfg_mod("b", &[("X", "4"), ("same", "1")]);
    let c = cfg_mod("c", &[("same", "1")]);
    let mods = [&a, &b, &c];
    let p = plan(&mods, "");
    assert_eq!(p.conflicts.len(), 1);
    let meta = MergeMeta {
        id: "m".into(),
        name: "m".into(),
        description: String::new(),
        author: String::new(),
        version: "1".into(),
        created: String::new(),
    };
    build(&mods, "", &HashMap::new(), &meta).unwrap_err();
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Custom("5".into()));
    let out = build(&mods, "", &ch, &meta).unwrap();
    assert_eq!(out.data.config.get("x").map(String::as_str), Some("5"));
    // Empty description = auto source listing; a given one wins.
    assert!(
        out.data.description.starts_with("Merged from:"),
        "{}",
        out.data.description
    );
    assert_eq!(out.data.config.len(), 3);
    let mut custom = meta;
    custom.description = "My bundle".into();
    let out = build(&[&b, &c], "", &HashMap::new(), &custom).unwrap();
    assert_eq!(out.data.description, "My bundle");
}
fn meta() -> MergeMeta {
    MergeMeta {
        id: "merged".into(),
        name: "Merged".into(),
        description: String::new(),
        author: "me".into(),
        version: "1.0".into(),
        created: "2026".into(),
    }
}

fn perk_mod(id: &str, path: &str, name: &str) -> ModData {
    let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
    let entry = crate::model::ItemEntry::by_class("Perk").unwrap();
    m.items.push(ModItem::with_attributes(
        entry,
        "eee4fd1d-461d-4915-997c-1d6d4ba67f5f",
        path,
        vec![
            Attribute::string("Name", name),
            Attribute::string("perk_id", "eee4fd1d-461d-4915-997c-1d6d4ba67f5f"),
        ],
    ));
    m
}

#[test]
fn duplicate_uuid_different_paths_keep_both_or_one() {
    let a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
    let b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    assert_eq!(p.stats.duplicate_ids, 1);
    assert_eq!(p.conflicts.len(), 1);
    assert_eq!(p.conflicts[0].kind(), ConflictKind::DuplicateId);
    build(&mods, "", &HashMap::new(), &meta()).unwrap_err();
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::KeepBoth);
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 2, "both paths kept");
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 1);
    assert_eq!(out.data.items[0].attributes()[0].display_value(), "two");
    // identical bodies under different paths dedupe silently
    let c = perk_mod("c", "Other.pak:Libs/Tables/rpg/perk.xml", "one");
    let p = plan(&[&a, &c], "");
    assert!(p.conflicts.is_empty());
    assert_eq!(p.stats.items, 1);
}

fn companion_mod(id: &str, rows: &str) -> ModData {
    let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
    let xml =
        format!("<database><perk_companions version=\"1\">{rows}</perk_companions></database>");
    crate::services::read_items_from_xml(
        xml.as_bytes(),
        &format!("{id}.pak:Libs/Tables/rpg/perk_companion__{id}.xml"),
        &mut m.items,
    );
    m
}

#[test]
fn perk_companion_identity_is_the_two_perk_ids() {
    // nukuhack: three mods' perk_companion patch tables all
    // collided as "duplicate id 0" (generic identity keyed on
    // companion_type_id). Identity is perk_id+forward_perk_id,
    // so distinct pairs auto-merge with no conflict — even
    // one perk forwarding to a horse perk and a dog perk.
    let a = companion_mod(
        "galahad_perks",
        "<perk_companion companion_type_id=\"0\" \
         forward_perk_id=\"383f8565-6e98-421b-825a-acf130d763b3\" \
         perk_id=\"351a5c82-a17a-4df8-9bcf-9be9f1b2ce6b\" />",
    );
    let b = companion_mod(
        "newperksrainbow",
        "<perk_companion companion_type_id=\"1\" \
         forward_perk_id=\"b014a20b-235c-604c-42cb-ae3326c25c03\" \
         perk_id=\"351a5c82-a17a-4df8-9bcf-9be9f1b2ce6b\" />",
    );
    let c = companion_mod(
        "riders_on_the_storm",
        "<perk_companion companion_type_id=\"0\" \
         forward_perk_id=\"11111111-1111-4111-8111-111111111111\" \
         perk_id=\"22222222-2222-4222-8222-222222222222\" />",
    );
    for m in [&a, &b, &c] {
        assert_eq!(m.items.len(), 1);
        assert_eq!(m.items[0].entry.class, "PerkCompanion");
    }
    assert_eq!(
        a.items[0].id,
        "351a5c82-a17a-4df8-9bcf-9be9f1b2ce6b+383f8565-6e98-421b-825a-acf130d763b3"
    );
    let mods = [&a, &b, &c];
    let p = plan(&mods, "");
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts.len());
    assert_eq!(p.stats.duplicate_ids, 0);
    let out = build(&mods, "", &HashMap::new(), &meta()).unwrap();
    assert_eq!(out.data.items.len(), 3, "all three rows ship");

    // Same pair, identical row: dedupes silently.
    let same = companion_mod(
        "other",
        "<perk_companion companion_type_id=\"0\" \
         forward_perk_id=\"383f8565-6e98-421b-825a-acf130d763b3\" \
         perk_id=\"351a5c82-a17a-4df8-9bcf-9be9f1b2ce6b\" />",
    );
    let p = plan(&[&a, &same], "");
    assert!(p.conflicts.is_empty());
    assert_eq!(p.stats.items, 1);

    // Same pair, different companion_type: companion_type_id
    // is not part of identity, so this is a real duplicate-id
    // conflict the user resolves (keep both ships both).
    let dog = companion_mod(
        "dog",
        "<perk_companion companion_type_id=\"1\" \
         forward_perk_id=\"383f8565-6e98-421b-825a-acf130d763b3\" \
         perk_id=\"351a5c82-a17a-4df8-9bcf-9be9f1b2ce6b\" />",
    );
    let mods = [&a, &dog];
    let p = plan(&mods, "");
    assert_eq!(p.conflicts.len(), 1);
    assert_eq!(p.conflicts[0].kind(), ConflictKind::DuplicateId);
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::KeepBoth);
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 2, "keep both ships both types");
}

#[test]
fn duplicate_id_manual_text_ships_single_row() {
    let a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
    let b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    assert_eq!(p.conflicts.len(), 1);
    // Editor seeds: one row XML per candidate.
    assert_eq!(p.conflicts[0].variants.len(), 2);
    assert!(p.conflicts[0].variants[0].1.contains("one"));
    let mut ch = HashMap::new();
    ch.insert(
        p.conflicts[0].key.clone(),
        Choice::Custom(
            "<perk perk_id=\"eee4fd1d-461d-4915-997c-1d6d4ba67f5f\" Name=\"merged\"/>".into(),
        ),
    );
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 1, "manual text = single row");
    assert!(out.data.items[0]
        .attributes()
        .iter()
        .any(|a| a.display_value() == "merged"));
    assert!(
        out.provenance.contains("manual text (single merged row)"),
        "{}",
        out.provenance
    );
    // Broken manual text stays unresolved, never ships.
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Custom("<perk".into()));
    build(&mods, "", &ch, &meta()).unwrap_err();
}

#[test]
fn duplicate_id_manual_fragment_ships_every_row() {
    // nukuhack's perk_companion case: two sibling rows, no
    // single root — a valid fragment the editor must accept
    // and ship as both rows, not reject as unparseable XML.
    let a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
    let b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    assert_eq!(p.conflicts.len(), 1);
    let fragment = "<perk perk_id=\"11111111-1111-4111-8111-111111111111\" Name=\"a\" />\n\
                    <perk perk_id=\"22222222-2222-4222-8222-222222222222\" Name=\"b\" />\n";
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Custom(fragment.into()));
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 2, "both fragment rows ship");
    let names: Vec<String> = out
        .data
        .items
        .iter()
        .map(|i| {
            i.attributes()
                .iter()
                .find(|a| a.name == "Name")
                .map_or_else(String::new, Attribute::display_value)
        })
        .collect();
    assert_eq!(names, ["a", "b"]);
    assert!(
        out.provenance.contains("manual text (2 merged rows)"),
        "{}",
        out.provenance
    );
    // The same rows wrapped in their table group / database.
    for wrapped in [
        format!("<perks>{fragment}</perks>"),
        format!("<database><perks>{fragment}</perks></database>"),
    ] {
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Custom(wrapped));
        let out = build(&mods, "", &ch, &meta()).unwrap();
        assert_eq!(out.data.items.len(), 2);
    }
    // A fragment with a wrong-tag row says what is wrong and
    // stays unresolved, never ships half of it.
    let mut ch = HashMap::new();
    ch.insert(
        p.conflicts[0].key.clone(),
        Choice::Custom(format!("{fragment}<buff buff_id=\"x\" />")),
    );
    build(&mods, "", &ch, &meta()).unwrap_err();
    let err = crate::services::items_from_xml_text(
        &format!("{fragment}<buff buff_id=\"x\" />"),
        &a.items[0],
    )
    .unwrap_err();
    assert!(err.to_string().contains("row 3"), "{err}");
    assert!(err.to_string().contains("<buff>"), "{err}");
}

#[test]
fn file_manual_xml_fragment_wraps_into_table() {
    // Same fragment in a file conflict's editor: rows wrap
    // into <database><perk_companions>… so the shipped file
    // is a loadable table, not a bare fragment.
    let dir = crate::util::temp_dir("merge-file-fragment");
    let game = dir.to_string_lossy().into_owned();
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            ("a", "Data/Libs/Tables/custom.xml", b"<database/>"),
            (
                "b",
                "Data/Libs/Tables/custom.xml",
                b"<database><x/></database>",
            ),
        ],
    );
    let mods = [&a, &b];
    let fragment = "<perk_companion companion_type_id=\"0\" \
                    forward_perk_id=\"383f8565-6e98-421b-825a-acf130d763b3\" \
                    perk_id=\"351a5c82-a17a-4df8-9bcf-9be9f1b2ce6b\" />\n\
                    <perk_companion companion_type_id=\"0\" \
                    forward_perk_id=\"b014a20b-235c-604c-42cb-ae3326c25c03\" \
                    perk_id=\"c9a5f219-3407-44c7-a1a0-c94a7d89782b\" />\n";
    let mut ch = HashMap::new();
    ch.insert(
        ConflictKey::File("data/libs/tables/custom.xml".into()),
        Choice::Custom(fragment.into()),
    );
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let copy = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("custom.xml"))
        .unwrap();
    let text = String::from_utf8_lossy(copy.held_bytes().expect("manual text"));
    let root = crate::xml::parse(text.as_bytes()).expect("wrapped table parses");
    assert_eq!(root.tag, "database");
    assert_eq!(root.children[0].tag, "perk_companions");
    assert_eq!(root.children[0].children.len(), 2);
    assert!(
        !out.provenance.contains("does not parse"),
        "{}",
        out.provenance
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn provenance_dumps_conflicts_duplicates_loose_and_warnings() {
    let dir = crate::util::temp_dir("merge-provenance");
    let game = dir.to_string_lossy().into_owned();
    for (id, rel, body) in [
        ("a", "Data/Scripts/x.lua", "aaa"),
        ("b", "Data/Scripts/x.lua", "bbb"),
        ("a", "Data/Scripts/only_a.lua", "-- a"),
        ("a", "Data/Scripts/shared.lua", "same"),
        ("b", "Data/Scripts/shared.lua", "same"),
        ("a", "Data/Libs/Tables/rpg/perk2perk_exclusivity.tbl", ""),
    ] {
        let path = dir.join(format!("Mods/{id}/{rel}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    crate::pak::write_pak(
        &dir.join("Mods/a/Data/data.pak"),
        &[("Scripts/from_pak.lua".into(), b"print('a')".to_vec())],
    )
    .unwrap();
    let mut a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
    let mut b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
    a.config.insert("x".into(), "3".into());
    b.config.insert("x".into(), "4".into());
    for (m, text) in [(&mut a, "Apple"), (&mut b, "Pear")] {
        let mut lang = indexmap::IndexMap::new();
        lang.insert("test_key_x".to_owned(), text.to_owned());
        m.localizations.insert(Language::ENGLISH, lang);
    }
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    let mut ch = HashMap::new();
    for c in &p.conflicts {
        ch.insert(
            c.key.clone(),
            match c.kind() {
                ConflictKind::Config => Choice::Custom("5".into()),
                ConflictKind::DuplicateId => Choice::KeepBoth,
                _ => Choice::Mod(1),
            },
        );
    }
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let prov = &out.provenance;
    for expected in [
        "1. a (a) version 1.0 — 1 items, 1 config, 1 text, 0 icons loaded; \
         inventory: 1 table files, 4 scripts; contributed 3 loose files",
        "2. b (b) version 1.0 — 1 items, 1 config, 1 text, 0 icons loaded; \
         inventory: 2 scripts; contributed 2 loose files",
        "Of those: 0 auto-merged items; loose files include 4 scripts.",
        "Result: 2 items, 1 config, 1 text, 0 icons, 0 packed textures, \
         4 loose files, 1 identical duplicates, 1 duplicate ids.",
        "Loose-file strategy: Manual pick (per-file picks override; DDS textures are always picked manually).",
        "Conflicts resolved (3):",
        "[Config] x (mod.cfg): #1 a = \"3\"; #2 b = \"4\" -> custom value \"5\"",
        "[Text] test_key_x",
        "#1 a = \"Apple\"; #2 b = \"Pear\" -> took #2 b",
        "[File] Data/Scripts/x.lua (loose file): #1 a = 3 bytes; \
         #2 b = 3 bytes -> took #2 b",
        "Duplicate ids (1):",
        "Perk 'eee4fd1d-461d-4915-997c-1d6d4ba67f5f': \
         #1 a @ Tables.pak:Libs/Tables/rpg/perk.xml; \
         #2 b @ Other.pak:Libs/Tables/rpg/perk.xml \
         -> kept all 2 paths (all versions load in game)",
        "Loose files copied (4):",
        "Data/Scripts/x.lua <- #2 b: Mods/b/Data/Scripts/x.lua (3 bytes)",
        "Data/Scripts/only_a.lua <- #1 a: Mods/a/Data/Scripts/only_a.lua (4 bytes)",
        "Data/Scripts/from_pak.lua <- #1 a: \
         Mods/a/Data/data.pak:Scripts/from_pak.lua (10 bytes)",
        "Identical files deduped (1):",
        "Data/Scripts/shared.lua: identical in #1 a, #2 b; copied once (from #1 a)",
        "Loose-file collisions and generated files (0):",
        "Detailed merges (0 files):",
        "Warnings (2):",
        "crashes game startup, so it is dropped from the merge",
        "kept under 2 paths; both versions will load in game",
    ] {
        assert!(prov.contains(expected), "missing {expected:?} in:\n{prov}");
    }
    assert!(
        !prov.contains(&game),
        "no local game path leaks into provenance:\n{prov}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loose_collision_lang_collision_and_tbl_warning() {
    let dir = crate::util::temp_dir("merge-loose");
    let game = dir.to_string_lossy().into_owned();
    for (id, body) in [("a", "aaa"), ("b", "bbb")] {
        let data = dir.join(format!("Mods/{id}/Data/Scripts"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("x.lua"), body).unwrap();
        let tables = dir.join(format!("Mods/{id}/Data/Libs/Tables/rpg"));
        std::fs::create_dir_all(&tables).unwrap();
        std::fs::write(tables.join("perk2perk_exclusivity.tbl"), "").unwrap();
    }
    std::fs::write(dir.join("Mods/a/readme.txt"), "hello").unwrap();
    let mut a = cfg_mod("a", &[]);
    let mut b = cfg_mod("b", &[]);
    for (m, text) in [(&mut a, "Apple"), (&mut b, "Pear")] {
        let mut lang = indexmap::IndexMap::new();
        lang.insert("test_key_x".to_owned(), text.to_owned());
        m.localizations.insert(Language::ENGLISH, lang);
    }
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("crashes game startup")),
        "{:?}",
        p.warnings
    );
    assert_eq!(
        p.conflicts.len(),
        2,
        "file + localization: {:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    let mut ch = HashMap::new();
    for c in &p.conflicts {
        ch.insert(c.key.clone(), Choice::Mod(1));
    }
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    assert!(out.copies.iter().any(|c| c.dest.ends_with("Scripts/x.lua")));
    assert!(
        out.copies.iter().any(|c| c.dest.ends_with("readme.txt")),
        "root extras carried"
    );
    assert!(
        !out.copies
            .iter()
            .any(|c| c.dest.to_string_lossy().ends_with(".tbl")),
        "crasher dropped"
    );
    assert_eq!(
        out.data.localizations[&Language::ENGLISH]["test_key_x"],
        "Pear"
    );
    // apply + rollback on missing source
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("Data/Scripts/x.lua")).unwrap(),
        "bbb"
    );
    assert!(folder.join("merge-provenance.txt").exists());
    let bad = vec![LooseCopy::copy(
        dir.join("nope.lua"),
        PathBuf::from("Data/nope.lua"),
    )];
    assert!(apply_copies(&folder, &bad, "x").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merged_mod_round_trips_through_export_and_reload() {
    let dir = crate::util::temp_dir("merge-roundtrip");
    let game = dir.to_string_lossy().into_owned();
    let config = dir.join("config");
    let a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
    let b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
    for (id, rel, body) in [
        (
            "a",
            "Data/Libs/UI/Textures/Icons/Perks/a.dds",
            b"DDS-A" as &[u8],
        ),
        ("b", "Data/Scripts/b.lua", b"-- b"),
    ] {
        let path = dir.join(format!("Mods/{id}/{rel}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let p = plan(&[&a, &b], &game);
    let mut ch = HashMap::new();
    for c in &p.conflicts {
        ch.insert(c.key.clone(), Choice::KeepBoth);
    }
    let out = build(&[&a, &b], &game, &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 2);
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    crate::services::write_manifest(&game, &out.data).unwrap();
    crate::services::export_mod(&out.data, &game, &config).unwrap();
    // Consolidated: no source pak recreated, duplicate row in
    // its own dup pak, loose files packed into data.pak and
    // their loose copies removed.
    let mut paks: Vec<String> = std::fs::read_dir(folder.join("Data"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| crate::util::ends_with_ignore_case(n, ".pak"))
        .collect();
    paks.sort();
    assert_eq!(paks, ["Tables.pak", "data.pak", "merged.pak"]);
    assert!(!folder.join("Data/Libs").exists(), "loose DDS packed away");
    let loaded = crate::services::load_mod(&folder);
    assert_eq!(
        loaded.items.len(),
        2,
        "duplicate-id rows survive export+reload"
    );
    assert_eq!(loaded.id, "merged");
    let _ = std::fs::remove_dir_all(&dir);
}
fn loose_mods(dir: &std::path::Path, files: &[(&str, &str, &[u8])]) -> (ModData, ModData, ModData) {
    for (id, rel, body) in files {
        let path = dir.join(format!("Mods/{id}/{rel}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    (cfg_mod("a", &[]), cfg_mod("b", &[]), cfg_mod("c", &[]))
}

#[test]
fn loose_strategies_whatever_keep_all_sum_by() {
    let dir = crate::util::temp_dir("merge-strategies");
    let game = dir.to_string_lossy().into_owned();
    let (a, b, c) = loose_mods(
        &dir,
        &[
            ("a", "Data/Scripts/x.lua", b"-- a\nprint(1)\n"),
            ("b", "Data/Scripts/x.lua", b"-- b\nprint(2)\n"),
            // c identical to a: dedupes under every strategy
            ("c", "Data/Scripts/x.lua", b"-- a\nprint(1)\n"),
            ("a", "LICENSE", b"license a"),
            ("b", "LICENSE", b"license b"),
            // pre-existing rename target forces __2 suffix
            ("a", "Data/Scripts/x__a.lua", b"other"),
        ],
    );
    let mods = [&a, &b, &c];

    // whatever: last distinct version (b) wins, no conflict
    let p = plan_with(&mods, &game, LooseStrategy::Whatever);
    assert!(
        p.conflicts.is_empty(),
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    let out = build_with(
        &mods,
        &game,
        &HashMap::new(),
        LooseStrategy::Whatever,
        &meta(),
    )
    .unwrap();
    let folder = dir.join("Mods/merged-whatever");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("Data/Scripts/x.lua")).unwrap(),
        "-- b\nprint(2)\n"
    );
    assert!(
        out.provenance.contains(
            "whatever: Data/Scripts/x.lua <- b (last in merge order; \
             1 version(s) overwritten: #1 a, #3 c)"
        ),
        "{}",
        out.provenance
    );

    // keep-all: renamed per modid, identical a/c one file, no ext handled, __2 on collision
    let out = build_with(
        &mods,
        &game,
        &HashMap::new(),
        LooseStrategy::KeepAll,
        &meta(),
    )
    .unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        dests.contains(&"Data/Scripts/x__a__2.lua".to_owned()),
        "{dests:?}"
    );
    assert!(
        dests.contains(&"Data/Scripts/x__b.lua".to_owned()),
        "{dests:?}"
    );
    assert!(dests.contains(&"LICENSE__a".to_owned()), "{dests:?}");
    assert!(dests.contains(&"LICENSE__b".to_owned()), "{dests:?}");
    assert!(
        !dests.iter().any(|d| d.contains("__c")),
        "identical deduped, no c copy: {dests:?}"
    );
    assert!(
        out.provenance.contains(
            "keep-all: Data/Scripts/x.lua (a; identical: #3 c) \
             -> Data/Scripts/x__a__2.lua"
        ),
        "{}",
        out.provenance
    );

    // sum-by: combined text with lua comment header + sections, identical once
    let out = build_with(&mods, &game, &HashMap::new(), LooseStrategy::SumBy, &meta()).unwrap();
    let combined = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("Scripts/x.lua"))
        .unwrap();
    let content = combined.held_bytes().expect("sum-by copy is generated");
    let text = String::from_utf8(content.to_vec()).unwrap();
    assert!(
        text.starts_with("-- Merged by ModForge: Data/Scripts/x.lua"),
        "{text}"
    );
    assert!(text.contains("-- ===== a (a) ====="), "{text}");
    assert!(text.contains("-- ===== b (b) ====="), "{text}");
    assert_eq!(
        text.matches("print(1)").count(),
        1,
        "identical section once: {text}"
    );
    assert!(out.provenance.contains("sum-by:"), "{}", out.provenance);

    // per-file strategy choice overrides manual default
    let p = plan(&mods, &game);
    let file_conflicts: Vec<_> = p
        .conflicts
        .iter()
        .filter(|c| c.kind() == ConflictKind::File)
        .collect();
    assert_eq!(file_conflicts.len(), 2);
    let mut ch = HashMap::new();
    for c in file_conflicts {
        ch.insert(c.key.clone(), Choice::Loose(LooseStrategy::KeepAll));
    }
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    assert!(out.copies.iter().any(|c| c.dest.ends_with("x__b.lua")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sum_by_binary_falls_back_to_keep_all() {
    let dir = crate::util::temp_dir("merge-sumby-binary");
    let game = dir.to_string_lossy().into_owned();
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/blob.bin", b"\x00\x01a"),
            ("b", "Data/blob.bin", b"\x00\x02b"),
        ],
    );
    let mods = [&a, &b];
    let opts = LooseStrategy::SumBy;
    let p = plan_with(&mods, &game, opts);
    assert!(p.conflicts.is_empty());
    assert!(
        p.warnings.iter().any(|w| w.contains("binary")),
        "{:?}",
        p.warnings
    );
    let out = build_with(&mods, &game, &HashMap::new(), opts, &meta()).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(dests.contains(&"Data/blob__a.bin".to_owned()), "{dests:?}");
    assert!(dests.contains(&"Data/blob__b.bin".to_owned()), "{dests:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn pak_entries_merge_like_loose_files() {
    let dir = crate::util::temp_dir("merge-pak");
    let game = dir.to_string_lossy().into_owned();
    // mod a: everything inside a pak (script, material, table
    // xml represented as items, 0-byte vanilla tbl crasher)
    let a_data = dir.join("Mods/a/Data");
    std::fs::create_dir_all(&a_data).unwrap();
    crate::pak::write_pak(
        &a_data.join("data.pak"),
        &[
            ("Scripts/from_pak.lua".into(), b"print('a')".to_vec()),
            ("Objects/thing.mtl".into(), b"<Material/>".to_vec()),
            (
                "Libs/Tables/rpg/perk__a.xml".into(),
                b"<database/>".to_vec(),
            ),
            (
                "Libs/Tables/rpg/perk2perk_exclusivity.tbl".into(),
                Vec::new(),
            ),
        ],
    )
    .unwrap();
    // mod b: loose script colliding with a's pak script + own file
    let b_scripts = dir.join("Mods/b/Data/Scripts");
    std::fs::create_dir_all(&b_scripts).unwrap();
    std::fs::write(b_scripts.join("from_pak.lua"), "print('b')").unwrap();
    std::fs::write(b_scripts.join("only_b.lua"), "print('only b')").unwrap();
    let a = cfg_mod("a", &[]);
    let b = cfg_mod("b", &[]);
    let mods = [&a, &b];

    // manual: pak-vs-loose collision is a normal file conflict;
    // no-conflict pak entries carried; represented/crasher/unsafe not
    let p = plan(&mods, &game);
    assert_eq!(
        p.conflicts.len(),
        1,
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert_eq!(p.conflicts[0].kind(), ConflictKind::File);
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("crashes game startup")),
        "{:?}",
        p.warnings
    );
    assert!(
        !p.warnings.iter().any(|w| w.contains("not carried")),
        "{:?}",
        p.warnings
    );
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(0));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        dests.contains(&"Data/Objects/thing.mtl".to_owned()),
        "{dests:?}"
    );
    assert!(
        dests.contains(&"Data/Scripts/only_b.lua".to_owned()),
        "{dests:?}"
    );
    assert!(
        !dests.iter().any(|d| d.contains("perk__a")),
        "table xml represented, not loose: {dests:?}"
    );
    assert!(
        !dests
            .iter()
            .any(|d| d.to_ascii_lowercase().ends_with(".tbl")),
        "{dests:?}"
    );
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("Data/Scripts/from_pak.lua")).unwrap(),
        "print('a')"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("Data/Objects/thing.mtl")).unwrap(),
        "<Material/>"
    );

    // strategy applies to pak collisions too
    let opts = LooseStrategy::KeepAll;
    let out = build_with(&mods, &game, &HashMap::new(), opts, &meta()).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        dests.contains(&"Data/Scripts/from_pak__a.lua".to_owned()),
        "{dests:?}"
    );
    assert!(
        dests.contains(&"Data/Scripts/from_pak__b.lua".to_owned()),
        "{dests:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_vs_pak_identical_dedupes_and_no_conflict_carries() {
    let dir = crate::util::temp_dir("merge-pak-pak");
    let game = dir.to_string_lossy().into_owned();
    for (id, extra) in [("a", "Scripts/a.lua"), ("b", "Scripts/b.lua")] {
        let data = dir.join(format!("Mods/{id}/Data"));
        std::fs::create_dir_all(&data).unwrap();
        crate::pak::write_pak(
            &data.join("data.pak"),
            &[
                ("Scripts/shared.lua".into(), b"same".to_vec()),
                (extra.into(), b"own".to_vec()),
            ],
        )
        .unwrap();
    }
    let a = cfg_mod("a", &[]);
    let b = cfg_mod("b", &[]);
    let p = plan(&[&a, &b], &game);
    assert!(
        p.conflicts.is_empty(),
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert_eq!(p.stats.files, 3);
    assert_eq!(p.stats.identical, 1);
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn split_dds_merges_as_one_texture() {
    let dir = crate::util::temp_dir("merge-dds");
    let game = dir.to_string_lossy().into_owned();
    // a: loose split set; b: same main, different .1, no alpha;
    // c: identical to a. One conflict for the whole texture.
    let (a, b, c) = loose_mods(
        &dir,
        &[
            ("a", "Data/Objects/tex.dds", b"\x00main"),
            ("a", "Data/Objects/tex.dds.1", b"\x00mip-a"),
            ("a", "Data/Objects/tex.dds.a", b"\x00alpha"),
            ("a", "Data/Objects/tex.dds.1a", b"\x00alpha-mip"),
            ("b", "Data/Objects/tex.dds", b"\x00main"),
            ("b", "Data/Objects/tex.dds.1", b"\x00mip-b"),
            ("c", "Data/Objects/tex.dds", b"\x00main"),
            ("c", "Data/Objects/tex.dds.1", b"\x00mip-a"),
            ("c", "Data/Objects/tex.dds.a", b"\x00alpha"),
            ("c", "Data/Objects/tex.dds.1a", b"\x00alpha-mip"),
        ],
    );
    let mods = [&a, &b, &c];
    let p = plan(&mods, &game);
    assert_eq!(p.conflicts.len(), 1, "{:?}", p.conflicts);
    assert_eq!(p.conflicts[0].title, "Data/Objects/tex.dds");
    assert!(p.conflicts[0].context.contains("split-DDS"));
    assert_eq!(p.conflicts[0].candidates.len(), 2, "a/c identical deduped");
    // manual pick b: whole b set, no a alpha parts mixed in
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        dests,
        ["Data/Objects/tex.dds", "Data/Objects/tex.dds.1"],
        "{dests:?}"
    );
    assert_eq!(out.stats.textures, 2);
    // A texture is not a loose file: the global keep-all
    // strategy does not resolve it — the user picks.
    let p = plan_with(&mods, &game, LooseStrategy::KeepAll);
    assert_eq!(p.conflicts.len(), 1, "{:?}", p.conflicts);
    assert!(p.conflicts[0].context.contains("texture"));
    // An explicit per-file keep-all still renames parts together.
    let mut ch = HashMap::new();
    ch.insert(
        p.conflicts[0].key.clone(),
        Choice::Loose(LooseStrategy::KeepAll),
    );
    let out = build_with(&mods, &game, &ch, LooseStrategy::KeepAll, &meta()).unwrap();
    let mut dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    dests.sort();
    assert_eq!(
        dests,
        [
            "Data/Objects/tex__a.dds",
            "Data/Objects/tex__a.dds.1",
            "Data/Objects/tex__a.dds.1a",
            "Data/Objects/tex__a.dds.a",
            "Data/Objects/tex__b.dds",
            "Data/Objects/tex__b.dds.1",
        ],
        "{dests:?}"
    );
    // sum-by does not swallow the set either: manual pick.
    let p = plan_with(&mods, &game, LooseStrategy::SumBy);
    assert_eq!(p.conflicts.len(), 1, "{:?}", p.conflicts);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dds_collision_is_a_texture_pick_not_a_loose_file() {
    let dir = crate::util::temp_dir("merge-dds-pick");
    let game = dir.to_string_lossy().into_owned();
    let (a, b, c) = loose_mods(
        &dir,
        &[
            ("a", "Data/Objects/tex.dds", b"\x00tex-a"),
            ("b", "Data/Objects/tex.dds", b"\x00tex-bb"),
            ("c", "Data/Objects/tex.dds", b"\x00tex-a"),
            ("a", "Data/Objects/same.dds", b"\x00same"),
            ("b", "Data/Objects/same.dds", b"\x00same"),
        ],
    );
    let mods = [&a, &b, &c];
    // No global loose strategy resolves a differing DDS:
    // manual pick, named a texture conflict, identical
    // same.dds dedupes silently under every strategy.
    for strategy in [
        LooseStrategy::Manual,
        LooseStrategy::Whatever,
        LooseStrategy::KeepAll,
        LooseStrategy::SumBy,
    ] {
        let p = plan_with(&mods, &game, strategy);
        assert_eq!(p.conflicts.len(), 1, "{strategy:?}: {:?}", p.conflicts);
        assert_eq!(p.conflicts[0].title, "Data/Objects/tex.dds");
        assert!(
            p.conflicts[0].context.contains("texture") && !p.conflicts[0].context.contains("loose"),
            "{strategy:?}: {}",
            p.conflicts[0].context
        );
        assert_eq!(p.conflicts[0].candidates.len(), 2, "a/c identical deduped");
        build_with(&mods, &game, &HashMap::new(), strategy, &meta()).unwrap_err();
    }
    // The pick ships exactly the chosen texture; provenance
    // calls it a texture, not a loose file.
    let p = plan(&mods, &game);
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    // Packed raw into the merged Data pak, never loose:
    // the pick winner byte-identical, the loser absent.
    assert!(!folder.join("Data/Objects/tex.dds").exists());
    let entries = crate::pak::read_entries(&folder.join("Data/merged.pak")).unwrap();
    let tex = entries
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("Objects/tex.dds"))
        .expect("tex.dds packed");
    assert_eq!(tex.data, b"\x00tex-bb");
    assert_eq!(out.stats.files, 0, "no loose files");
    assert_eq!(out.stats.packed, 2, "tex + identical same.dds");
    assert!(out.provenance.contains("(texture)"), "{}", out.provenance);
    assert!(
        !out.provenance.contains("tex.dds (loose file)"),
        "{}",
        out.provenance
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn perk_icons_pack_into_merged_pak_not_loose() {
    // nukuhack's 63-perk merge: every source "0 icons
    // loaded" (fallback-only preview setting) over a
    // 5-icon inventory, 293 DDS dumped loose. Merge must
    // load icons raw, pack them into Data/<modid>.pak,
    // and count them as packed, not loose.
    let dir = crate::util::temp_dir("merge-perk-icons");
    let game = dir.to_string_lossy().into_owned();
    let mut mods: Vec<ModData> = Vec::new();
    for i in 0..6 {
        let id = format!("perk{i}");
        let folder = dir.join(format!("Mods/{id}"));
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<mod><modid>{id}</modid><name>{id}</name><version>1.0</version></mod>"),
        )
        .unwrap();
        let entries: Vec<(String, Vec<u8>)> = (0..5)
            .map(|j| {
                (
                    format!("Libs/UI/Textures/Icons/Perks/perk{i}_{j}.dds"),
                    vec![i as u8; 4096],
                )
            })
            .collect();
        crate::pak::write_pak(&folder.join(format!("Data/{id}.pak")), &entries).unwrap();
        // Fallback-only full load, as the GUI held them.
        let m = crate::services::load_mod_with_icon_loading(
            &folder,
            crate::services::IconLoading::FallbackOnly,
        );
        assert_eq!(m.icons().len(), 0, "fallback-only pool empty");
        assert_eq!(
            m.content[crate::inventory::ContentKind::Icon],
            5,
            "inventory sees the icons"
        );
        mods.push(m);
    }
    let refs: Vec<&ModData> = mods.iter().collect();
    let p = plan(&refs, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(p.stats.icons, 30);
    assert_eq!(p.stats.packed, 30);
    assert_eq!(p.stats.files, 0, "nothing loose");
    let mut meta = meta();
    meta.id = "merged_perks".into();
    let out = build(&refs, &game, &HashMap::new(), &meta).unwrap();
    assert!(
        out.provenance.contains("5 icons loaded"),
        "{}",
        out.provenance
    );
    assert!(
        out.provenance
            .contains("30 icons, 30 packed textures, 0 loose files"),
        "{}",
        out.provenance
    );
    assert!(
        out.provenance.contains("Packed textures (30):"),
        "{}",
        out.provenance
    );
    assert!(
        out.provenance
            .contains("contributed 0 loose files, contributed 5 packed textures"),
        "{}",
        out.provenance
    );
    // Apply alone (pre-export): one pak, zero loose DDS,
    // byte-identical entries, smaller than the loose dump.
    let folder = dir.join("Mods/merged_perks");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    let pak = folder.join("Data/merged_perks.pak");
    let entries = crate::pak::read_entries(&pak).unwrap();
    assert_eq!(entries.len(), 30);
    for entry in &entries {
        assert_eq!(entry.data.len(), 4096, "{}", entry.name);
    }
    let mut loose_dds = Vec::new();
    crate::pak::collect_files(&folder, &mut loose_dds);
    assert!(
        !loose_dds
            .iter()
            .any(|f| f.to_string_lossy().to_ascii_lowercase().ends_with(".dds")),
        "no loose DDS: {loose_dds:?}"
    );
    let pak_bytes = std::fs::metadata(&pak).unwrap().len();
    assert!(
        pak_bytes < 30 * 4096 / 2,
        "pak {pak_bytes} vs loose {}",
        30 * 4096
    );
    // Export the merged mod: still exactly one Data pak,
    // icons reopen, no loose+pak duplication, validate clean.
    let mut data = out.data;
    let config = dir.join("config");
    crate::services::export_mod_full(
        &mut data,
        &game,
        &config,
        crate::services::ExportOptions::default(),
        Some(crate::services::MergePrefiles {
            copies: &out.copies,
            provenance: &out.provenance,
        }),
    )
    .unwrap();
    let data_dir = folder.join("Data");
    let paks: Vec<String> = std::fs::read_dir(&data_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    assert_eq!(paks, ["merged_perks.pak"], "single Data pak");
    let reopened = crate::services::load_mod(&folder);
    assert_eq!(reopened.icons().len(), 30, "icons visible on reopen");
    assert_eq!(reopened.content[crate::inventory::ContentKind::Icon], 30);
    let report = crate::validate::validate_mod_folder(&folder).unwrap();
    assert_eq!(
        report.counts().0,
        0,
        "validate errors: {:?}",
        report.findings
    );
    // Re-export: no duplication growth.
    let before = crate::pak::read_entries(&pak).unwrap().len();
    crate::services::export_mod_full(
        &mut data,
        &game,
        &config,
        crate::services::ExportOptions::default(),
        None,
    )
    .unwrap();
    assert_eq!(crate::pak::read_entries(&pak).unwrap().len(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn same_icon_path_in_two_paks_is_a_texture_conflict() {
    // Report shape: the conflict check flagged overlapping
    // data/libs/ui/textures/icons/buffs/
    // perk_general_speech_icon.dds between two mods, but
    // the merge plan said "298 packed textures, no
    // conflicts" — each mod's icon pool keyed the icon by
    // its own pak name, so the two copies never met.
    // Same inner path (case-insensitive), differing bytes
    // = one manual texture conflict, whatever the
    // loose-file strategy; identical bytes dedupe.
    let dir = crate::util::temp_dir("merge-icon-conflict");
    let game = dir.to_string_lossy().into_owned();
    let icon_mod = |id: &str, inner: &str, bytes: &[u8]| {
        let folder = dir.join(format!("Mods/{id}"));
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<mod><modid>{id}</modid><name>{id}</name><version>1.0</version></mod>"),
        )
        .unwrap();
        crate::pak::write_pak(
            &folder.join(format!("Data/{id}.pak")),
            &[(inner.to_owned(), bytes.to_vec())],
        )
        .unwrap();
        // Fallback-only load (loadAllIcons off), as held.
        let m = crate::services::load_mod_with_icon_loading(
            &folder,
            crate::services::IconLoading::FallbackOnly,
        );
        assert_eq!(m.icons().len(), 0, "fallback-only pool empty");
        m
    };
    let a = icon_mod(
        "speech_a",
        "Libs/UI/Textures/Icons/Buffs/perk_general_speech_icon.dds",
        b"\x00icon-a",
    );
    // Same mount path, shipped lowercase in another pak.
    let b = icon_mod(
        "speech_b",
        "libs/ui/textures/icons/buffs/perk_general_speech_icon.dds",
        b"\x00icon-bb",
    );
    let mods = [&a, &b];
    for strategy in [LooseStrategy::Manual, LooseStrategy::Whatever] {
        let p = plan_with(&mods, &game, strategy);
        assert_eq!(p.conflicts.len(), 1, "{strategy:?}: {:?}", p.conflicts);
        assert_eq!(p.conflicts[0].kind(), ConflictKind::Icon);
        assert_eq!(
            p.conflicts[0].title,
            "Data/Libs/UI/Textures/Icons/Buffs/perk_general_speech_icon.dds"
        );
        assert!(
            p.conflicts[0].context.contains("texture"),
            "{}",
            p.conflicts[0].context
        );
        assert_eq!(p.conflicts[0].candidates.len(), 2);
        // One icon ships, packed once — not two packed
        // copies racing for the same inner path.
        assert_eq!(p.stats.icons, 1);
        assert_eq!(p.stats.packed, 1);
        assert_eq!(p.stats.files, 0);
        build_with(&mods, &game, &HashMap::new(), strategy, &meta()).unwrap_err();
    }
    // The pick ships exactly the winner, packed.
    let p = plan(&mods, &game);
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    assert_eq!(out.data.icons().len(), 1);
    assert_eq!(out.data.icons()[0].data, b"\x00icon-bb");
    assert_eq!(out.stats.icons, 1);
    assert_eq!(out.stats.packed, 1);
    assert!(
        out.provenance
            .contains("1 icons, 1 packed textures, 0 loose files"),
        "{}",
        out.provenance
    );
    assert!(
        out.provenance.contains("Packed textures (1):"),
        "{}",
        out.provenance
    );
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    let entries = crate::pak::read_entries(&folder.join("Data/merged.pak")).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(
        entries[0].name,
        "Libs/UI/Textures/Icons/Buffs/perk_general_speech_icon.dds"
    );
    assert_eq!(entries[0].data, b"\x00icon-bb");
    // Identical bytes at the same path dedupe silently.
    let c = icon_mod(
        "speech_c",
        "LIBS/UI/TEXTURES/ICONS/BUFFS/PERK_GENERAL_SPEECH_ICON.DDS",
        b"\x00icon-a",
    );
    let p = plan(&[&a, &c], &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(p.stats.icons, 1);
    assert_eq!(p.stats.packed, 1);
    assert_eq!(p.stats.identical, 1);
    let out = build(&[&a, &c], &game, &HashMap::new(), &meta()).unwrap();
    assert_eq!(out.data.icons().len(), 1);
    assert_eq!(out.data.icons()[0].data, b"\x00icon-a");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_mtl_unknown_binary_loose_and_pak() {
    let dir = crate::util::temp_dir("merge-kinds");
    let game = dir.to_string_lossy().into_owned();
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/Music/theme.ogg", b"\x00ogg-a"),
            ("b", "Data/Music/theme.ogg", b"\x00ogg-b"),
            ("a", "Data/Sounds/hit.wav", b"\x00wav"),
            ("b", "Data/Sounds/hit.wav", b"\x00wav"),
            ("a", "Data/Objects/thing.mtl", b"<Material/>"),
            ("a", "Data/Objects/thing.ent", b"<Entity/>"),
            ("a", "Data/Animations/x.adb", b"<AnimDB/>"),
            ("a", "Data/blob.zzz", b"\x00\x01\x02"),
        ],
    );
    // b also ships a .bank + unknown binary inside a pak
    let b_data = dir.join("Mods/b/Data");
    crate::pak::write_pak(
        &b_data.join("data.pak"),
        &[
            ("Sounds/voice.bank".into(), b"\x00bank".to_vec()),
            ("Objects/pakthing.mtl".into(), b"<Material/>".to_vec()),
        ],
    )
    .unwrap();
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert_eq!(
        p.conflicts.len(),
        1,
        "only the ogg collides: {:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert_eq!(p.stats.identical, 1, "identical wav deduped");
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(0));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    for want in [
        "Data/Music/theme.ogg",
        "Data/Sounds/hit.wav",
        "Data/Sounds/voice.bank",
        "Data/Objects/thing.mtl",
        "Data/Objects/thing.ent",
        "Data/Animations/x.adb",
        "Data/Objects/pakthing.mtl",
        "Data/blob.zzz",
    ] {
        assert!(
            dests.contains(&want.to_owned()),
            "missing {want}: {dests:?}"
        );
    }
    assert_eq!(out.stats.audio, 3, "ogg + wav + bank");
    assert_eq!(out.stats.files, dests.len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smart_adb_merge_keyed_union_and_conflicts() {
    let dir = crate::util::temp_dir("merge-adb");
    let game = dir.to_string_lossy().into_owned();
    let adb_a = r#"<AnimDB FragDef="f.xml" TagDef="t.xml">
<FragmentList>
<Door><Fragment GUID="{1}" Tags="a"><AnimLayer><Animation name="door_a"/></AnimLayer></Fragment>
<Fragment GUID="{2}"><AnimLayer><Animation name="shared"/></AnimLayer></Fragment></Door>
<OnlyA><Fragment GUID="{3}"><AnimLayer><Animation name="only_a"/></AnimLayer></Fragment></OnlyA>
</FragmentList>
<FragmentBlendList><Blend from="Door" to="Idle"><Variant from="" to=""><Fragment GUID="{9}"><AnimLayer><Animation name="blend_a"/></AnimLayer></Fragment></Variant></Blend></FragmentBlendList>
<SubADBs><SubADB File="sub.adb"><FragmentID Name="Door"/></SubADB></SubADBs>
<FutureSection x="1"/>
</AnimDB>"#;
    let adb_b = r#"<AnimDB FragDef="f.xml" TagDef="t.xml">
<FragmentList>
<Door><Fragment GUID="{1}" Tags="b"><AnimLayer><Animation name="door_b"/></AnimLayer></Fragment>
<Fragment GUID="{2}"><AnimLayer><Animation name="shared"/></AnimLayer></Fragment></Door>
<OnlyB><Fragment GUID="{4}"><AnimLayer><Animation name="only_b"/></AnimLayer></Fragment></OnlyB>
</FragmentList>
<FragmentBlendList><Blend from="Door" to="Idle"><Variant from="" to=""><Fragment GUID="{9}"><AnimLayer><Animation name="blend_a"/></AnimLayer></Fragment><Fragment GUID="{10}"><AnimLayer><Animation name="blend_b"/></AnimLayer></Fragment></Variant></Blend>
<Blend from="Idle" to="Door"><Variant from="" to=""/></Blend></FragmentBlendList>
<SubADBs><SubADB File="sub.adb"><FragmentID Name="Idle"/></SubADB></SubADBs>
</AnimDB>"#;
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/Animations/db.adb", adb_a.as_bytes()),
            ("b", "Data/Animations/db.adb", adb_b.as_bytes()),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert_eq!(
        p.conflicts.len(),
        1,
        "only GUID {{1}} differs: {:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert_eq!(p.conflicts[0].kind(), ConflictKind::Adb);
    assert!(
        p.conflicts[0].candidates[0].value.contains("door_a")
            && p.conflicts[0].candidates[1].value.contains("door_b"),
        "{:?}",
        p.conflicts[0].candidates
    );
    // Unresolved build refuses; picking b wins that fragment.
    build(&mods, &game, &HashMap::new(), &meta()).unwrap_err();
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    assert!(
        out.provenance.contains("adb smart merge:"),
        "{}",
        out.provenance
    );
    // Detailed section: the picked entry with both sides,
    // and the generated file's origin in the copy list.
    for expected in [
        "Detailed merges (1 file):",
        "Data/Animations/db.adb (.adb smart merge; no vanilla copy;",
        "picked #2 b:",
        "door_a",
        "door_b",
        "Data/Animations/db.adb <- generated: smart .adb merge of #1 a, #2 b",
    ] {
        assert!(
            out.provenance.contains(expected),
            "missing {expected:?} in:\n{}",
            out.provenance
        );
    }
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    let merged_bytes = std::fs::read(folder.join("Data/Animations/db.adb")).unwrap();
    let merged = AnimDb::parse(&merged_bytes).expect("merged adb parses");
    // Reopenable round-trip identity.
    assert_eq!(
        AnimDb::parse(merged.serialize().as_bytes()),
        Some(merged.clone())
    );
    assert_eq!(
        merged.fragment_count(),
        6,
        "door x2 + only_a + only_b + blend variant x2"
    );
    let text = String::from_utf8(merged_bytes).unwrap();
    for want in [
        "door_b",
        "shared",
        "only_a",
        "only_b",
        "blend_b",
        "FutureSection",
    ] {
        assert!(text.contains(want), "missing {want}: {text}");
    }
    assert!(!text.contains("door_a"), "picked b: {text}");
    // SubADB fragment ids unioned.
    assert!(
        text.contains(r#"Name="Door""#) && text.contains(r#"Name="Idle""#),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smart_adb_unparseable_falls_back_to_file_conflict() {
    let dir = crate::util::temp_dir("merge-adb-bad");
    let game = dir.to_string_lossy().into_owned();
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/x.adb", b"<AnimDB/>"),
            ("b", "Data/x.adb", b"not xml at all"),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert_eq!(p.conflicts.len(), 1);
    assert_eq!(p.conflicts[0].kind(), ConflictKind::File);
    assert!(
        p.warnings.iter().any(|w| w.contains("whole file")),
        "{:?}",
        p.warnings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn framework_patch_adb_never_smart_merges_into_whole_database() {
    // Animation Framework patches are `<db>__<modid>.adb`:
    // distinct destinations per mod, so merging two patch
    // mods (plus a whole-database mod) must carry all three
    // verbatim — no smart merge, no conflict, no patch
    // folded into the whole database (ROADMAP framework
    // verification item).
    let dir = crate::util::temp_dir("merge-adb-patch");
    let game = dir.to_string_lossy().into_owned();
    let patch_a: &[u8] = b"<AnimDB><FragmentList/></AnimDB>";
    let patch_b: &[u8] = b"<AnimDB><FragmentList Name=\"b\"/></AnimDB>";
    let whole: &[u8] = b"<AnimDB FragDef=\"f.xml\"/>";
    let (a, b, c) = loose_mods(
        &dir,
        &[
            ("a", "Data/Animations/db__a.adb", patch_a),
            ("b", "Data/Animations/db__b.adb", patch_b),
            ("c", "Data/Animations/db.adb", whole),
            ("a", "Data/clipswaps__a.xml", b"<ClipSwaps/>"),
            ("b", "Data/clipswaps__b.xml", b"<ClipSwaps/>"),
        ],
    );
    let mods = [&a, &b, &c];
    let p = plan(&mods, &game);
    assert!(
        p.conflicts.is_empty(),
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert!(p.adb_diffs.is_empty(), "no smart-merge diff for patches");
    let out = build(&mods, &game, &HashMap::new(), &meta()).unwrap();
    assert!(
        !out.provenance.contains("adb smart merge"),
        "{}",
        out.provenance
    );
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    for (rel, want) in [
        ("Data/Animations/db__a.adb", patch_a),
        ("Data/Animations/db__b.adb", patch_b),
        ("Data/Animations/db.adb", whole),
    ] {
        assert_eq!(
            std::fs::read(folder.join(rel)).unwrap(),
            want,
            "{rel} verbatim"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adb_three_way_vanilla_base_auto_and_conflict() {
    // Vanilla in a game pak; a = vanilla + one change,
    // b = vanilla + a different fragment change, c = vanilla
    // verbatim. Changed-by-one auto-takes (no conflict),
    // identical-to-vanilla never conflicts, vanilla-only
    // entries survive, and both-changed conflicts.
    let dir = crate::util::temp_dir("merge-adb-3way");
    let game = dir.to_string_lossy().into_owned();
    let frag = |guid: &str, anim: &str| {
        format!(
            r#"<Fragment GUID="{guid}"><AnimLayer><Animation name="{anim}"/></AnimLayer></Fragment>"#
        )
    };
    let db = |f1: &str, f2: &str, f3: &str| {
        format!(
            "<AnimDB FragDef=\"f.xml\" TagDef=\"t.xml\"><FragmentList><Door>{}{}{}</Door></FragmentList></AnimDB>",
            frag("{1}", f1),
            frag("{2}", f2),
            frag("{3}", f3)
        )
    };
    let vanilla = db("vanilla_one", "vanilla_two", "vanilla_only");
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    crate::pak::write_pak(
        &dir.join("Data/Animations.pak"),
        &[("Animations/db.adb".into(), vanilla.into_bytes())],
    )
    .unwrap();
    // a changes {1}; b changes {2} and also {1} differently
    // from a only in the second scenario below. Here b keeps
    // {1} vanilla, so both changes auto-take.
    let (a, b, c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Animations/db.adb",
                db("a_one", "vanilla_two", "vanilla_only").as_bytes(),
            ),
            (
                "b",
                "Data/Animations/db.adb",
                db("vanilla_one", "b_two", "vanilla_only").as_bytes(),
            ),
            (
                "c",
                "Data/Animations/db.adb",
                db("vanilla_one", "vanilla_two", "vanilla_only").as_bytes(),
            ),
        ],
    );
    let mods = [&a, &b, &c];
    let p = plan(&mods, &game);
    assert!(
        p.conflicts.is_empty(),
        "auto 3-way: {:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert_eq!(p.adb_diffs.len(), 1);
    let diff = &p.adb_diffs[0];
    assert!(diff.vanilla_found);
    assert_eq!(diff.auto_count(), 2, "{diff:?}");
    assert_eq!(diff.conflict_count(), 0);
    assert!(!diff.identical_to_vanilla);
    // Sides classified vs vanilla.
    let e1 = diff
        .entries
        .iter()
        .find(|e| e.title.contains("{1}"))
        .unwrap();
    assert_eq!(e1.vanilla.as_deref(), Some("vanilla_one"));
    assert_eq!(e1.sides[0].change, AdbChange::Changed);
    assert_eq!(e1.sides[1].change, AdbChange::Unchanged);
    let out = build(&mods, &game, &HashMap::new(), &meta()).unwrap();
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    let text = std::fs::read_to_string(folder.join("Data/Animations/db.adb")).unwrap();
    for want in ["a_one", "b_two", "vanilla_only"] {
        assert!(text.contains(want), "missing {want}: {text}");
    }
    // Overriding an auto-take with the vanilla-keeping mod works.
    let mut ch = HashMap::new();
    ch.insert(e1.key.clone(), Choice::Mod(1));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let folder2 = dir.join("Mods/merged2");
    std::fs::create_dir_all(&folder2).unwrap();
    apply_copies(&folder2, &out.copies, &out.provenance).unwrap();
    let text = std::fs::read_to_string(folder2.join("Data/Animations/db.adb")).unwrap();
    assert!(
        text.contains("\"vanilla_one\"") && !text.contains("\"a_one\""),
        "{text}"
    );

    // Both changed {1} differently: one conflict, vanilla shown.
    let (a, b, c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Animations/db.adb",
                db("a_one", "vanilla_two", "vanilla_only").as_bytes(),
            ),
            (
                "b",
                "Data/Animations/db.adb",
                db("b_one", "vanilla_two", "vanilla_only").as_bytes(),
            ),
            (
                "c",
                "Data/Animations/db.adb",
                db("vanilla_one", "vanilla_two", "vanilla_only").as_bytes(),
            ),
        ],
    );
    let mods = [&a, &b, &c];
    let p = plan(&mods, &game);
    assert_eq!(
        p.conflicts.len(),
        1,
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    let diff = &p.adb_diffs[0];
    assert_eq!(diff.conflict_count(), 1);
    assert_eq!(diff.entries[0].vanilla.as_deref(), Some("vanilla_one"));
    assert!(diff.entries[0]
        .sides
        .iter()
        .all(|s| s.change != AdbChange::Unknown));

    // All mods identical to vanilla: no conflicts, warning
    // that the merged file changes nothing.
    let same = db("vanilla_one", "vanilla_two", "vanilla_only");
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/Animations/db.adb", same.as_bytes()),
            ("b", "Data/Animations/db.adb", same.as_bytes()),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(p.conflicts.is_empty());
    assert!(p.adb_diffs[0].identical_to_vanilla, "{:?}", p.adb_diffs[0]);
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("identical to the base-game")),
        "{:?}",
        p.warnings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adb_deletions_and_absences_recorded_counted_only() {
    // a removes the root TagDef attribute (vanilla has it,
    // b keeps it: auto-removal); b lacks fragment {2}
    // (older base; a and vanilla have it: absence, kept).
    // Both must be listed with reason in the diff and in
    // merge provenance, never silently hidden.
    let dir = crate::util::temp_dir("merge-adb-deletions");
    let game = dir.to_string_lossy().into_owned();
    let frag = |guid: &str, anim: &str| {
        format!(
            r#"<Fragment GUID="{guid}"><AnimLayer><Animation name="{anim}"/></AnimLayer></Fragment>"#
        )
    };
    let vanilla = format!(
        "<AnimDB FragDef=\"f.xml\" TagDef=\"t.xml\"><FragmentList><!-- vanilla door --><Door>{}{}</Door></FragmentList></AnimDB>",
        frag("{1}", "one"),
        frag("{2}", "two")
    );
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    crate::pak::write_pak(
        &dir.join("Data/Animations.pak"),
        &[("Animations/db.adb".into(), vanilla.into_bytes())],
    )
    .unwrap();
    let a_db = format!(
        "<AnimDB FragDef=\"f.xml\"><FragmentList><Door>{}{}</Door></FragmentList></AnimDB>",
        frag("{1}", "one"),
        frag("{2}", "two")
    );
    let b_db = format!(
        "<AnimDB FragDef=\"f.xml\" TagDef=\"t.xml\"><FragmentList><Door>{}</Door></FragmentList></AnimDB>",
        frag("{1}", "one")
    );
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/Animations/db.adb", a_db.as_bytes()),
            ("b", "Data/Animations/db.adb", b_db.as_bytes()),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    let diff = &p.adb_diffs[0];
    let removed = diff
        .deletions
        .iter()
        .find(|d| matches!(d.kind, AdbDeletionKind::AttributeRemoved { .. }))
        .expect("attribute removal recorded");
    assert_eq!(removed.title, "AnimDB @TagDef");
    assert_eq!(removed.mod_index, 0);
    assert!(removed.merged_deleted, "auto-removal deletes: {removed:?}");
    let absent = diff
        .deletions
        .iter()
        .find(|d| d.title.contains("{2}"))
        .expect("fragment absence recorded");
    assert_eq!(absent.mod_index, 1);
    assert!(!absent.merged_deleted);
    assert!(
        matches!(
            &absent.kind,
            AdbDeletionKind::Absent {
                in_vanilla: true,
                ..
            }
        ),
        "{absent:?}"
    );
    let out = build(&mods, &game, &HashMap::new(), &meta()).unwrap();
    // Provenance counts deletions/absences only; the
    // per-entry list was removed (red tokens in the merge
    // view show real deletions, absences are older-base
    // noise at ~1k lines).
    assert!(
        out.provenance.contains("deletion(s)/absence(s),"),
        "{}",
        out.provenance
    );
    // Stage 3: merged output inherits vanilla trivia and
    // provenance names the layout written.
    assert!(
        out.provenance
            .contains("comments/layout preserved from the base source"),
        "{}",
        out.provenance
    );
    assert!(
        !out.provenance.contains("adb deletion:"),
        "{}",
        out.provenance
    );
    // Merged output: TagDef gone, fragment {2} kept.
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    let text = std::fs::read_to_string(folder.join("Data/Animations/db.adb")).unwrap();
    assert!(!text.contains("TagDef"), "{text}");
    assert!(text.contains("\"two\""), "{text}");
    // Vanilla comment survives the merge (trivia backing).
    assert!(text.contains("<!-- vanilla door -->"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn row_mod(id: &str, hashes: &[&str]) -> ModData {
    // Generic combat tables key rows by a non-unique id
    // (action_type_id): many distinct rows share one id.
    let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
    let entry = crate::model::ItemEntry::by_class("Perk").unwrap();
    for hash in hashes {
        m.items.push(ModItem::with_attributes(
            entry,
            "3",
            "fast_cmb_anims.pak:Libs/Tables/combat/combat_action_attack.xml",
            vec![Attribute::string("actor_class_hash", *hash)],
        ));
    }
    m
}

#[test]
fn non_unique_id_rows_do_not_conflict_with_themselves() {
    // Fast Combat Anims shape: one mod, 14 rows under id 3,
    // actor_class_hash repeating. Merging with an unrelated
    // mod must carry every row, with no self-conflict and no
    // repeated candidates.
    let a = row_mod(
        "fast",
        &[
            "20967892",
            "20967892",
            "20967892",
            "20967892",
            "20967892",
            "1578932418",
            "1578932418",
            "1578932418",
            "1578932418",
            "1578932418",
            "1578932418",
            "1578932418",
            "1578932418",
            "1578932418",
        ],
    );
    let b = perk_mod("b", "Tables.pak:Libs/Tables/rpg/perk.xml", "other");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    assert!(
        p.conflicts.is_empty(),
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    let out = build(&mods, "", &HashMap::new(), &meta()).unwrap();
    assert_eq!(out.data.items.len(), 15, "all rows kept, none collapsed");
    assert_eq!(p.stats.items, 15);
}

#[test]
fn non_unique_id_differing_sets_pick_whole_set_once() {
    let a = row_mod("a", &["1", "1", "2"]);
    let b = row_mod("b", &["1", "3"]);
    let mods = [&a, &b];
    let p = plan(&mods, "");
    assert_eq!(
        p.conflicts.len(),
        1,
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    let c = &p.conflicts[0];
    assert_eq!(c.kind(), ConflictKind::ItemBody);
    assert_eq!(c.candidates.len(), 2, "one candidate per mod, not per row");
    assert_eq!(c.candidates[0].value, "3 row(s) with this id");
    assert_eq!(c.candidates[1].value, "2 row(s) with this id");
    let mut ch = HashMap::new();
    ch.insert(c.key.clone(), Choice::Mod(1));
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 2, "picked mod's whole set");
    // Identical sets in both mods dedupe silently.
    let c2 = row_mod("c", &["2", "1", "1"]);
    let p = plan(&[&a, &c2], "");
    assert!(p.conflicts.is_empty());
    assert_eq!(p.stats.items, 3);
}

#[test]
fn candidates_dedupe_per_mod_and_value() {
    let cands = dedupe_candidates(vec![
        Candidate {
            mod_index: 0,
            value: "20967892".into(),
        },
        Candidate {
            mod_index: 0,
            value: "20967892".into(),
        },
        Candidate {
            mod_index: 0,
            value: "1578932418".into(),
        },
        Candidate {
            mod_index: 1,
            value: "20967892".into(),
        },
    ]);
    assert_eq!(cands.len(), 3);
}

#[test]
fn detailed_xml_merge_extend_shorten_and_conflict() {
    let dir = crate::util::temp_dir("merge-xml-detail");
    let game = dir.to_string_lossy().into_owned();
    // Vanilla InventoryPresets: two presets.
    std::fs::create_dir_all(dir.join("Data/Libs/Tables")).unwrap();
    std::fs::write(
        dir.join("Data/Libs/Tables/InventoryPresets.xml"),
        "<InventoryPresets><Preset name=\"guard\"><Item id=\"sword\" count=\"1\"/></Preset>\
         <Preset name=\"merchant\"><Item id=\"coin\" count=\"10\"/></Preset></InventoryPresets>",
    )
    .unwrap();
    // a extends (adds preset + item, raises coin), b shortens
    // (removes merchant preset, keeps guard vanilla).
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Libs/Tables/InventoryPresets.xml",
                b"<InventoryPresets><Preset name=\"guard\"><Item id=\"sword\" count=\"1\"/><Item id=\"shield\" count=\"1\"/></Preset><Preset name=\"merchant\"><Item id=\"coin\" count=\"99\"/></Preset><Preset name=\"bandit\"><Item id=\"dagger\" count=\"2\"/></Preset></InventoryPresets>",
            ),
            (
                "b",
                "Data/Libs/Tables/InventoryPresets.xml",
                b"<InventoryPresets><Preset name=\"guard\"><Item id=\"sword\" count=\"1\"/></Preset></InventoryPresets>",
            ),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    // merchant: a changed it, b removed it -> one conflict.
    // guard/shield/bandit additions auto-take.
    assert_eq!(p.xml_diffs.len(), 1, "{:?}", p.warnings);
    let diff = &p.xml_diffs[0];
    assert!(diff.vanilla_found);
    assert_eq!(diff.conflict_count(), 1, "{diff:?}");
    assert!(diff.auto_count() >= 2, "{diff:?}");
    let preview = diff.preview.as_deref().unwrap();
    assert!(
        preview.contains("bandit") && preview.contains("shield"),
        "{preview}"
    );
    // Pick b's removal: merchant gone, additions kept.
    let key = p.conflicts[0].key.clone();
    assert!(matches!(key, ConflictKey::Xml(_)));
    let mut choices = HashMap::new();
    choices.insert(key, Choice::Mod(1));
    let out = build(&mods, &game, &choices, &meta()).unwrap();
    let copy = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("InventoryPresets.xml"))
        .unwrap();
    let bytes = copy.held_bytes().expect("detailed merge generates content");
    let text = String::from_utf8_lossy(bytes);
    assert!(!text.contains("merchant"), "{text}");
    assert!(text.contains("bandit") && text.contains("shield"), "{text}");
    // Manual merged text wins over detailed merge, verbatim.
    let mut choices = HashMap::new();
    choices.insert(
        ConflictKey::File("data/libs/tables/inventorypresets.xml".into()),
        Choice::Custom("<InventoryPresets><!-- mine --></InventoryPresets>".into()),
    );
    let out = build(&mods, &game, &choices, &meta()).unwrap();
    let copy = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("InventoryPresets.xml"))
        .unwrap();
    let bytes = copy.held_bytes().expect("manual text generates content");
    assert_eq!(
        String::from_utf8_lossy(bytes),
        "<InventoryPresets><!-- mine --></InventoryPresets>"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detailed_lua_merge_hunks_and_manual_glue() {
    let dir = crate::util::temp_dir("merge-lua-detail");
    let game = dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("Data/Scripts")).unwrap();
    std::fs::write(
        dir.join("Data/Scripts/main.lua"),
        "local a = 1\nlocal b = 2\nlocal c = 3\nlocal d = 4\n",
    )
    .unwrap();
    // a changes line 1, b changes line 4: auto-merge both.
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Scripts/main.lua",
                b"local a = 10\nlocal b = 2\nlocal c = 3\nlocal d = 4\n",
            ),
            (
                "b",
                "Data/Scripts/main.lua",
                b"local a = 1\nlocal b = 2\nlocal c = 3\nlocal d = 40\n",
            ),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(p.lua_diffs.len(), 1);
    let preview = p.lua_diffs[0].preview.as_deref().unwrap();
    assert!(
        preview.contains("a = 10") && preview.contains("d = 40"),
        "{preview}"
    );
    // Manual glue text ships verbatim; broken Lua warns.
    let mut choices = HashMap::new();
    choices.insert(
        ConflictKey::File("data/scripts/main.lua".into()),
        Choice::Custom("local a = 10\n-- glue\nlocal d = 40\n".into()),
    );
    let out = build(&mods, &game, &choices, &meta()).unwrap();
    let copy = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("main.lua"))
        .unwrap();
    let bytes = copy.held_bytes().expect("manual text generates content");
    assert!(String::from_utf8_lossy(bytes).contains("-- glue"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detailed_merge_no_vanilla_and_lua_overlap() {
    let dir = crate::util::temp_dir("merge-detail-edge");
    let game = dir.to_string_lossy().into_owned();
    // No vanilla XML: additions union, differing same-id
    // attribute conflicts.
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Libs/Tables/custom.xml",
                b"<Root><Item id=\"x\" count=\"1\"/><Item id=\"only_a\"/></Root>",
            ),
            (
                "b",
                "Data/Libs/Tables/custom.xml",
                b"<Root><Item id=\"x\" count=\"2\"/><Item id=\"only_b\"/></Root>",
            ),
            ("a", "Data/Scripts/overlap.lua", b"local v = 1\n"),
            ("b", "Data/Scripts/overlap.lua", b"local v = 2\n"),
        ],
    );
    std::fs::create_dir_all(dir.join("Data/Scripts")).unwrap();
    std::fs::write(dir.join("Data/Scripts/overlap.lua"), "local v = 0\n").unwrap();
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert_eq!(p.xml_diffs.len(), 1, "{:?}", p.warnings);
    assert!(!p.xml_diffs[0].vanilla_found);
    let preview = p.xml_diffs[0].preview.as_deref().unwrap();
    assert!(
        preview.contains("only_a") && preview.contains("only_b"),
        "additions union without vanilla: {preview}"
    );
    assert_eq!(p.xml_diffs[0].conflict_count(), 1, "{:?}", p.xml_diffs[0]);
    // Overlapping Lua hunk conflicts per group.
    assert_eq!(p.lua_diffs.len(), 1, "{:?}", p.warnings);
    assert_eq!(p.lua_diffs[0].conflict_count(), 1, "{:?}", p.lua_diffs[0]);
    assert!(
        p.conflicts
            .iter()
            .any(|c| matches!(c.key, ConflictKey::Lua(_))),
        "{:?}",
        p.conflicts
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detailed_xml_merge_unknown_and_duplicate_rows() {
    let dir = crate::util::temp_dir("merge-xml-unknown");
    let game = dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    std::fs::write(
        dir.join("Data/thing.xml"),
        "<Root><Known id=\"a\"/><Weird custom=\"1\"><Deep x=\"y\"/></Weird>\
         <Row id=\"dup\" v=\"1\"/><Row id=\"dup\" v=\"2\"/></Root>",
    )
    .unwrap();
    // a tweaks Known; b tweaks second duplicate row only.
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/thing.xml",
                b"<Root><Known id=\"a\" extra=\"yes\"/><Weird custom=\"1\"><Deep x=\"y\"/></Weird><Row id=\"dup\" v=\"1\"/><Row id=\"dup\" v=\"2\"/></Root>",
            ),
            (
                "b",
                "Data/thing.xml",
                b"<Root><Known id=\"a\"/><Weird custom=\"1\"><Deep x=\"y\"/></Weird><Row id=\"dup\" v=\"1\"/><Row id=\"dup\" v=\"3\"/></Root>",
            ),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    let preview = p.xml_diffs[0].preview.as_deref().unwrap();
    assert!(
        preview.contains("Weird") && preview.contains("Deep"),
        "{preview}"
    );
    assert!(preview.contains("extra=\"yes\""), "{preview}");
    assert!(
        preview.contains("v=\"1\"") && preview.contains("v=\"3\""),
        "duplicate rows both carried: {preview}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detailed_xml_merge_removal_and_identity_case() {
    let dir = crate::util::temp_dir("merge-xml-removal-case");
    let game = dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    std::fs::write(
        dir.join("Data/presets.xml"),
        "<Root><Preset name=\"guard\"/><Preset name=\"merchant\"/></Root>",
    )
    .unwrap();
    // a/b keep merchant vanilla (changing other things), c
    // removes merchant: the only merchant change is the
    // removal, so it auto-takes instead of being ignored.
    let (a, b, c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/presets.xml",
                b"<Root><Preset name=\"guard\"/><Preset name=\"merchant\"/><Preset name=\"bandit\"/></Root>",
            ),
            (
                "b",
                "Data/presets.xml",
                b"<Root><Preset name=\"guard\"/><Preset name=\"merchant\"/><Preset name=\"rogue\"/></Root>",
            ),
            (
                "c",
                "Data/presets.xml",
                b"<Root><Preset name=\"guard\"/></Root>",
            ),
            // Identity attr/tag casing differs per mod: same row.
            (
                "a",
                "Data/items.xml",
                b"<Root><ITEM Id=\"sword\" count=\"2\"/></Root>",
            ),
            (
                "b",
                "Data/items.xml",
                b"<Root><Item id=\"sword\" count=\"1\"/><Item id=\"shield\"/></Root>",
            ),
        ],
    );
    std::fs::write(
        dir.join("Data/items.xml"),
        "<Root><Item id=\"sword\" count=\"1\"/></Root>",
    )
    .unwrap();
    let mods = [&a, &b, &c];
    let p = plan(&mods, &game);
    let presets = p
        .xml_diffs
        .iter()
        .find(|d| d.dest.ends_with("presets.xml"))
        .unwrap();
    let preview = presets.preview.as_deref().unwrap();
    assert!(
        !preview.contains("merchant"),
        "removal auto-takes: {preview}"
    );
    assert!(
        preview.contains("bandit") && preview.contains("rogue"),
        "{preview}"
    );
    assert_eq!(presets.conflict_count(), 0, "{presets:?}");
    let items = p
        .xml_diffs
        .iter()
        .find(|d| d.dest.ends_with("items.xml"))
        .unwrap();
    let preview = items.preview.as_deref().unwrap();
    assert_eq!(
        preview.matches("sword").count(),
        1,
        "casing-variant identity is one row: {preview}"
    );
    assert!(preview.contains("count=\"2\""), "{preview}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detailed_xml_merge_child_reorder() {
    let dir = crate::util::temp_dir("merge-xml-reorder");
    let game = dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    std::fs::write(
        dir.join("Data/presets.xml"),
        "<Root><Preset name=\"guard\"/><Preset name=\"merchant\"/><Preset name=\"bandit\"/></Root>",
    )
    .unwrap();
    // a reorders bandit first; b only tweaks merchant.
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/presets.xml",
                b"<Root><Preset name=\"bandit\"/><Preset name=\"guard\"/><Preset name=\"merchant\"/></Root>",
            ),
            (
                "b",
                "Data/presets.xml",
                b"<Root><Preset name=\"guard\"/><Preset name=\"merchant\" gold=\"5\"/><Preset name=\"bandit\"/></Root>",
            ),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    let diff = &p.xml_diffs[0];
    assert_eq!(diff.conflict_count(), 0, "{diff:?}");
    let preview = diff.preview.as_deref().unwrap();
    assert!(
        preview.find("bandit").unwrap() < preview.find("guard").unwrap(),
        "reorder auto-takes: {preview}"
    );
    assert!(preview.contains("gold=\"5\""), "{preview}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detailed_lua_merge_insertion_and_crlf() {
    let dir = crate::util::temp_dir("merge-lua-insert");
    let game = dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("Data/Scripts")).unwrap();
    // CRLF vanilla; a/b insert different glue at same point.
    std::fs::write(
        dir.join("Data/Scripts/x.lua"),
        "local a = 1\r\nlocal b = 2\r\n",
    )
    .unwrap();
    let (a, b, _c) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Scripts/x.lua",
                b"local a = 1\n-- glue a\nlocal b = 2\n",
            ),
            (
                "b",
                "Data/Scripts/x.lua",
                b"local a = 1\n-- glue b\nlocal b = 2\n",
            ),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert_eq!(p.lua_diffs.len(), 1, "{:?}", p.warnings);
    assert_eq!(
        p.lua_diffs[0].conflict_count(),
        1,
        "same-point distinct insertions conflict: {:?}",
        p.lua_diffs[0]
    );
    assert!(!p.lua_diffs[0].identical_to_vanilla);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lua_and_adb_only_metadata_mods_merge_without_false_warning() {
    // The reported shape: Fast Ladders (Lua + root mod.xml)
    // and Adb Merged (four .adb), both metadata-loaded with
    // empty parsed pools. No "nothing to merge" warning,
    // provenance counts scripts/adb and contributions.
    let dir = crate::util::temp_dir("merge-reported");
    let game = dir.to_string_lossy().into_owned();
    let ladders = dir.join("Mods/fast_ladders");
    std::fs::create_dir_all(ladders.join("Data/Scripts/Entities/Others")).unwrap();
    std::fs::write(
        ladders.join("Data/Scripts/Entities/Others/Ladder.lua"),
        "-- ladder",
    )
    .unwrap();
    std::fs::write(ladders.join("mod.xml"), "<mod/>").unwrap();
    std::fs::write(
        ladders.join("mod.manifest"),
        "<mod><modid>fast_ladders</modid><name>Fast Ladders</name><version>1.0</version></mod>",
    )
    .unwrap();
    let adb = dir.join("Mods/adb_merged");
    std::fs::create_dir_all(adb.join("Data/Animations/Mannequin/ADB")).unwrap();
    for name in ["human", "woman", "horse", "dog"] {
        std::fs::write(
            adb.join(format!("Data/Animations/Mannequin/ADB/{name}.adb")),
            "adb",
        )
        .unwrap();
    }
    std::fs::write(
        adb.join("mod.manifest"),
        "<mod><modid>adb_merged</modid><name>Adb Merged</name><version>1.0</version></mod>",
    )
    .unwrap();
    let a = crate::services::load_mod_metadata(&ladders);
    let b = crate::services::load_mod_metadata(&adb);
    assert!(a.is_metadata() && b.is_metadata());
    assert!(a.items.is_empty() && b.items.is_empty());

    let p = plan(&[&a, &b], &game);
    assert!(
        !p.warnings.iter().any(|w| w.contains("nothing to merge")),
        "{:?}",
        p.warnings
    );
    assert_eq!(p.stats.scripts, 1);
    assert_eq!(p.stats.adb, 4);
    assert_eq!(p.stats.files, 6);

    let out = build(&[&a, &b], &game, &HashMap::new(), &meta()).unwrap();
    assert_eq!(out.copies.len(), 6);
    for expected in [
        "inventory: 1 scripts, 1 xml files; contributed 2 loose files",
        "inventory: 4 adb; contributed 4 loose files",
        "loose files include 1 scripts, 4 adb",
        "Data/Scripts/Entities/Others/Ladder.lua <- #1 fast_ladders",
        "Data/Animations/Mannequin/ADB/human.adb <- #2 adb_merged",
    ] {
        assert!(
            out.provenance.contains(expected),
            "missing {expected:?} in:\n{}",
            out.provenance
        );
    }
    assert!(!out.provenance.contains("nothing to merge"));
    assert_eq!(out.data.content[crate::inventory::ContentKind::Script], 1);
    assert_eq!(out.data.content[crate::inventory::ContentKind::Adb], 4);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn genuinely_empty_mod_still_warns() {
    let a = cfg_mod("a", &[("x", "1")]);
    let empty = ModData::new("empty", "Empty", "", "me", "1.0", "2026");
    let p = plan(&[&a, &empty], "");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("'Empty' has no content (nothing to merge from it)")),
        "{:?}",
        p.warnings
    );
}

// ── Pak merge ─────────────────────────────────────────────────────────

/// One mod folder with manifest + cfg + localization pak +
/// the given Data paks (name, entries) and loose Data files.
type PakFixture<'a> = (&'a str, Vec<(&'a str, Vec<u8>)>);

fn pak_merge_fixture(
    dir: &std::path::Path,
    paks: &[PakFixture<'_>],
    loose: &[(&str, &[u8])],
) -> ModData {
    let folder = dir.join("Mods/multi");
    std::fs::create_dir_all(folder.join("Data")).unwrap();
    std::fs::create_dir_all(folder.join("Localization")).unwrap();
    std::fs::write(
        folder.join("mod.manifest"),
        "<mod><modid>multi</modid><name>Multi Pak</name><version>2.0</version></mod>",
    )
    .unwrap();
    std::fs::write(folder.join("mod.cfg"), "foo = 1\n").unwrap();
    crate::pak::write_pak(
        &folder.join("Localization/English_xml.pak"),
        &[(
            "text__multi.xml".into(),
            br"<Table><Row><Cell>ui_multi</Cell><Cell/><Cell>Multi</Cell></Row></Table>".to_vec(),
        )],
    )
    .unwrap();
    for (name, entries) in paks {
        let entries: Vec<(String, Vec<u8>)> = entries
            .iter()
            .map(|(n, b)| ((*n).into(), b.clone()))
            .collect();
        crate::pak::write_pak(&folder.join("Data").join(name), &entries).unwrap();
    }
    for (rel, body) in loose {
        let path = folder.join("Data").join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    crate::services::load_mod_metadata(&folder)
}

fn perk_xml(buff: &str) -> Vec<u8> {
    format!(
        r#"<database><perks><perk perk_id="eee4fd1d-461d-4915-997c-1d6d4ba67f5f" buff_params="{buff}"/></perks></database>"#
    )
    .into_bytes()
}

#[test]
fn pak_merge_table_rows_conflict_like_different_mods() {
    let dir = crate::util::temp_dir("pak-merge-tables");
    let game = dir.to_string_lossy().into_owned();
    let m = pak_merge_fixture(
        &dir,
        &[
            (
                "a_tables.pak",
                vec![("Libs/Tables/rpg/perk__multi.xml", perk_xml("strength+5"))],
            ),
            (
                "b_tables.pak",
                vec![("Libs/Tables/rpg/perk__multi.xml", perk_xml("strength+6"))],
            ),
        ],
        &[],
    );
    let summary = pak_merge_summary(&m, &game);
    let labels: Vec<&str> = summary.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["a_tables.pak", "b_tables.pak", "Loose files"]);
    assert!(pak_merge_worthwhile(&summary));
    assert_eq!(
        summary[0].content[crate::inventory::ContentKind::TableXml],
        1
    );

    // Same row, different attribute: an item conflict, not
    // a whole-file pick. Config/localization seed from the
    // original once (no per-pak self-conflict).
    let p = plan_pak_merge(&m, &game, LooseStrategy::Manual);
    assert_eq!(
        p.conflicts.len(),
        1,
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert_eq!(p.stats.config, 1);
    assert_eq!(p.stats.localization, 1);
    assert!(
        !p.warnings.iter().any(|w| w.contains("nothing to merge")),
        "{:?}",
        p.warnings
    );
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let out = build_pak_merge(&m, &game, &ch, LooseStrategy::Manual, &meta()).unwrap();
    assert_eq!(out.data.items.len(), 1);
    assert_eq!(out.data.config.len(), 1);
    assert_eq!(
        out.data
            .localizations
            .values()
            .map(indexmap::IndexMap::len)
            .sum::<usize>(),
        1
    );
    for expected in [
        "1. a_tables.pak (a_tables)",
        "2. b_tables.pak (b_tables)",
        "Pak merge of 'Multi Pak' (multi)",
        "config, localization and manifest carried",
    ] {
        assert!(
            out.provenance.contains(expected),
            "missing {expected:?} in:\n{}",
            out.provenance
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_merge_adb_lua_dds_tbl_and_loose() {
    let dir = crate::util::temp_dir("pak-merge-kinds");
    let game = dir.to_string_lossy().into_owned();
    let adb = |tags: &str, anim: &str| {
        format!(
            r#"<AnimDB><FragmentList><Door><Fragment GUID="{{1}}" Tags="{tags}"><AnimLayer><Animation name="{anim}"/></AnimLayer></Fragment></Door></FragmentList></AnimDB>"#
        )
        .into_bytes()
    };
    // Vanilla Lua copy for the detailed hunk merge.
    std::fs::create_dir_all(dir.join("Data/Scripts")).unwrap();
    std::fs::write(dir.join("Data/Scripts/x.lua"), "local a = 1\nlocal b = 2\n").unwrap();
    let m = pak_merge_fixture(
        &dir,
        &[
            (
                "a.pak",
                vec![
                    ("Animations/db.adb", adb("a", "door_a")),
                    (
                        "Scripts/x.lua",
                        b"local a = 1\n-- glue a\nlocal b = 2\n".to_vec(),
                    ),
                    ("Objects/tex.dds", b"\x00main".to_vec()),
                    ("Objects/tex.dds.1", b"\x00mip-a".to_vec()),
                    ("Scripts/shared.lua", b"same".to_vec()),
                    ("Libs/Tables/rpg/perk2perk_exclusivity.tbl", Vec::new()),
                ],
            ),
            (
                "b.pak",
                vec![
                    ("Animations/db.adb", adb("b", "door_b")),
                    (
                        "Scripts/x.lua",
                        b"local a = 1\n-- glue b\nlocal b = 2\n".to_vec(),
                    ),
                    ("Objects/tex.dds", b"\x00main".to_vec()),
                    ("Objects/tex.dds.1", b"\x00mip-b".to_vec()),
                    ("Objects/tex.dds.a", b"\x00alpha".to_vec()),
                    ("Scripts/shared.lua", b"same".to_vec()),
                ],
            ),
        ],
        &[("Scripts/loose.lua", b"-- loose")],
    );
    let p = plan_pak_merge(&m, &game, LooseStrategy::Manual);
    // Detailed adb + lua conflicts and one split-DDS file
    // conflict; identical script dedupes; crasher dropped.
    assert_eq!(p.adb_diffs.len(), 1, "{:?}", p.warnings);
    assert_eq!(p.lua_diffs.len(), 1, "{:?}", p.warnings);
    assert!(
        p.conflicts
            .iter()
            .any(|c| c.kind() == ConflictKind::File && c.title.contains("tex.dds")),
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("crashes game startup")),
        "{:?}",
        p.warnings
    );
    assert_eq!(p.stats.identical, 1, "shared.lua identical in both paks");
    // Whatever does not resolve the texture (DDS is not a
    // loose file): pick b.pak's set whole; loose file packs
    // in as a copy.
    build_pak_merge(&m, &game, &HashMap::new(), LooseStrategy::Whatever, &meta()).unwrap_err();
    let mut ch = HashMap::new();
    let tex = p
        .conflicts
        .iter()
        .find(|c| c.title.contains("tex.dds"))
        .unwrap();
    ch.insert(tex.key.clone(), Choice::Mod(1));
    let out = build_pak_merge(&m, &game, &ch, LooseStrategy::Whatever, &meta()).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    for want in [
        "Data/Animations/db.adb",
        "Data/Scripts/x.lua",
        "Data/Scripts/shared.lua",
        "Data/Scripts/loose.lua",
        "Data/Objects/tex.dds",
        "Data/Objects/tex.dds.1",
        "Data/Objects/tex.dds.a",
    ] {
        assert!(
            dests.contains(&want.to_owned()),
            "missing {want}: {dests:?}"
        );
    }
    assert!(
        !dests
            .iter()
            .any(|d| d.to_ascii_lowercase().ends_with(".tbl")),
        "{dests:?}"
    );
    assert!(
        out.provenance.contains("3. Loose files (loose_files)"),
        "{}",
        out.provenance
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_merge_single_pak_not_worthwhile_and_loose_only_is() {
    let dir = crate::util::temp_dir("pak-merge-single");
    let game = dir.to_string_lossy().into_owned();
    let m = pak_merge_fixture(
        &dir,
        &[("only.pak", vec![("Scripts/x.lua", b"-- x".to_vec())])],
        &[],
    );
    let summary = pak_merge_summary(&m, &game);
    assert!(
        !pak_merge_worthwhile(&summary),
        "one pak + localization only: {summary:?}"
    );
    // Loose Data content beside the pak makes it worthwhile.
    std::fs::write(dir.join("Mods/multi/Data/loose.lua"), "-- loose").unwrap();
    let summary = pak_merge_summary(&m, &game);
    assert!(pak_merge_worthwhile(&summary), "{summary:?}");
    let _ = std::fs::remove_dir_all(&dir);

    // No pak at all, loose only: consolidation creates one.
    let dir = crate::util::temp_dir("pak-merge-loose-only");
    let game = dir.to_string_lossy().into_owned();
    let m = pak_merge_fixture(&dir, &[], &[("Scripts/x.lua", b"-- x")]);
    let summary = pak_merge_summary(&m, &game);
    assert!(pak_merge_worthwhile(&summary), "{summary:?}");
    let out = build_pak_merge(&m, &game, &HashMap::new(), LooseStrategy::Manual, &meta()).unwrap();
    assert_eq!(out.copies.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_merge_exports_exactly_one_data_pak() {
    // The GUI flow end to end: build the pak merge, export
    // with merge copies + single_data_pak, and the new mod
    // folder holds exactly Data/<modid>.pak with every
    // source entry; the original keeps its two paks.
    let dir = crate::util::temp_dir("pak-merge-export");
    let game = dir.to_string_lossy().into_owned();
    let m = pak_merge_fixture(
        &dir,
        &[
            (
                "a.pak",
                vec![
                    ("Libs/Tables/rpg/perk__multi.xml", perk_xml("strength+5")),
                    ("Scripts/a.lua", b"-- a".to_vec()),
                ],
            ),
            (
                "b.pak",
                vec![
                    ("Scripts/b.lua", b"-- b".to_vec()),
                    ("Objects/thing.mtl", b"<Material/>".to_vec()),
                ],
            ),
        ],
        &[("Scripts/loose.lua", b"-- loose")],
    );
    let mut meta = meta();
    meta.id = "multi_pak".into();
    meta.name = "Multi Pak (single pak)".into();
    let out = build_pak_merge(&m, &game, &HashMap::new(), LooseStrategy::Manual, &meta).unwrap();
    let mut data = out.data;
    let config = dir.join("config");
    let done = crate::services::export_mod_full(
        &mut data,
        &game,
        &config,
        crate::services::ExportOptions {
            allow_incomplete_load: false,
            single_data_pak: true,
            pak_split_limit: None,
            loose_overrides_last: false,
        },
        Some(crate::services::MergePrefiles {
            copies: &out.copies,
            provenance: &out.provenance,
        }),
    )
    .unwrap();
    assert!(
        !done
            .outcome
            .warnings
            .iter()
            .any(|w| w.contains("single-Data-pak export left")),
        "{:?}",
        done.outcome.warnings
    );
    let exported = dir.join("Mods/multi_pak/Data");
    let paks: Vec<String> = std::fs::read_dir(&exported)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    assert_eq!(paks, ["multi_pak.pak"]);
    let entries = crate::pak::read_entries(&exported.join("multi_pak.pak")).unwrap();
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    for want in [
        "Scripts/a.lua",
        "Scripts/b.lua",
        "Scripts/loose.lua",
        "Objects/thing.mtl",
    ] {
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case(want)),
            "missing {want}: {names:?}"
        );
    }
    assert!(
        names
            .iter()
            .any(|n| n.to_ascii_lowercase().contains("perk")),
        "perk rows staged in: {names:?}"
    );
    // Original untouched: still two Data paks.
    let original: Vec<String> = std::fs::read_dir(dir.join("Mods/multi/Data"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    assert_eq!(original.len(), 2, "{original:?}");
    assert!(dir.join("Mods/multi_pak/merge-provenance.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn disk_pak_mod(dir: &std::path::Path, id: &str, entries: &[(&str, &[u8])]) -> ModData {
    let folder = dir.join(format!("Mods/{id}"));
    std::fs::create_dir_all(folder.join("Data")).unwrap();
    std::fs::write(
        folder.join("mod.manifest"),
        format!("<mod><modid>{id}</modid><name>{id}</name><version>1.0</version></mod>"),
    )
    .unwrap();
    let entries: Vec<(String, Vec<u8>)> = entries
        .iter()
        .map(|(n, b)| ((*n).into(), b.to_vec()))
        .collect();
    crate::pak::write_pak(&folder.join(format!("Data/{id}.pak")), &entries).unwrap();
    crate::services::load_mod(&folder)
}

#[test]
fn merge_after_source_deleted_uses_memory_and_output_survives() {
    let dir = crate::util::temp_dir("merge-memory");
    let game = dir.to_string_lossy().into_owned();
    let a = disk_pak_mod(
        &dir,
        "a",
        &[
            ("Textures/a.dds", b"DDS-a"),
            ("Textures/a.dds.1", b"DDS-a1"),
            ("Scripts/shared.lua", b"-- a\n"),
        ],
    );
    let b = disk_pak_mod(
        &dir,
        "b",
        &[
            ("Objects/b.mtl", b"<Material/>"),
            ("Scripts/shared.lua", b"-- a\n"),
        ],
    );
    assert!(!a.carried.is_empty());
    // Delete a's folder after full load: merge from memory.
    std::fs::remove_dir_all(dir.join("Mods/a")).unwrap();
    let mods = [&a, &b];
    let p = plan_with(&mods, &game, LooseStrategy::Manual);
    assert!(
        p.conflicts.is_empty(),
        "{:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    let out = build_with(
        &mods,
        &game,
        &HashMap::new(),
        LooseStrategy::Manual,
        &meta(),
    )
    .unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| crate::util::slash_path(&c.dest))
        .collect();
    for want in [
        "Data/Textures/a.dds",
        "Data/Textures/a.dds.1",
        "Data/Objects/b.mtl",
    ] {
        assert!(dests.iter().any(|d| d == want), "missing {want}: {dests:?}");
    }
    assert!(
        out.provenance
            .contains("in-memory Data/a.pak:Textures/a.dds"),
        "{}",
        out.provenance
    );
    // Merged output holds copies: delete b too, apply+export still work.
    std::fs::remove_dir_all(dir.join("Mods/b")).unwrap();
    assert!(!out.data.carried.is_empty());
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    // Textures packed raw from memory, not loose.
    assert!(!folder.join("Data/Textures/a.dds").exists());
    let entries = crate::pak::read_entries(&folder.join("Data/merged.pak")).unwrap();
    let tex = entries
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("Textures/a.dds"))
        .expect("a.dds packed");
    assert_eq!(tex.data, b"DDS-a");
    let config = dir.join("config");
    let dest = dir.join("elsewhere/merged");
    crate::services::export_mod_as(
        &out.data,
        &game,
        &config,
        &dest,
        crate::services::ExportOptions::default(),
    )
    .unwrap();
    let mut found = Vec::new();
    crate::pak::collect_files(&dest, &mut found);
    let mut names = Vec::new();
    for file in found {
        if file.extension().is_some_and(|e| e == "pak") {
            for entry in crate::pak::read_entries(&file).unwrap() {
                names.push(entry.name.to_lowercase());
            }
        }
    }
    for want in ["textures/a.dds", "textures/a.dds.1", "objects/b.mtl"] {
        assert!(names.iter().any(|n| n == want), "missing {want}: {names:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_merge_after_folder_deleted_reconstructs_sources() {
    let dir = crate::util::temp_dir("pak-merge-memory");
    let game = dir.to_string_lossy().into_owned();
    let m = pak_merge_fixture(
        &dir,
        &[
            (
                "a.pak",
                vec![
                    ("Libs/Tables/rpg/perk__multi.xml", perk_xml("strength+5")),
                    ("Scripts/a.lua", b"-- a".to_vec()),
                    ("Textures/a.dds", b"DDS-a".to_vec()),
                ],
            ),
            (
                "b.pak",
                vec![
                    ("Scripts/b.lua", b"-- b".to_vec()),
                    ("Objects/b.mtl", b"<Material/>".to_vec()),
                ],
            ),
        ],
        &[],
    );
    let mut full = m;
    full.ensure_content_loaded(crate::services::IconLoading::All);
    assert!(!full.carried.is_empty());
    std::fs::remove_dir_all(dir.join("Mods/multi")).unwrap();

    let summary = pak_merge_summary(&full, &game);
    let labels: Vec<&str> = summary.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["a.pak", "b.pak"], "{labels:?}");
    assert!(pak_merge_worthwhile(&summary));

    let p = plan_pak_merge(&full, &game, LooseStrategy::Manual);
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("reconstructed from in-memory")),
        "{:?}",
        p.warnings
    );
    let out = build_pak_merge(
        &full,
        &game,
        &HashMap::new(),
        LooseStrategy::Manual,
        &meta(),
    )
    .unwrap();
    assert_eq!(out.data.items.len(), 1);
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| crate::util::slash_path(&c.dest))
        .collect();
    for want in [
        "Data/Scripts/a.lua",
        "Data/Scripts/b.lua",
        "Data/Textures/a.dds",
        "Data/Objects/b.mtl",
    ] {
        assert!(dests.iter().any(|d| d == want), "missing {want}: {dests:?}");
    }
    assert!(
        out.provenance
            .contains("reconstructed from in-memory content"),
        "{}",
        out.provenance
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn patch_tbl_shadows_rename_to_merged_modid() {
    let dir = crate::util::temp_dir("merge-tbl-rename");
    let game = dir.to_string_lossy().into_owned();
    // big_perks shape: shadows under an old merged suffix
    // inside a pak, plus a binary patch .tbl.
    let a_data = dir.join("Mods/big_perks/Data");
    std::fs::create_dir_all(&a_data).unwrap();
    crate::pak::write_pak(
        &a_data.join("data.pak"),
        &[
            (
                "Libs/Tables/rpg/perk__merged_mod_aqmltcvt.tbl".into(),
                Vec::new(),
            ),
            (
                "Libs/Tables/rpg/buff__merged_mod_aqmltcvt.tbl".into(),
                b"binary-buff".to_vec(),
            ),
        ],
    )
    .unwrap();
    // small_perks: same perk shadow under its own suffix
    // (identical 0-byte: dedupes at the renamed dest) and a
    // differing binary buff .tbl (collision at renamed dest).
    let b_data = dir.join("Mods/small_perks/Data");
    std::fs::create_dir_all(&b_data).unwrap();
    crate::pak::write_pak(
        &b_data.join("small_perks.pak"),
        &[
            ("Libs/Tables/rpg/perk__small_perks.tbl".into(), Vec::new()),
            (
                "Libs/Tables/rpg/buff__small_perks.tbl".into(),
                b"other-buff".to_vec(),
            ),
        ],
    )
    .unwrap();
    let a = cfg_mod("big_perks", &[]);
    let b = cfg_mod("small_perks", &[]);
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert_eq!(
        p.conflicts.len(),
        1,
        "only the differing buff .tbl collides: {:?}",
        p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
    );
    assert!(
        p.warnings.iter().any(|w| w.contains("patch .tbl")),
        "{:?}",
        p.warnings
    );
    // Choice keyed from the plan (placeholder id) resolves
    // the build under the real merged id.
    let mut ch = HashMap::new();
    ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
    let mut meta = meta();
    meta.id = "all_perks".into();
    let out = build(&mods, &game, &ch, &meta).unwrap();
    let dests: Vec<String> = out
        .copies
        .iter()
        .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        dests.contains(&"Data/Libs/Tables/rpg/perk__all_perks.tbl".to_owned()),
        "{dests:?}"
    );
    assert!(
        dests.contains(&"Data/Libs/Tables/rpg/buff__all_perks.tbl".to_owned()),
        "{dests:?}"
    );
    assert!(
        !dests.iter().any(|d| d.contains("merged_mod_aqmltcvt")
            || d.contains("__small_perks.tbl")
            || d.contains("__big_perks.tbl")),
        "old suffixes gone: {dests:?}"
    );
    assert_eq!(
        dests
            .iter()
            .filter(|d| d.ends_with("perk__all_perks.tbl"))
            .count(),
        1,
        "identical shadows dedupe"
    );
    // Picked binary content ships verbatim under new name.
    let folder = dir.join("Mods/all_perks");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    assert_eq!(
        std::fs::read(folder.join("Data/Libs/Tables/rpg/buff__all_perks.tbl")).unwrap(),
        b"other-buff"
    );
    assert!(
        out.provenance.contains("patch .tbl renamed"),
        "{}",
        out.provenance
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn template_rows_never_dup_and_lua_loader_generated() {
    // nukuhack's 63-perk merge: official-tool template rows
    // (`<perk perk_id=""/>` in every mod) kept-both into
    // merged_perks_dup02..dup27.pak, whose template tables
    // shadowed the real ones (lexicographic pak order);
    // and no merged_perks.lua entry point, so the shipped
    // armdayperk.lua/elp.lua never ran.
    let dir = crate::util::temp_dir("merge-template-lua");
    let game = dir.to_string_lossy().into_owned();
    let template_perk = "<perk autolearnable=\"false\" icon_id=\"\" level=\"\" \
        perk_id=\"\" perk_name=\"\" perk_ui_desc=\"\" perk_ui_lore_desc=\"\" \
        perk_ui_name=\"\" stat_selector=\"\" visibility=\"\"/>";
    let template_companion = "<perk_companion companion_type_id=\"\" \
        forward_perk_id=\"\" perk_id=\"\"/>";
    let mut mods: Vec<ModData> = Vec::new();
    for (id, perk_id, scripts) in [
        (
            "armdayperk",
            "11111111-1111-4111-8111-111111111111",
            vec![
                (
                    "Scripts/Mods/armdayperk.lua",
                    "local SS_ModPath = \"mods/armdayperk/\"\n-- armday\n",
                ),
                ("Scripts/Mods/armdayperk.luaBACKUP", "-- backup\n"),
            ],
        ),
        (
            "elp",
            "22222222-2222-4222-8222-222222222222",
            vec![
                (
                    "Scripts/Mods/elp.lua",
                    "Script.ReloadScript('Scripts/Mods/elp_weapons.lua')\n",
                ),
                ("Scripts/Mods/elp_weapons.lua", "-- weapons\n"),
            ],
        ),
        (
            "mounted_knight",
            "33333333-3333-4333-8333-333333333333",
            vec![],
        ),
    ] {
        let folder = dir.join(format!("Mods/{id}"));
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<mod><modid>{id}</modid><name>{id}</name><version>1.0</version></mod>"),
        )
        .unwrap();
        let perk_xml = format!(
            "<database><perks version=\"1\">\
             <perk perk_id=\"{perk_id}\" perk_name=\"{id}\"/>{template_perk}{template_perk}\
             </perks></database>"
        );
        let companion_xml = format!(
            "<database><perk_companions version=\"1\">{template_companion}\
             </perk_companions></database>"
        );
        let mut entries = vec![
            (
                format!("Libs/Tables/rpg/perk__{id}.xml"),
                perk_xml.into_bytes(),
            ),
            (
                format!("Libs/Tables/rpg/perk_companion__{id}.xml"),
                companion_xml.into_bytes(),
            ),
        ];
        for (inner, body) in scripts {
            entries.push((inner.to_owned(), body.as_bytes().to_vec()));
        }
        crate::pak::write_pak(&folder.join(format!("Data/{id}.pak")), &entries).unwrap();
        let m = crate::services::load_mod(&folder);
        assert_eq!(m.items.len(), 1, "{id}: template rows are not items");
        assert!(
            m.load_warnings
                .iter()
                .any(|w| w.contains("3 empty-id template rows ignored")),
            "{id} warnings: {:?}",
            m.load_warnings
        );
        mods.push(m);
    }
    let refs: Vec<&ModData> = mods.iter().collect();
    let p = plan(&refs, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(p.stats.duplicate_ids, 0);
    assert_eq!(p.stats.items, 3, "only the real perks");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("hardcodes its old mod path")),
        "hardcoded-path warning: {:?}",
        p.warnings
    );
    let mut meta = meta();
    meta.id = "merged_perks".into();
    let out = build(&refs, &game, &HashMap::new(), &meta).unwrap();
    assert_eq!(out.data.items.len(), 3);
    assert!(
        out.provenance.contains("empty-id template rows ignored"),
        "{}",
        out.provenance
    );
    assert!(
        out.provenance.contains(
            "generated entry-point loader Scripts/Mods/merged_perks.lua loads \
                       Scripts/Mods/armdayperk.lua, Scripts/Mods/elp.lua"
        ),
        "{}",
        out.provenance
    );
    // Loader copy: ordered LoadScripts, no sibling/backup.
    let loader = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("Scripts/Mods/merged_perks.lua"))
        .expect("loader copy");
    let loader_text = String::from_utf8(loader.held_bytes().unwrap().to_vec()).unwrap();
    let arm = loader_text.find("armdayperk.lua").unwrap();
    let elp = loader_text.find("\"Scripts/Mods/elp.lua\"").unwrap();
    assert!(arm < elp, "selection order: {loader_text}");
    assert!(!loader_text.contains("elp_weapons"), "{loader_text}");
    assert!(!loader_text.contains("BACKUP"), "{loader_text}");
    // Originals byte-identical.
    let arm_copy = out
        .copies
        .iter()
        .find(|c| c.dest.ends_with("Scripts/Mods/armdayperk.lua"))
        .unwrap();
    assert_eq!(
        arm_copy.held_bytes().unwrap(),
        b"local SS_ModPath = \"mods/armdayperk/\"\n-- armday\n"
    );

    // Export the merged mod: no _dup paks, one real perk
    // table (no template row), loader + scripts in data.pak,
    // validate has no missing-entry / dummy-row findings.
    let folder = dir.join("Mods/merged_perks");
    std::fs::create_dir_all(&folder).unwrap();
    let mut data = out.data;
    let config = dir.join("config");
    crate::services::export_mod_full(
        &mut data,
        &game,
        &config,
        crate::services::ExportOptions::default(),
        Some(crate::services::MergePrefiles {
            copies: &out.copies,
            provenance: &out.provenance,
        }),
    )
    .unwrap();
    let mut paks: Vec<String> = std::fs::read_dir(folder.join("Data"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    paks.sort();
    assert_eq!(
        paks,
        ["data.pak", "merged_perks.pak"],
        "no _dup paks: {paks:?}"
    );
    let main = crate::pak::read_entries(&folder.join("Data/merged_perks.pak")).unwrap();
    let perk_table = main
        .iter()
        .find(|e| e.name.ends_with("perk__merged_perks.xml"))
        .expect("real perk table");
    let perk_text = String::from_utf8_lossy(&perk_table.data);
    assert_eq!(perk_text.matches("<perk ").count(), 3, "{perk_text}");
    assert!(!perk_text.contains("perk_id=\"\""), "{perk_text}");
    assert!(
        !main
            .iter()
            .any(|e| e.name.contains("perk_companion__merged_perks")),
        "template-only table exports no file: {:?}",
        main.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    let data_pak = crate::pak::read_entries(&folder.join("Data/data.pak")).unwrap();
    let names: Vec<&str> = data_pak.iter().map(|e| e.name.as_str()).collect();
    for want in [
        "Scripts/Mods/merged_perks.lua",
        "Scripts/Mods/armdayperk.lua",
        "Scripts/Mods/armdayperk.luaBACKUP",
        "Scripts/Mods/elp.lua",
        "Scripts/Mods/elp_weapons.lua",
    ] {
        assert!(names.contains(&want), "{want} in {names:?}");
    }
    let report = crate::validate::validate_mod_folder(&folder).unwrap();
    assert!(
        !report.findings.iter().any(|f| matches!(
            f.kind,
            crate::validate::FindingKind::MissingLuaEntryPoint
                | crate::validate::FindingKind::DummyEmptyIdRow
        )),
        "findings: {:?}",
        report.findings
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ── bundle select ───────────────────────────────────────────

const BUNDLE_PERK: &str = "11111111-1111-4111-8111-111111111111";
const BUNDLE_BUFF: &str = "22222222-2222-4222-8222-222222222222";

fn german() -> Language {
    Language::all()
        .find(|l| l.name() == "German")
        .expect("German in language table")
}

/// One mod shipping a perk + its buff (linked by a
/// PerkBuff row), localization in two languages and an
/// icon — every connected part differing by `tag`.
fn bundle_mod(id: &str, tag: &str) -> ModData {
    let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
    let perk = crate::model::ItemEntry::by_class("Perk").unwrap();
    let buff = crate::model::ItemEntry::by_class("Buff").unwrap();
    let link = crate::model::ItemEntry::by_class("PerkBuff").unwrap();
    m.items.push(ModItem::with_attributes(
        perk,
        BUNDLE_PERK,
        "Tables.pak:Libs/Tables/rpg/perk.xml",
        vec![
            Attribute::string("perk_id", BUNDLE_PERK),
            Attribute::string("perk_name", tag),
            Attribute::string("perk_ui_name", "perk_bundle_name"),
            Attribute::string("icon_id", "perk_bundle"),
        ],
    ));
    m.items.push(ModItem::with_attributes(
        buff,
        BUNDLE_BUFF,
        "Tables.pak:Libs/Tables/rpg/buff.xml",
        vec![
            Attribute::string("buff_id", BUNDLE_BUFF),
            Attribute::string("buff_name", tag),
            Attribute::string("buff_ui_name", "buff_bundle_name"),
            Attribute::string("icon_id", "perk_bundle"),
        ],
    ));
    m.items.push(ModItem::with_attributes(
        link,
        format!("{BUNDLE_PERK}+{BUNDLE_BUFF}"),
        "Tables.pak:Libs/Tables/rpg/perk_buff.xml",
        vec![
            Attribute::string("perk_id", BUNDLE_PERK),
            Attribute::string("buff_id", BUNDLE_BUFF),
        ],
    ));
    let mut en = indexmap::IndexMap::new();
    en.insert("perk_bundle_name".to_owned(), format!("{tag} perk"));
    en.insert("buff_bundle_name".to_owned(), format!("{tag} buff"));
    m.localizations.insert(Language::ENGLISH, en);
    let mut de = indexmap::IndexMap::new();
    de.insert("perk_bundle_name".to_owned(), format!("{tag} Perk DE"));
    m.localizations.insert(german(), de);
    m.push_icon(crate::model::Icon {
        data: format!("DDS-{tag}").into_bytes(),
        path: ItemPath::new(
            Some("Icons.pak"),
            "Libs/UI/Textures/Icons/Perks/perk_bundle.dds",
        ),
    });
    m
}

fn bundle_opp<'a>(plan: &'a ModMergePlan, class: &str) -> &'a BundleOpportunity {
    plan.bundles
        .iter()
        .find(|o| o.class == class)
        .unwrap_or_else(|| panic!("{class} bundle opportunity in {:?}", plan.bundles.len()))
}

fn bundle_choices(plan: &ModMergePlan, base: usize, take: bool) -> HashMap<ConflictKey, Choice> {
    let opp = bundle_opp(plan, "Perk");
    let ConflictKey::BundleBase(ikey) = &opp.key else {
        panic!("bundle key shape");
    };
    let mut ch = HashMap::new();
    ch.insert(opp.key.clone(), Choice::Mod(base));
    ch.insert(
        ConflictKey::BundleTake(ikey.clone()),
        Choice::BundleToggle(take),
    );
    ch
}

fn attr_of<'a>(out: &'a MergeOutput, class: &str, name: &str) -> &'a str {
    out.data
        .items
        .iter()
        .find(|i| i.entry.class == class)
        .and_then(|i| i.attributes().iter().find(|a| a.name == name))
        .map(|a| match &a.value {
            AttrValue::Str(v) => v.as_str(),
            _ => panic!("string attr"),
        })
        .expect("attr present")
}

#[test]
fn bundle_pick_takes_lang_icon_and_related_row() {
    let a = bundle_mod("a", "alpha");
    let b = bundle_mod("b", "beta");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    let opp = bundle_opp(&p, "Perk");
    let candidate = opp.candidate(0).expect("candidate a");
    // Preview: row + related buff + both loc keys + icon.
    let kinds: Vec<BundlePartKind> = candidate.parts.iter().map(|part| part.kind).collect();
    assert!(kinds.contains(&BundlePartKind::RelatedRow), "{kinds:?}");
    assert_eq!(
        kinds
            .iter()
            .filter(|k| **k == BundlePartKind::Localization)
            .count(),
        2
    );
    assert!(kinds.contains(&BundlePartKind::Icon), "{kinds:?}");
    assert!(
        candidate.parts.iter().all(|part| matches!(
            part.status,
            BundlePartStatus::Follows | BundlePartStatus::Carried
        )),
        "{:?}",
        candidate
            .parts
            .iter()
            .map(|p| (p.label.clone(), p.status))
            .collect::<Vec<_>>()
    );
    // One bundle pick resolves every connected conflict.
    let ch = bundle_choices(&p, 0, true);
    let resolved = bundle_resolved_keys(&p.bundles, &ch, &p.conflicts);
    assert_eq!(resolved.len(), p.conflicts.len(), "all conflicts defaulted");
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(attr_of(&out, "Perk", "perk_name"), "alpha");
    assert_eq!(attr_of(&out, "Buff", "buff_name"), "alpha");
    assert_eq!(
        out.data.localizations[&Language::ENGLISH]["perk_bundle_name"],
        "alpha perk"
    );
    assert_eq!(
        out.data.localizations[&german()]["perk_bundle_name"],
        "alpha Perk DE"
    );
    assert_eq!(out.data.icons()[0].data, b"DDS-alpha");
    assert!(
        out.provenance.contains("Bundle picks")
            && out.provenance.contains("whole row from #1 a")
            && out.provenance.contains("connected bundle follows"),
        "{}",
        out.provenance
    );
}

#[test]
fn bundle_explicit_icon_pick_overrides_default() {
    // Back-track: after a bundle pick, explicitly picking
    // the connected icon from the other mod wins.
    let a = bundle_mod("a", "alpha");
    let b = bundle_mod("b", "beta");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    let mut ch = bundle_choices(&p, 0, true);
    let icon_key = p
        .conflicts
        .iter()
        .find(|c| c.kind() == ConflictKind::Icon)
        .expect("icon conflict")
        .key
        .clone();
    ch.insert(icon_key, Choice::Mod(1));
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(out.data.icons()[0].data, b"DDS-beta", "explicit icon wins");
    assert_eq!(attr_of(&out, "Buff", "buff_name"), "alpha", "rest follows");
    assert!(
        out.provenance
            .contains("explicit pick overrides bundle default"),
        "{}",
        out.provenance
    );
}

#[test]
fn bundle_unchecked_part_stays_manual() {
    let a = bundle_mod("a", "alpha");
    let b = bundle_mod("b", "beta");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    let opp = bundle_opp(&p, "Perk");
    let ConflictKey::BundleBase(ikey) = &opp.key else {
        panic!("bundle key shape");
    };
    let mut ch = bundle_choices(&p, 0, true);
    ch.insert(
        ConflictKey::BundlePart(ikey.clone(), "loc:perk_bundle_name".into()),
        Choice::BundleToggle(false),
    );
    // The unchecked key's conflicts are manual again.
    let resolved = bundle_resolved_keys(&p.bundles, &ch, &p.conflicts);
    assert!(
        !resolved
            .keys()
            .any(|k| matches!(k, ConflictKey::Loc(_, key) if key == "perk_bundle_name")),
        "{resolved:?}"
    );
    build(&mods, "", &ch, &meta()).unwrap_err();
    // Picking them explicitly (from the loser) completes it.
    for c in &p.conflicts {
        if matches!(&c.key, ConflictKey::Loc(_, key) if key == "perk_bundle_name") {
            ch.insert(c.key.clone(), Choice::Mod(1));
        }
    }
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(
        out.data.localizations[&Language::ENGLISH]["perk_bundle_name"],
        "beta perk"
    );
    assert_eq!(
        out.data.localizations[&Language::ENGLISH]["buff_bundle_name"],
        "alpha buff",
        "checked parts still follow"
    );
    assert!(
        out.provenance.contains("unchecked by user, left manual"),
        "{}",
        out.provenance
    );
}

#[test]
fn bundle_change_base_rederives_keeps_explicit() {
    let a = bundle_mod("a", "alpha");
    let b = bundle_mod("b", "beta");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    let mut ch = bundle_choices(&p, 0, true);
    // Explicit English text from a, then change base to b:
    // defaults re-derive to b, the explicit pick survives.
    let en_key = p
        .conflicts
        .iter()
        .find(|c| {
            matches!(&c.key, ConflictKey::Loc(stem, key)
                if stem == Language::ENGLISH.pak_stem() && key == "perk_bundle_name")
        })
        .expect("english loc conflict")
        .key
        .clone();
    ch.insert(en_key, Choice::Mod(0));
    let opp = bundle_opp(&p, "Perk");
    ch.insert(opp.key.clone(), Choice::Mod(1));
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(attr_of(&out, "Perk", "perk_name"), "beta");
    assert_eq!(attr_of(&out, "Buff", "buff_name"), "beta");
    assert_eq!(
        out.data.localizations[&Language::ENGLISH]["perk_bundle_name"],
        "alpha perk",
        "explicit pick survives base change"
    );
    assert_eq!(
        out.data.localizations[&german()]["perk_bundle_name"],
        "beta Perk DE",
        "default re-derived from new base"
    );
    assert_eq!(out.data.icons()[0].data, b"DDS-beta");
}

#[test]
fn bundle_third_mod_part_is_separate_conflict() {
    let a = bundle_mod("a", "alpha");
    let b = bundle_mod("b", "beta");
    let c = bundle_mod("c", "gamma");
    let mods = [&a, &b, &c];
    let p = plan(&mods, "");
    let opp = bundle_opp(&p, "Perk");
    let candidate = opp.candidate(0).expect("candidate a");
    for part in &candidate.parts {
        if part.kind != BundlePartKind::Row {
            // Identical join row carries; every differing
            // part is separate with a third mod.
            assert!(
                matches!(
                    part.status,
                    BundlePartStatus::Separate | BundlePartStatus::Carried
                ),
                "{} should be separate with a third mod, got {:?}",
                part.label,
                part.status
            );
        }
    }
    let mut ch = bundle_choices(&p, 0, true);
    // Only the row itself defaults; connected parts ask.
    let resolved = bundle_resolved_keys(&p.bundles, &ch, &p.conflicts);
    assert!(
        resolved
            .keys()
            .all(|k| matches!(k, ConflictKey::ItemAttr(ikey, _) if ikey.contains("Perk|"))),
        "{resolved:?}"
    );
    build(&mods, "", &ch, &meta()).unwrap_err();
    for conflict in &p.conflicts {
        if !resolved.contains_key(&conflict.key) {
            ch.insert(conflict.key.clone(), Choice::Mod(2));
        }
    }
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(attr_of(&out, "Perk", "perk_name"), "alpha", "row from base");
    assert_eq!(attr_of(&out, "Buff", "buff_name"), "gamma", "part picked");
    assert!(
        out.provenance
            .contains("separate conflict, not swept along"),
        "{}",
        out.provenance
    );
}

#[test]
fn bundle_toggle_off_row_only_and_merge_wide_default() {
    let a = bundle_mod("a", "alpha");
    let b = bundle_mod("b", "beta");
    let mods = [&a, &b];
    let p = plan(&mods, "");
    // Toggle off: only the row defaults.
    build(&mods, "", &bundle_choices(&p, 0, false), &meta()).unwrap_err();
    // Merge-wide default on, no per-pick toggle: follows.
    let opp = bundle_opp(&p, "Perk");
    let mut ch = HashMap::new();
    ch.insert(opp.key.clone(), Choice::Mod(0));
    ch.insert(ConflictKey::BundleDefault, Choice::BundleToggle(true));
    let out = build(&mods, "", &ch, &meta()).unwrap();
    assert_eq!(attr_of(&out, "Buff", "buff_name"), "alpha");
    // Per-pick off beats the merge-wide default.
    let ConflictKey::BundleBase(ikey) = &opp.key else {
        panic!("bundle key shape");
    };
    ch.insert(
        ConflictKey::BundleTake(ikey.clone()),
        Choice::BundleToggle(false),
    );
    build(&mods, "", &ch, &meta()).unwrap_err();
}

#[test]
fn bundle_loser_only_kept_and_missing_noted() {
    let a = bundle_mod("a", "alpha");
    let mut b = bundle_mod("b", "beta");
    // German buff text only the loser ships: kept, listed.
    b.localizations
        .get_mut(&german())
        .expect("de")
        .insert("buff_bundle_name".to_owned(), "beta Buff DE".to_owned());
    let mods = [&a, &b];
    let p = plan(&mods, "");
    let out = build(&mods, "", &bundle_choices(&p, 0, true), &meta()).unwrap();
    assert_eq!(
        out.data.localizations[&german()]["buff_bundle_name"],
        "beta Buff DE",
        "loser-only text is kept, not deleted"
    );
    assert!(
        out.provenance.contains("beta Buff DE"),
        "{}",
        out.provenance
    );

    // Referenced loc key / icon shipped by nobody: missing
    // in the preview, not a silent gap.
    let bare = |id: &str, tag: &str| {
        let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
        let perk = crate::model::ItemEntry::by_class("Perk").unwrap();
        m.items.push(ModItem::with_attributes(
            perk,
            BUNDLE_PERK,
            "Tables.pak:Libs/Tables/rpg/perk.xml",
            vec![
                Attribute::string("perk_id", BUNDLE_PERK),
                Attribute::string("perk_name", tag),
                Attribute::string("perk_ui_name", "perk_nowhere_name"),
                Attribute::string("icon_id", "perk_nowhere"),
            ],
        ));
        m
    };
    let (x, y) = (bare("x", "one"), bare("y", "two"));
    let p = plan(&[&x, &y], "");
    let candidate = bundle_opp(&p, "Perk").candidate(0).expect("candidate");
    assert!(
        candidate
            .parts
            .iter()
            .filter(|part| part.status == BundlePartStatus::Missing)
            .count()
            >= 2,
        "{:?}",
        candidate
            .parts
            .iter()
            .map(|p| (p.label.clone(), p.status))
            .collect::<Vec<_>>()
    );
}

#[test]
fn bundle_split_dds_set_follows_and_third_mod_blocks() {
    // Split parts live outside the icon pool (carried pak
    // entries): the set follows the bundle pick, verified
    // against the real variants — a third differing set
    // surfaces as its own file conflict.
    let dir = crate::util::temp_dir("merge-bundle-split");
    let game = dir.to_string_lossy().into_owned();
    let with_split = |id: &str, tag: &str| {
        let mut m = bundle_mod(id, tag);
        m.carried.push(crate::model::CarriedEntry::new(
            "Data/Libs/UI/Textures/Icons/Perks/perk_bundle.dds.1".into(),
            Some("Data/Icons.pak".into()),
            format!("MIP-{tag}").into_bytes(),
        ));
        m
    };
    let a = with_split("a", "alpha");
    let b = with_split("b", "beta");
    let p = plan(&[&a, &b], &game);
    let out = build(&[&a, &b], &game, &bundle_choices(&p, 0, true), &meta()).unwrap();
    let mip = out
        .copies
        .iter()
        .find(|c| c.dest.to_string_lossy().ends_with("perk_bundle.dds.1"))
        .expect("split part shipped");
    assert_eq!(mip.held_bytes(), Some(b"MIP-alpha".as_slice()));

    let c = with_split("c", "gamma");
    let mods = [&a, &b, &c];
    let p = plan(&mods, &game);
    let mut ch = bundle_choices(&p, 0, true);
    // Resolve everything except the split set explicitly
    // from a; the set itself must still ask (third mod).
    for conflict in &p.conflicts {
        if !matches!(&conflict.key, ConflictKey::File(key) if key.ends_with("perk_bundle.dds")) {
            ch.insert(conflict.key.clone(), Choice::Mod(0));
        }
    }
    build(&mods, &game, &ch, &meta()).unwrap_err();
    let file_key = p
        .conflicts
        .iter()
        .find(|c| matches!(&c.key, ConflictKey::File(key) if key.ends_with("perk_bundle.dds")))
        .expect("split set conflict")
        .key
        .clone();
    ch.insert(file_key, Choice::Mod(2));
    let out = build(&mods, &game, &ch, &meta()).unwrap();
    let mip = out
        .copies
        .iter()
        .find(|c| c.dest.to_string_lossy().ends_with("perk_bundle.dds.1"))
        .expect("split part shipped");
    assert_eq!(mip.held_bytes(), Some(b"MIP-gamma".as_slice()));
    let _ = std::fs::remove_dir_all(&dir);
}

// ── Progress / cancel ─────────────────────────────────────────

/// Sink recording every checkpoint, cancelling when
/// `cancel_at` first matches.
fn recording_sink(
    cancel_at: Option<MergePhase>,
) -> (
    MergeProgressSink,
    std::sync::Arc<std::sync::Mutex<Vec<MergeProgress>>>,
) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_seen = std::sync::Arc::clone(&seen);
    let sink: MergeProgressSink = std::sync::Arc::new(move |progress| {
        sink_seen.lock().unwrap().push(progress);
        Some(progress.phase) != cancel_at
    });
    (sink, seen)
}

#[test]
fn plan_progress_reports_phases_and_cancel_discards_plan() {
    let a = cfg_mod("a", &[("x", "1")]);
    let b = cfg_mod("b", &[("x", "2")]);
    let mods = [&a, &b];

    let (sink, seen) = recording_sink(None);
    let p = plan_with_progress(&mods, "", LooseStrategy::Manual, Some(&sink)).unwrap();
    assert_eq!(p.conflicts.len(), 1, "same plan as the sync shape");
    let phases: Vec<MergePhase> = seen.lock().unwrap().iter().map(|p| p.phase).collect();
    assert_eq!(phases.first(), Some(&MergePhase::LoadingSources));
    for phase in [MergePhase::Bundles, MergePhase::Config, MergePhase::Items] {
        assert!(phases.contains(&phase), "phase {phase:?} reported");
    }
    // Loading counts sources, not a bare spinner.
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.phase == MergePhase::LoadingSources && p.done == 2 && p.total == 2));

    // Cancel at the first checkpoint: no plan at all.
    let (sink, _seen) = recording_sink(Some(MergePhase::LoadingSources));
    assert_eq!(
        plan_with_progress(&mods, "", LooseStrategy::Manual, Some(&sink)).unwrap_err(),
        MergeCancelled
    );
    // Cancel mid-run: still no partial plan.
    let (sink, _seen) = recording_sink(Some(MergePhase::Config));
    assert_eq!(
        plan_with_progress(&mods, "", LooseStrategy::Manual, Some(&sink)).unwrap_err(),
        MergeCancelled
    );
}

#[test]
fn build_cancel_is_distinct_from_failure_and_writes_nothing() {
    let dir = crate::util::temp_dir("merge-cancel");
    let game = dir.to_string_lossy().into_owned();
    let mut mods = Vec::new();
    for id in ["a", "b"] {
        let folder = dir.join(format!("Mods/{id}"));
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<mod><modid>{id}</modid><name>{id}</name></mod>"),
        )
        .unwrap();
        std::fs::write(folder.join(format!("Data/{id}.lua")), "-- lua\n").unwrap();
        mods.push(crate::services::load_mod_metadata(&folder));
    }
    let refs: Vec<&ModData> = mods.iter().collect();

    let (sink, seen) = recording_sink(None);
    let out = build_with_progress(
        &refs,
        &game,
        &HashMap::new(),
        LooseStrategy::Manual,
        &meta(),
        Some(&sink),
    )
    .unwrap();
    assert_eq!(out.copies.len(), 2);
    let phases: Vec<MergePhase> = seen.lock().unwrap().iter().map(|p| p.phase).collect();
    for phase in [
        MergePhase::CollectFiles,
        MergePhase::ResolveFiles,
        MergePhase::Materializing,
        MergePhase::Provenance,
    ] {
        assert!(phases.contains(&phase), "phase {phase:?} reported");
    }

    for phase in [
        MergePhase::LoadingSources,
        MergePhase::CollectFiles,
        MergePhase::Materializing,
    ] {
        let (sink, _seen) = recording_sink(Some(phase));
        assert_eq!(
            build_with_progress(
                &refs,
                &game,
                &HashMap::new(),
                LooseStrategy::Manual,
                &meta(),
                Some(&sink),
            )
            .unwrap_err(),
            MergeBuildError::Cancelled,
            "cancel at {phase:?}"
        );
    }
    // Nothing was written anywhere: build output exists
    // only as the returned value, cancelled or not.
    assert!(!dir.join("Mods/merged").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn folder_source_plan_and_build_cancel() {
    let dir = crate::util::temp_dir("merge-folder-cancel");
    let game = dir.join("game");
    std::fs::create_dir_all(&game).unwrap();
    let game = game.to_string_lossy().into_owned();
    let mut mods = Vec::new();
    for id in ["a", "b"] {
        let folder = dir.join(format!("downloads/{id}"));
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<mod><modid>{id}</modid><name>{id}</name></mod>"),
        )
        .unwrap();
        std::fs::write(folder.join(format!("Data/{id}.lua")), "-- lua\n").unwrap();
        let mut m = crate::services::load_mod_metadata(&folder);
        m.source_folder = Some(folder);
        mods.push(m);
    }
    let refs: Vec<&ModData> = mods.iter().collect();
    let (sink, _seen) = recording_sink(Some(MergePhase::ResolveFiles));
    assert_eq!(
        plan_folder_mods_with_progress(&refs, &game, LooseStrategy::Manual, Some(&sink))
            .unwrap_err(),
        MergeCancelled
    );
    let (sink, _seen) = recording_sink(Some(MergePhase::ResolveFiles));
    assert_eq!(
        build_folder_mods_with_progress(
            &refs,
            &game,
            &HashMap::new(),
            LooseStrategy::Manual,
            &meta(),
            Some(&sink),
        )
        .unwrap_err(),
        MergeBuildError::Cancelled
    );
    // Uncancelled folder build still works through the
    // progress shape.
    let (sink, _seen) = recording_sink(None);
    let out = build_folder_mods_with_progress(
        &refs,
        &game,
        &HashMap::new(),
        LooseStrategy::Manual,
        &meta(),
        Some(&sink),
    )
    .unwrap();
    assert_eq!(out.copies.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

// ── localization fallback fill ──────────────────────────────

fn lang(code: &str) -> Language {
    Language::from_any(code).expect("known language")
}

fn loc_mod(id: &str, langs: &[(&str, &[(&str, &str)])]) -> ModData {
    let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
    for (code, entries) in langs {
        let mut map = indexmap::IndexMap::new();
        for (k, v) in *entries {
            map.insert((*k).to_owned(), (*v).to_owned());
        }
        m.localizations.insert(lang(code), map);
    }
    m
}

#[test]
fn fallback_chain_parses_orders_and_ends_english() {
    assert_eq!(
        parse_fallback_chain("es, fr de").unwrap(),
        vec![lang("es"), lang("fr"), lang("de"), Language::ENGLISH]
    );
    // Duplicates drop, English already present stays put,
    // empty text is English alone, unknown names itself.
    assert_eq!(
        parse_fallback_chain("en, de, de").unwrap(),
        vec![Language::ENGLISH, lang("de")]
    );
    assert_eq!(parse_fallback_chain("").unwrap(), vec![Language::ENGLISH]);
    assert!(parse_fallback_chain("es, klingon")
        .unwrap_err()
        .contains("klingon"));
}

#[test]
fn loc_fallback_fill_never_overwrites_and_reports() {
    // a: en k1,k2 + de k1 (real) ; b: es k2, fr k3.
    // Merged shipped languages: en, de, es, fr.
    // Chain es -> fr -> de -> en.
    let a = loc_mod(
        "a",
        &[
            ("en", &[("k1", "one"), ("k2", "two")]),
            ("de", &[("k1", "eins"), ("k_empty", "")]),
        ],
    );
    let b = loc_mod("b", &[("es", &[("k2", "dos")]), ("fr", &[("k3", "trois")])]);
    let mods = [&a, &b];
    let options = MergeOptions {
        loose: LooseStrategy::Manual,
        loc_fallback: parse_fallback_chain("es, fr, de, en").unwrap(),
        loose_overrides_last: false,
    };
    let filled_plan = plan_with_options_progress(&mods, "", &options, None).unwrap();
    assert!(
        filled_plan.conflicts.is_empty(),
        "{:?}",
        filled_plan.conflicts
    );
    // de: k2 from es, k3 from fr; k_empty present (empty
    // is a real translation) so it is never filled over,
    // but other languages fill it from de.
    let de_fill = filled_plan
        .loc_fallback
        .iter()
        .find(|f| f.language == lang("de"))
        .expect("de fill reported");
    assert_eq!(
        de_fill.filled,
        vec![("k2".to_owned(), lang("es")), ("k3".to_owned(), lang("fr"))]
    );
    assert_eq!(filled_plan.stats.loc_filled, {
        filled_plan
            .loc_fallback
            .iter()
            .map(|f| f.filled.len())
            .sum::<usize>()
    });
    assert!(filled_plan.stats.loc_filled > 0);

    let out =
        build_with_options_progress(&mods, "", &HashMap::new(), &options, &meta(), None).unwrap();
    let de = &out.data.localizations[&lang("de")];
    assert_eq!(de["k1"], "eins", "real translation untouched");
    assert_eq!(de["k_empty"], "", "empty translation untouched");
    assert_eq!(de["k2"], "dos");
    assert_eq!(de["k3"], "trois");
    // English gains k3 from fr and k_empty from de.
    let en = &out.data.localizations[&Language::ENGLISH];
    assert_eq!(en["k3"], "trois");
    assert_eq!(en["k_empty"], "");
    // Provenance marks filled keys + honest wording.
    assert!(out.provenance.contains("Localization fallback fill: ON"));
    assert!(out.provenance.contains("unproven"));
    assert!(out
        .provenance
        .contains("German: k2 filled from Spanish (fallback, not a translation)"));

    // Off by default: no fill, no report, no section.
    let plain = build(&mods, "", &HashMap::new(), &meta()).unwrap();
    assert!(!plain.data.localizations[&lang("de")].contains_key("k2"));
    assert_eq!(plain.stats.loc_filled, 0);
    assert!(!plain.provenance.contains("fallback"));
    let plain_plan = plan(&mods, "");
    assert!(plain_plan.loc_fallback.is_empty());
}

#[test]
fn loc_fallback_does_not_invent_languages() {
    // Only English shipped: nothing to complete, chain
    // languages are not created.
    let a = loc_mod("a", &[("en", &[("k1", "one")])]);
    let b = loc_mod("b", &[("en", &[("k2", "two")])]);
    let options = MergeOptions {
        loc_fallback: parse_fallback_chain("es, en").unwrap(),
        ..MergeOptions::default()
    };
    let out = build_with_options_progress(&[&a, &b], "", &HashMap::new(), &options, &meta(), None)
        .unwrap();
    assert_eq!(out.data.localizations.len(), 1);
    assert_eq!(out.stats.loc_filled, 0);
}

#[test]
fn merge_inserted_fragments_carry_their_comments() {
    // .adb: mod a inserts a fragment (with attached and
    // inner comments) vanilla lacks; mod b keeps vanilla.
    // The merged output keeps vanilla's comment AND a's
    // inserted-fragment comments, provenance counts them.
    let dir = crate::util::temp_dir("merge-comment-attachment");
    let game = dir.to_string_lossy().into_owned();
    let frag = |guid: &str, anim: &str| {
        format!(
            r#"<Fragment GUID="{guid}"><AnimLayer><Animation name="{anim}"/></AnimLayer></Fragment>"#
        )
    };
    let vanilla = format!(
        "<AnimDB FragDef=\"f.xml\"><FragmentList><!-- vanilla door --><Door>{}</Door></FragmentList></AnimDB>",
        frag("{1}", "one")
    );
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    crate::pak::write_pak(
        &dir.join("Data/Animations.pak"),
        &[("Animations/db.adb".into(), vanilla.clone().into_bytes())],
    )
    .unwrap();
    let a_db = format!(
        "<AnimDB FragDef=\"f.xml\"><FragmentList><Door>{}\n<!-- a's new fragment -->\n<Fragment GUID=\"{{3}}\"><!-- inner note --><AnimLayer><Animation name=\"three\"/></AnimLayer></Fragment></Door></FragmentList></AnimDB>",
        frag("{1}", "one")
    );
    let (a, b, _) = loose_mods(
        &dir,
        &[
            ("a", "Data/Animations/db.adb", a_db.as_bytes()),
            ("b", "Data/Animations/db.adb", vanilla.as_bytes()),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(p.adb_diffs[0].carried_comments, 2, "{:?}", p.adb_diffs[0]);
    let out = build(&mods, &game, &HashMap::new(), &meta()).unwrap();
    assert!(
        out.provenance.contains("merge comment attachment")
            && out.provenance.contains("2 comment(s) carried"),
        "{}",
        out.provenance
    );
    let folder = dir.join("Mods/merged");
    std::fs::create_dir_all(&folder).unwrap();
    apply_copies(&folder, &out.copies, &out.provenance).unwrap();
    let text = std::fs::read_to_string(folder.join("Data/Animations/db.adb")).unwrap();
    assert!(text.contains("<!-- vanilla door -->"), "{text}");
    assert!(text.contains("<!-- a's new fragment -->"), "{text}");
    assert!(text.contains("<!-- inner note -->"), "{text}");
    assert!(text.contains("\"three\""), "{text}");

    // Detailed XML: same shape — inserted preset carries
    // its comment, vanilla layout/comment survive.
    std::fs::create_dir_all(dir.join("Data/Libs/Tables")).unwrap();
    std::fs::write(
        dir.join("Data/Libs/Tables/InventoryPresets.xml"),
        "<InventoryPresets><!-- vanilla presets --><Preset name=\"guard\"><Item id=\"sword\" count=\"1\"/></Preset></InventoryPresets>",
    )
    .unwrap();
    let (a, b, _) = loose_mods(
        &dir,
        &[
            (
                "a",
                "Data/Libs/Tables/InventoryPresets.xml",
                b"<InventoryPresets><Preset name=\"guard\"><Item id=\"sword\" count=\"1\"/></Preset>\n<!-- bandit gear -->\n<Preset name=\"bandit\"><Item id=\"dagger\" count=\"2\"/></Preset></InventoryPresets>",
            ),
            (
                "b",
                "Data/Libs/Tables/InventoryPresets.xml",
                b"<InventoryPresets><Preset name=\"guard\"><Item id=\"sword\" count=\"2\"/></Preset></InventoryPresets>",
            ),
        ],
    );
    let mods = [&a, &b];
    let p = plan(&mods, &game);
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(p.xml_diffs[0].carried_comments, 1, "{:?}", p.xml_diffs[0]);
    let preview = p.xml_diffs[0].preview.as_deref().unwrap();
    assert!(preview.contains("<!-- vanilla presets -->"), "{preview}");
    assert!(preview.contains("<!-- bandit gear -->"), "{preview}");
    assert!(
        preview.contains("bandit") && preview.contains("count=\"2\""),
        "{preview}"
    );
    let out = build(&mods, &game, &HashMap::new(), &meta()).unwrap();
    assert!(
        out.provenance.contains("1 comment(s) carried"),
        "{}",
        out.provenance
    );
    let _ = std::fs::remove_dir_all(&dir);
}
