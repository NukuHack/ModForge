//! Tests for `texture_refs` (split out for readability).

use super::*;
use crate::model::{Attribute, ItemEntry};

fn item(class: &str, id: &str, attrs: &[(&str, &str)]) -> ModItem {
    let entry = ItemEntry::by_class(class).unwrap();
    let mut it = ModItem::new(entry, id, format!("x:{}.xml", entry.file_name));
    *it.attributes_mut().unwrap() = attrs
        .iter()
        .map(|(n, v)| Attribute::string(n, *v))
        .collect();
    it
}

#[test]
fn ref_key_normalizes_case_separators_and_extensions() {
    assert_eq!(
        texture_ref_key("boarRumpCooked"),
        Some(TextureRefKey {
            stem: "boarrumpcooked".to_owned(),
            path: None,
        })
    );
    assert_eq!(
        texture_ref_key("Textures\\Defaults\\Black.DDS"),
        Some(TextureRefKey {
            stem: "black".to_owned(),
            path: Some("textures/defaults/black".to_owned()),
        })
    );
    // Material source extension and split parts name the
    // same shipped texture.
    assert_eq!(
        texture_ref_key("./objects/wood/wood_diff.tif")
            .unwrap()
            .path,
        Some("objects/wood/wood_diff".to_owned())
    );
    assert_eq!(
        texture_ref_key("objects/wood/wood_diff.dds.12a")
            .unwrap()
            .path,
        Some("objects/wood/wood_diff".to_owned())
    );
    assert_eq!(texture_ref_key(""), None);
    assert_eq!(texture_ref_key("  "), None);
    assert_eq!(texture_ref_key(".dds"), None);
    // Dots inside the stem survive; only the texture
    // extension is stripped.
    assert_eq!(
        texture_ref_key("icons/foo.bar.dds").unwrap().stem,
        "foo.bar"
    );
}

#[test]
fn icon_stem_matches_any_folder_case_insensitively() {
    let index = TextureRefIndex::build([
        (texture_ref_key("SwordIcon").unwrap(), "item-a"),
        (texture_ref_key("axe").unwrap(), "item-b"),
    ]);
    assert_eq!(
        index.referrers("Libs/UI/Textures/Icons/swordicon.dds"),
        [&"item-a"]
    );
    // A split part resolves to the same referrers as main.
    assert_eq!(
        index.referrers("Libs/UI/Textures/Icons/swordicon.dds.1"),
        [&"item-a"]
    );
    assert!(index
        .referrers("Libs/UI/Textures/Icons/mace.dds")
        .is_empty());
    // Capped lookup: exact total, capped rows, build order.
    let (total, rows) = index.referrers_capped("Libs/UI/Textures/Icons/swordicon.dds", 0);
    assert_eq!((total, rows.len()), (1, 0));
    let (total, rows) = index.referrers_capped("Libs/UI/Textures/Icons/mace.dds", 10);
    assert_eq!((total, rows.len()), (0, 0));
}

#[test]
fn path_refs_require_path_compatibility_not_just_stem() {
    let index = TextureRefIndex::build([
        (texture_ref_key("objects/a/wood_diff.tif").unwrap(), "mat-a"),
        (
            texture_ref_key("textures/defaults/black.dds").unwrap(),
            "mat-black",
        ),
    ]);
    assert_eq!(index.referrers("objects/a/wood_diff.dds"), [&"mat-a"]);
    // Same stem, different folder: a different texture.
    assert!(index.referrers("objects/b/wood_diff.dds").is_empty());
    // Inner path carries a pak prefix the ref omits.
    assert_eq!(
        index.referrers("libs/textures/defaults/black.dds"),
        [&"mat-black"]
    );
    // Ref carries a prefix the inner path omits.
    assert_eq!(index.referrers("defaults/black.dds"), [&"mat-black"]);
    // Partial segment is not a suffix match.
    assert!(index.referrers("xtextures/defaults/black.dds").is_empty());
}

#[test]
fn item_refs_mirror_the_forward_rule() {
    let row = item(
        "Perk",
        "p1",
        &[
            ("icon_id", "perk_speech"),
            ("IconId", "other_icon"),
            ("Model", "objects/sword.cgf"),
            ("Texture", "ui/textures/frame.dds"),
            ("UIName", "perk_speech_name"),
            ("icon", "  "),
        ],
    );
    let refs: Vec<(&str, &str)> = item_texture_refs(&row).collect();
    assert_eq!(
        refs,
        [
            ("icon_id", "perk_speech"),
            ("IconId", "other_icon"),
            ("Texture", "ui/textures/frame.dds"),
        ]
    );
    assert!(is_texture_ref_attr("Icon", "anything"));
    assert!(is_texture_ref_attr("Whatever", "x/y.DDS"));
    assert!(!is_texture_ref_attr("Whatever", "x/y.tif"));
    assert!(!is_texture_ref_attr("UIName", "some_key"));
}

#[test]
fn extract_pool_indices_and_parallel_path() {
    // Above the parallel threshold, indices stay exact and
    // order is pool order.
    let mut pool: Vec<ModItem> = (0..5000)
        .map(|i| item("Perk", &format!("p{i}"), &[("perk_name", "x")]))
        .collect();
    pool[0] = item("Perk", "p0", &[("icon_id", "first_icon")]);
    pool[4999] = item("Buff", "b", &[("icon_id", "last_icon")]);
    let refs = extract_item_texture_refs(&pool);
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].0, 0);
    assert_eq!(refs[0].2.stem, "first_icon");
    assert_eq!(refs[1].0, 4999);
    assert_eq!(refs[1].2.stem, "last_icon");
}

#[test]
fn material_refs_cover_root_and_sub_materials() {
    let file = MaterialFile::parse_str(
        r#"<Material Name="root" Shader="Illum">
            <Textures>
                <Texture Map="Diffuse" File="textures/defaults/black.dds"/>
                <Texture Map="Bumpmap" File=""/>
            </Textures>
            <SubMaterials>
                <Material Name="overlay">
                    <Textures>
                        <Texture Map="Diffuse" File="objects/a/wood_diff.tif"/>
                    </Textures>
                </Material>
            </SubMaterials>
        </Material>"#,
    )
    .unwrap();
    let refs: Vec<_> = material_texture_refs(&file).collect();
    assert_eq!(
        refs,
        [
            (None, Some("Diffuse"), "textures/defaults/black.dds"),
            (Some("overlay"), Some("Diffuse"), "objects/a/wood_diff.tif"),
        ]
    );
}

#[test]
fn index_counts_and_empty_lookup() {
    let index: TextureRefIndex<usize> = TextureRefIndex::default();
    assert!(index.is_empty());
    assert!(index.referrers("a/b.dds").is_empty());
    let index = TextureRefIndex::build([(texture_ref_key("x").unwrap(), 1)]);
    assert_eq!(index.len(), 1);
    assert!(!index.is_empty());
}
