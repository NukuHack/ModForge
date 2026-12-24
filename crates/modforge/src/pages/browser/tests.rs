//! Tests for `browser` (split out of `browser.rs` for readability).

use super::{editor_kind_for, BrowserKind};

#[test]
fn editor_kind_classification() {
    let cases = [
        ("Libs/UI/Textures/Icons/x.dds", Some(BrowserKind::Textures)),
        ("a/b.dds.1", Some(BrowserKind::Textures)),
        ("Objects/rock_dif.tif", Some(BrowserKind::Textures)),
        ("Objects/rock_dif.TIFF", Some(BrowserKind::Textures)),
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
