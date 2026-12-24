//! Tests for `items` (split out of `items.rs` for readability).

use super::{classify_attr_link, AttrLink};

#[test]
fn relations_classify_by_shape() {
    assert_eq!(
        classify_attr_link("IconId", "boarRumpCooked", false),
        Some(AttrLink::Texture("boarRumpCooked".into()))
    );
    assert_eq!(
        classify_attr_link("UIName", "nm_boarRumpCooked", false),
        Some(AttrLink::Localization("nm_boarRumpCooked".into()))
    );
    assert_eq!(
        classify_attr_link("UIInfo", "in_boarRump", false),
        Some(AttrLink::Localization("in_boarRump".into()))
    );
    assert_eq!(
        classify_attr_link("Model", "manmade/x/skinned_deer_piece_c.cgf", false),
        Some(AttrLink::File("manmade/x/skinned_deer_piece_c.cgf".into()))
    );
    assert_eq!(
        classify_attr_link("UiSound", "consume_cake", true),
        Some(AttrLink::Item("consume_cake".into()))
    );
    // UiSound is an ItemUiSound id, never a localization key
    // (ui_ prefix) or an audio file.
    assert_eq!(
        classify_attr_link("UiSound", "ui_inv_item_weapon_shield", true),
        Some(AttrLink::Item("ui_inv_item_weapon_shield".into()))
    );
    assert_eq!(
        classify_attr_link("UiSound", "ui_inv_item_weapon_shield", false),
        Some(AttrLink::Unresolved)
    );
    assert_eq!(
        classify_attr_link("BlacksmithRecipeId", "r_sword", true),
        Some(AttrLink::Item("r_sword".into()))
    );
    assert_eq!(
        classify_attr_link("perk_id", "gone", false),
        Some(AttrLink::Unresolved)
    );
    assert_eq!(classify_attr_link("Weight", "1.5", false), None);
    assert_eq!(classify_attr_link("Name", "Boar rump", false), None);
}
