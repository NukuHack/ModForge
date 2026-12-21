//! `ITEM_CATEGORY_INSTANCEABLE` table (split out of `data_tables.rs` so the
//! type definitions stay readable; rows are data, diff them as data).

use super::ItemCategory;

#[rustfmt::skip]
// Rows: (constant, instanceable).
pub static ITEM_CATEGORY_INSTANCEABLE: &[ItemCategory] = &[
    ItemCategory::new("MISC", true),
    ItemCategory::new("MELEE_WEAPON", true),
    ItemCategory::new("MISSILE_WEAPON", true),
    ItemCategory::new("AMMO", true),
    ItemCategory::new("ARMOR", true),
    ItemCategory::new("FOOD", true),
    ItemCategory::new("MONEY", true),
    ItemCategory::new("DICE_BADGE", true),
    ItemCategory::new("DOCUMENT", true),
    ItemCategory::new("CRAFTING_MATERIAL", true),
    ItemCategory::new("HERB", true),
    ItemCategory::new("ALCHEMY_BASE", true),
    ItemCategory::new("NPC_TOOL", true),
    ItemCategory::new("OINTMENT_ITEM", true),
    ItemCategory::new("POISON", true),
    ItemCategory::new("DIE", true),
    ItemCategory::new("HELMET", true),
    ItemCategory::new("KEY", true),
    ItemCategory::new("KEYRING", true),
    ItemCategory::new("QUICK_SLOT_CONTAINER", true),
    ItemCategory::new("ITEM", false),
    ItemCategory::new("PICKABLE_ITEM", false),
    ItemCategory::new("DIVISIBLE_ITEM", false),
    ItemCategory::new("WEAPON_EQUIP", false),
    ItemCategory::new("PLAYER_ITEM", false),
    ItemCategory::new("EQUIPPABLE_ITEM", false),
    ItemCategory::new("WEAPON", false),
    ItemCategory::new("CONSUMABLE_ITEM", false),
    ItemCategory::new("HOOD", true),
];
