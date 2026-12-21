//! Tests for `row_anchor` (split out of `row_anchor.rs` for readability).

use super::*;
use crate::model::ItemEntry;

fn perk(id: &str, path: &str) -> ModItem {
    ModItem::new(ItemEntry::by_class("Perk").unwrap(), id, path)
}

#[test]
fn anchor_finds_table_row_by_tag_and_id() {
    let root = crate::xml::parse_str(
        "<database><perks>\
         <perk perk_id=\"a\"/><perk perk_id=\"b\"/>\
         </perks><buffs><buff buff_id=\"b\"/></buffs></database>",
    )
    .unwrap();
    let anchor = RowAnchor::for_item(&perk("b", "Tables.pak:Libs/Tables/perk.xml"));
    // Second perk, not the buff with the same id.
    assert_eq!(anchor.find_in(&root), Some(vec![0, 1]));
    assert_eq!(anchor.check_in(&root), RowCheck::Present);
    let gone = RowAnchor::for_item(&perk("zzz", "Tables.pak:x.xml"));
    assert_eq!(gone.find_in(&root), None);
    assert_eq!(gone.check_in(&root), RowCheck::Missing);
}

#[test]
fn anchor_lang_key_needs_value_cell() {
    let root = crate::xml::parse_str(
        "<Table><Row><Cell>k1</Cell><Cell>k1</Cell><Cell>v</Cell></Row>\
         <Row><Cell>k2</Cell><Cell>k2</Cell></Row></Table>",
    )
    .unwrap();
    let k1 = RowAnchor::for_lang_key("k1");
    assert_eq!(k1.find_in(&root), Some(vec![0]));
    assert_eq!(k1.check_in(&root), RowCheck::Present);
    // Row exists but parse_table would skip it (no value
    // cell): the check must say missing, not present.
    let k2 = RowAnchor::for_lang_key("k2");
    assert_eq!(k2.find_in(&root), Some(vec![1]));
    assert_eq!(k2.check_in(&root), RowCheck::Missing);
    assert_eq!(
        RowAnchor::for_lang_key("nope").check_in(&root),
        RowCheck::Missing
    );
}

#[test]
fn resolve_item_file_pak_loose_and_missing() {
    let dir = crate::util::temp_dir("row-anchor");
    let data = dir.join("Data");
    std::fs::create_dir_all(data.join("Libs/Tables")).unwrap();
    crate::pak::write_pak(
        &data.join("Tables.pak"),
        &[("Libs/Tables/perk.xml".to_owned(), b"<database/>".to_vec())],
    )
    .unwrap();
    std::fs::write(data.join("Libs/Tables/loose.xml"), b"<database/>").unwrap();

    // Base game root = Data dir; mod root = mod folder.
    let item = perk("b", "Tables.pak:Libs/Tables/perk.xml");
    match resolve_item_file(&data, false, &item) {
        ContainingFile::Found(entry) => {
            assert_eq!(entry.inner, "Libs/Tables/perk.xml");
            assert_eq!(&*entry.source, "Tables.pak");
            assert!(entry.pak.is_some() && entry.loose.is_none());
        }
        other => panic!("expected found, got {other:?}"),
    }
    match resolve_item_file(&dir, true, &item) {
        ContainingFile::Found(entry) => assert_eq!(&*entry.source, "Data/Tables.pak"),
        other => panic!("expected found, got {other:?}"),
    }
    // Loose row resolves loose; pak row never substitutes
    // the loose namesake when its pak is absent.
    let loose = perk("b", "Libs/Tables/loose.xml");
    match resolve_item_file(&dir, true, &loose) {
        ContainingFile::Found(entry) => assert!(entry.loose.is_some()),
        other => panic!("expected loose, got {other:?}"),
    }
    let unexported = perk("b", "my_mod.pak:Libs/Tables/loose.xml");
    assert!(matches!(
        resolve_item_file(&dir, true, &unexported),
        ContainingFile::NotOnDisk(_)
    ));
    // Pak present, entry gone: reported, not substituted.
    let vanished = perk("b", "Tables.pak:Libs/Tables/gone.xml");
    assert!(matches!(
        resolve_item_file(&dir, true, &vanished),
        ContainingFile::RowNotInFile(_)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_lang_file_picks_dedupe_winner() {
    let dir = crate::util::temp_dir("row-anchor-lang");
    let loc = dir.join("Localization");
    std::fs::create_dir_all(&loc).unwrap();
    crate::pak::write_pak(
        &loc.join("English_xml.pak"),
        &[
            (
                "english_xml__my_mod.xml".to_owned(),
                b"<Table><Row><Cell>k</Cell><Cell>k</Cell><Cell>twin</Cell></Row></Table>".to_vec(),
            ),
            (
                "text__my_mod.xml".to_owned(),
                b"<Table><Row><Cell>k</Cell><Cell>k</Cell><Cell>winner</Cell></Row></Table>"
                    .to_vec(),
            ),
        ],
    )
    .unwrap();
    match resolve_lang_file(&dir, Language::ENGLISH, "k") {
        ContainingFile::Found(entry) => assert_eq!(entry.inner, "text__my_mod.xml"),
        other => panic!("expected found, got {other:?}"),
    }
    assert!(matches!(
        resolve_lang_file(&dir, Language::ENGLISH, "added_not_exported"),
        ContainingFile::RowNotInFile(_)
    ));
    assert!(matches!(
        resolve_lang_file(&dir.join("nope"), Language::ENGLISH, "k"),
        ContainingFile::NotOnDisk(_)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}
