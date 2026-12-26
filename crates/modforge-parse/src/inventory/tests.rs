use super::*;

#[test]
fn classify_covers_every_kind() {
    for (dest, kind) in [
        ("Data/Libs/Tables/rpg/perk.xml", ContentKind::TableXml),
        ("Libs/Tables/rpg/perk.xml", ContentKind::TableXml),
        ("Data/Libs/Storm/storm.xml", ContentKind::Storm),
        ("Localization/English_xml.pak", ContentKind::Other),
        ("Localization/text_ui.xml", ContentKind::Localization),
        ("localization/TEXT__My_Mod.XML", ContentKind::Localization),
        // Bare pak-inner shapes (no folder context): the
        // patch-table filename itself is the identity.
        ("TEXT__My_Mod.XML", ContentKind::Localization),
        ("english_xml__my_mod.xml", ContentKind::Localization),
        ("LANG/text.xml", ContentKind::Localization),
        ("Data/LANG/text.xml", ContentKind::Localization),
        // …but a text__ table under Libs/Tables is a table.
        ("Libs/Tables/text__my_mod.xml", ContentKind::TableXml),
        ("Data/Localization/lang/text.xml", ContentKind::Localization),
        (
            "Data/Scripts/Entities/Others/Ladder.lua",
            ContentKind::Script,
        ),
        ("Data/Entities/door.ent", ContentKind::Entity),
        ("Data/Animations/Mannequin/ADB/human.adb", ContentKind::Adb),
        ("Data/Objects/rock.mtl", ContentKind::Material),
        ("Data/Textures/rock.dds", ContentKind::Texture),
        ("Data/Textures/rock.dds.1", ContentKind::Texture),
        ("Data/Textures/rock.tif", ContentKind::Texture),
        ("Data/Libs/UI/Textures/Icons/Perks/a.dds", ContentKind::Icon),
        ("Libs/UI/Textures/Icons/a.dds.2", ContentKind::Icon),
        ("Data/Sounds/hit.ogg", ContentKind::Audio),
        ("Data/Sounds/voice.bank", ContentKind::Audio),
        ("mod.xml", ContentKind::Xml),
        ("Data/Libs/UI/layout.xml", ContentKind::Xml),
        ("readme.txt", ContentKind::Other),
        ("Data/Animations/anim.caf", ContentKind::Other),
    ] {
        assert_eq!(classify_content(dest), kind, "{dest}");
    }
    assert!(is_pool_represented("Data/Libs/Tables/rpg/perk.xml"));
    assert!(is_pool_represented("Localization/text.xml"));
    assert!(!is_pool_represented("Data/Scripts/x.lua"));
    assert!(!is_pool_represented("Data/Scripts/storm_notes.xml"));
    assert!(!is_pool_represented("Data/Localization/text.xml"));
    assert!(is_pool_represented("Data/Libs/Storm/storm.xml"));
    assert!(!is_pool_represented("mod.xml"));
}

fn write(path: &Path, body: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

#[test]
fn reported_lua_and_adb_mods_are_not_empty() {
    // The exact reported shape: Fast Ladders ships one Lua
    // + root mod.xml; Adb Merged ships four .adb files.
    // Both inventoried as non-empty with zero parsed pools.
    let dir = crate::util::temp_dir("inventory-reported");
    let ladders = dir.join("fast_ladders");
    write(
        &ladders.join("Data/Scripts/Entities/Others/Ladder.lua"),
        b"-- ladder",
    );
    write(&ladders.join("mod.xml"), b"<mod/>");
    write(&ladders.join("mod.manifest"), b"modid = fast_ladders");
    let inv = collect_mod_inventory(&ladders);
    assert_eq!(inv.counts[ContentKind::Script], 1);
    assert_eq!(inv.counts[ContentKind::Xml], 1);
    assert_eq!(inv.counts.total(), 2);
    assert_eq!(inv.counts.summary(), "1 scripts, 1 xml files");

    let adb = dir.join("adb_merged");
    for name in ["human", "woman", "horse", "dog"] {
        write(
            &adb.join(format!("Data/Animations/Mannequin/ADB/{name}.adb")),
            b"adb",
        );
    }
    let inv = collect_mod_inventory(&adb);
    assert_eq!(inv.counts[ContentKind::Adb], 4);
    assert!(!inv.counts.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pak_entries_split_dds_dedupe_and_icons() {
    let dir = crate::util::temp_dir("inventory-pak");
    let m = dir.join("m");
    // Loose script also inside the pak: one destination.
    write(&m.join("Data/Scripts/x.lua"), b"loose");
    write(&m.join("Data/_stage/junk.lua"), b"staging");
    write(&m.join("mod.cfg"), b"x=1");
    write(&m.join("merge-provenance.txt"), b"old");
    crate::pak::write_pak(
        &m.join("Data/data.pak"),
        &[
            ("Scripts/x.lua".into(), b"packed".to_vec()),
            ("Scripts/y.lua".into(), b"y".to_vec()),
            ("Animations/Mannequin/ADB/a.adb".into(), b"a".to_vec()),
            ("Textures/rock.dds".into(), b"d".to_vec()),
            ("Textures/rock.dds.1".into(), b"d1".to_vec()),
            ("Textures/rock.dds.2a".into(), b"d2".to_vec()),
            ("Libs/UI/Textures/Icons/i.dds".into(), b"i".to_vec()),
            ("Libs/UI/Textures/Icons/i.dds.1".into(), b"i1".to_vec()),
            ("Libs/Tables/rpg/perk.xml".into(), b"<x/>".to_vec()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &m.join("Localization/English_xml.pak"),
        &[("text_ui.xml".into(), b"<x/>".to_vec())],
    )
    .unwrap();
    // Root pak counts as Data.
    crate::pak::write_pak(
        &m.join("extra.pak"),
        &[("Objects/rock.mtl".into(), b"m".to_vec())],
    )
    .unwrap();
    let inv = collect_mod_inventory(&m);
    assert_eq!(
        inv.counts[ContentKind::Script],
        2,
        "loose/pak dedupe: {:?}",
        inv.counts
    );
    assert_eq!(inv.counts[ContentKind::Adb], 1);
    assert_eq!(
        inv.counts[ContentKind::Texture],
        1,
        "split-DDS set is one unit"
    );
    assert_eq!(
        inv.counts[ContentKind::Icon],
        1,
        "icon set separate from textures"
    );
    assert_eq!(inv.counts[ContentKind::TableXml], 1);
    assert_eq!(inv.counts[ContentKind::Localization], 1);
    assert_eq!(inv.counts[ContentKind::Material], 1);
    assert_eq!(inv.unreadable_paks, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unreadable_pak_warns_and_empty_mod_is_empty() {
    let dir = crate::util::temp_dir("inventory-bad-pak");
    let m = dir.join("m");
    write(&m.join("Data/broken.pak"), b"not a zip at all");
    let inv = collect_mod_inventory(&m);
    assert_eq!(inv.unreadable_paks, 1);
    assert_eq!(inv.warnings.len(), 1);
    assert!(inv.warnings[0].contains("broken.pak"), "{:?}", inv.warnings);
    assert!(inv.counts.is_empty());
    assert_eq!(inv.counts.summary(), "no files");

    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(collect_mod_inventory(&empty).counts.is_empty());
    assert!(collect_mod_inventory(&dir.join("missing"))
        .counts
        .is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
