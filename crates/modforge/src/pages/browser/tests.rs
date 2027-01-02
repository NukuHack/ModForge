//! Tests for `browser` (split out of `browser.rs` for readability).

use super::{editor_kind_for, BrowserKind};

#[test]
fn editor_kind_classification() {
    let cases = [
        ("Libs/UI/Textures/Icons/x.dds", Some(BrowserKind::Textures)),
        ("a/b.dds.1", Some(BrowserKind::Textures)),
        ("Objects/rock_dif.tif", Some(BrowserKind::Textures)),
        ("Objects/rock_dif.TIFF", Some(BrowserKind::Textures)),
        ("Quests/img_jeskyne-SQ15.jpg", Some(BrowserKind::Textures)),
        ("Objects/tex.png", Some(BrowserKind::Textures)),
        ("Objects/tex.webp", Some(BrowserKind::Textures)),
        ("Scripts/Mods/m.lua", Some(BrowserKind::Scripts)),
        (r"Libs\Tables\item\food.XML", Some(BrowserKind::Items)),
        (
            r"Localization\English\text.xml",
            Some(BrowserKind::Localization),
        ),
        ("Entities/e.ent", Some(BrowserKind::Scripts)),
        ("Objects/x.mtl", Some(BrowserKind::Materials)),
        ("Animations/x.adb", Some(BrowserKind::Adb)),
        ("Music/x.ogg", Some(BrowserKind::Audio)),
        ("Libs/Tables/item/food.xml", Some(BrowserKind::Items)),
        ("Libs/Storm/storm.xml", Some(BrowserKind::Storm)),
        (
            "Localization/English/text.xml",
            Some(BrowserKind::Localization),
        ),
        ("Objects/model.cgf", None),
        ("readme.txt", None),
    ];
    for (path, want) in cases {
        assert_eq!(editor_kind_for(path, "loose"), want, "{path}");
    }
    // Bare inners of a localization pak (any casing) are
    // localization by source, vanilla names included.
    for source in [
        "Localization/english_xml.pak",
        "localization/ENGLISH_XML.PAK",
        "english_xml.pak",
        "Czech.pak",
    ] {
        assert_eq!(
            editor_kind_for("text_ui.xml", source),
            Some(BrowserKind::Localization),
            "{source}"
        );
        assert_eq!(
            editor_kind_for("TEXT__My_Mod.XML", source),
            Some(BrowserKind::Localization),
            "{source}"
        );
    }
}
#[test]
fn ctrl_f_targets_each_kinds_own_list() {
    for (kind, search_id) in [
        (BrowserKind::Files, "files_search"),
        (BrowserKind::Items, "item_search"),
        (BrowserKind::Storm, "item_search"),
        (BrowserKind::Localization, "lang_search"),
        (BrowserKind::Textures, "files_search"),
        (BrowserKind::Audio, "audio_search"),
        (BrowserKind::Materials, "materials_search"),
        (BrowserKind::Adb, "adb_search"),
        (BrowserKind::Scripts, "scripts_search"),
    ] {
        assert_eq!(kind.search_id(), search_id, "{kind:?}");
    }
}

#[test]
fn typed_editor_files_are_specially_handled_in_census() {
    // The Files file-type census grouping derives from the
    // same classification as the editor jump; pin the
    // contract so the popup can never call a file with a
    // dedicated editor "not parsed".
    use modforge_core::files::{handling_of, FileHandling};
    for (inner, source) in [
        ("Libs/UI/Textures/Icons/x.dds", "loose"),
        ("a/b.dds.1", "loose"),
        ("Objects/rock_dif.tif", "loose"),
        ("Scripts/Mods/m.lua", "loose"),
        ("Libs/Tables/item/food.xml", "loose"),
        ("Localization/English/text.xml", "loose"),
        ("text_ui.xml", "Localization/english_xml.pak"),
        ("Entities/e.ent", "loose"),
        ("Objects/x.mtl", "loose"),
        ("Animations/x.adb", "loose"),
        ("Music/x.ogg", "loose"),
        ("Libs/Storm/storm.xml", "loose"),
    ] {
        assert!(editor_kind_for(inner, source).is_some(), "{inner}");
        assert_eq!(
            handling_of(inner, source),
            FileHandling::Special,
            "{inner} in {source}"
        );
    }
    // Raster images jump to Textures (big preview there
    // and in Files), so the census calls them specially
    // handled; flac/bank are not decoded.
    assert_eq!(
        editor_kind_for("Objects/tex.png", "loose"),
        Some(BrowserKind::Textures)
    );
    assert_eq!(
        handling_of("Objects/tex.png", "loose"),
        FileHandling::Special
    );
    assert_eq!(editor_kind_for("Music/x.flac", "loose"), None);
    assert_eq!(
        handling_of("Music/x.flac", "loose"),
        FileHandling::NotParsed
    );
    assert_eq!(
        handling_of("Music/x.bank", "loose"),
        FileHandling::NotParsed
    );
}
