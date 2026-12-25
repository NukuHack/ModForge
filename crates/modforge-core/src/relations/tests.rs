//! Tests for `relations` (split out of `relations.rs` for readability).

use super::*;
use crate::model::{Attribute, ItemEntry};

fn item(class: &str, id: &str, attrs: &[(&str, &str)]) -> ModItem {
    let entry = ItemEntry::by_class(class).unwrap();
    let mut it = ModItem::new(entry, id, format!("x:{}.xml", entry.file_name));
    *it.attributes_mut().unwrap() = attrs.iter().map(|(n, v)| Attribute::create(n, v)).collect();
    it
}

fn bundle(start: &ModItem, pool: &[ModItem]) -> Vec<ModItem> {
    let refs: Vec<&ModItem> = pool.iter().collect();
    bundle_refs(start, &refs).into_iter().cloned().collect()
}

const PERK: &str = "47a2cb9d-1932-4eba-aaf5-cd21f3a2ffe2";
const BUFF: &str = "71effec1-5f83-49e8-9389-e7d9b5df80ce";

fn pool() -> Vec<ModItem> {
    vec![
        item(
            "Perk",
            PERK,
            &[("perk_id", PERK), ("perk_name", "Enthusiast")],
        ),
        item(
            "Buff",
            BUFF,
            &[("buff_id", BUFF), ("buff_name", "perk_enthusiast")],
        ),
        item(
            "PerkBuff",
            &format!("{PERK}+{BUFF}"),
            &[("perk_id", PERK), ("buff_id", BUFF)],
        ),
        item("Perk", "other", &[("perk_id", "other")]),
    ]
}

#[test]
fn build_from_rows_matches_build() {
    let pool = pool();
    let refs: Vec<&ModItem> = pool.iter().collect();
    let direct = RelationIndex::build_parallel(&refs);
    let rows = pool
        .iter()
        .map(|i| (i.entry.class, i.id.clone(), referenced_ids_owned(i)))
        .collect();
    let from_rows = RelationIndex::build_from_rows(rows);
    for item in &pool {
        assert_eq!(
            direct.positions_with_id(&item.id),
            from_rows.positions_with_id(&item.id)
        );
        let pos = direct.position_of(item.entry.class, &item.id).unwrap();
        assert_eq!(
            direct.bundle_positions(pos),
            from_rows.bundle_positions(pos)
        );
    }
}

#[test]
fn duplicate_reference_targets_count_once() {
    // Same target via two ref attributes and a repeated
    // list token: one owned reference, order kept.
    let it = item(
        "PerkBuff",
        &format!("{PERK}+{BUFF}"),
        &[
            ("perk_id", PERK),
            ("buff_id", &format!("{BUFF},{BUFF}")),
            ("parent_id", PERK),
        ],
    );
    assert_eq!(referenced_ids_owned(&it), [PERK, BUFF]);
}

#[test]
fn perk_companion_references_both_perks() {
    // perk_id and forward_perk_id both point at Perk rows;
    // companion_type_id (0 Horse / 1 Dog) is an enum, not a
    // row reference.
    const FORWARD: &str = "383f8565-6e98-421b-825a-acf130d763b3";
    let companion = item(
        "PerkCompanion",
        &format!("{PERK}+{FORWARD}"),
        &[
            ("companion_type_id", "0"),
            ("forward_perk_id", FORWARD),
            ("perk_id", PERK),
        ],
    );
    assert_eq!(referenced_ids_owned(&companion), [FORWARD, PERK]);
    let pool = vec![
        item("Perk", PERK, &[("perk_id", PERK)]),
        item("Perk", FORWARD, &[("perk_id", FORWARD)]),
        companion,
    ];
    assert_eq!(bundle(&pool[2], &pool).len(), 3);
}

#[test]
fn bundle_from_any_member() {
    let pool = pool();
    for start in &pool[..3] {
        let b = bundle(start, &pool);
        assert_eq!(b.len(), 3, "from {}", start.entry.class);
    }
}

#[test]
fn parallel_index_positions_match_serial() {
    // Above the 4096 parallel threshold with a size no thread
    // count divides evenly, so the last chunk is short: its
    // positions must still be offset by the full chunk size,
    // not by the short chunk's own length.
    let pool: Vec<ModItem> = (0..5003)
        .map(|i| {
            let id = format!("row{i}");
            item("Perk", &id, &[("perk_id", &id)])
        })
        .collect();
    let refs: Vec<&ModItem> = pool.iter().collect();
    let index = RelationIndex::build_parallel(&refs);
    for (pos, it) in pool.iter().enumerate() {
        assert_eq!(index.position_of("Perk", &it.id), Some(pos), "{}", it.id);
        assert_eq!(index.positions_with_id(&it.id), [pos], "{}", it.id);
    }
}

#[test]
fn clone_rewrites_ids_and_refs() {
    let pool = pool();
    let taken: HashSet<(&str, &str)> = pool
        .iter()
        .map(|i| (i.entry.class, i.id.as_str()))
        .collect();
    let cloned = clone_bundle(&bundle(&pool[2], &pool), &taken);
    assert_eq!(cloned.len(), 3);
    let perk = cloned.iter().find(|i| i.entry.class == "Perk").unwrap();
    let buff = cloned.iter().find(|i| i.entry.class == "Buff").unwrap();
    let link = cloned.iter().find(|i| i.entry.class == "PerkBuff").unwrap();
    assert_ne!(perk.id, PERK);
    assert_ne!(buff.id, BUFF);
    assert!(is_uuid(&perk.id) && is_uuid(&buff.id));
    assert_eq!(
        link.attr_string("perk_id").as_deref(),
        Some(perk.id.as_str())
    );
    assert_eq!(
        link.attr_string("buff_id").as_deref(),
        Some(buff.id.as_str())
    );
    assert_eq!(
        perk.attr_string("perk_id").as_deref(),
        Some(perk.id.as_str())
    );
    assert_eq!(
        perk.attr_string("perk_name").as_deref(),
        Some("Enthusiast_copy")
    );
}
#[test]
fn blacksmith_sketch_and_recipe_lang_keys_join_bundle() {
    // Document.BlacksmithRecipeId is a non-UUID r_* id and
    // recipe UIName/UIDesc are localisation StringName keys:
    // both must count as references so Related/bundle-clone
    // include the sketch and rows sharing the lang keys.
    let pool = vec![
        item(
            "Document",
            "doc_sketch",
            &[("Id", "doc_sketch"), ("BlacksmithRecipeId", "r_sword")],
        ),
        item(
            "BlacksmithRecipe",
            "r_sword",
            &[
                ("Id", "r_sword"),
                ("UIName", "nm_recipe_sword"),
                ("UIDesc", "in_recipe_sword"),
            ],
        ),
        item(
            "BlacksmithRecipe",
            "r_other",
            &[("Id", "r_other"), ("UIName", "nm_recipe_sword")],
        ),
        item("Document", "doc_unrelated", &[("Id", "doc_unrelated")]),
    ];
    let b = bundle(&pool[0], &pool);
    assert_eq!(b.len(), 3, "sketch + recipe + row sharing UIName key");
    assert!(b.iter().any(|i| i.id == "r_sword"));
    // lang_keys recognises UIDesc too (Lang page Related).
    let lang = pool[1].lang_keys();
    let keys: Vec<&str> = lang.iter().map(|(_, k)| k.as_str()).collect();
    assert!(keys.contains(&"nm_recipe_sword") && keys.contains(&"in_recipe_sword"));
    // Clone rewrites the sketch's recipe reference.
    let taken: HashSet<(&str, &str)> = pool
        .iter()
        .map(|i| (i.entry.class, i.id.as_str()))
        .collect();
    let cloned = clone_bundle(&b, &taken);
    let sketch = cloned.iter().find(|i| i.id == "doc_sketch_copy").unwrap();
    assert_eq!(
        sketch.attr_string("BlacksmithRecipeId").as_deref(),
        Some("r_sword_copy")
    );
}

#[test]
fn preset_child_refs_join_bundle_and_clone_rewrites_them() {
    // InventoryPreset rows reference other presets/items through
    // parsed child elements, not plain attributes.
    let mut preset = item(
        "InventoryPreset",
        "clothes_cuman_combatLevel_tro",
        &[
            ("Name", "clothes_cuman_combatLevel_tro"),
            ("Mode", "OneChild"),
        ],
    );
    let node = |tag: &str, attrs: &[(&str, &str)]| {
        let mut n = crate::xml::XmlNode::new(tag);
        n.attrs = attrs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        n
    };
    preset.attributes_mut().unwrap().extend([
        Attribute::new(
            "InventoryPresetRef[0]",
            AttrValue::XmlNode(node(
                "InventoryPresetRef",
                &[
                    ("Name", "armor_cuman_combat_level_2"),
                    ("CombatLevel", "0.5"),
                ],
            )),
        ),
        Attribute::new(
            "PresetItem",
            AttrValue::XmlNode(node(
                "PresetItem",
                &[("Name", "longswordTraining"), ("Amount", "1")],
            )),
        ),
    ]);
    // summaries are what the details pane / Copy all show
    assert_eq!(
        preset.attributes()[2].display_value(),
        "armor_cuman_combat_level_2 (CombatLevel=0.5)"
    );
    assert_eq!(
        preset.attributes()[3].display_value(),
        "longswordTraining (Amount=1)"
    );
    let pool = vec![
        preset,
        item(
            "InventoryPreset",
            "armor_cuman_combat_level_2",
            &[("Name", "armor_cuman_combat_level_2")],
        ),
        item(
            "ItemAlias",
            "longswordTraining",
            &[("Id", "longswordTraining")],
        ),
        item("InventoryPreset", "unrelated", &[("Name", "unrelated")]),
    ];
    let b = bundle(&pool[0], &pool);
    assert_eq!(b.len(), 3, "preset + referenced preset + preset item");
    let taken: HashSet<(&str, &str)> = pool
        .iter()
        .map(|i| (i.entry.class, i.id.as_str()))
        .collect();
    let cloned = clone_bundle(&b, &taken);
    let copy = cloned
        .iter()
        .find(|i| i.id == "clothes_cuman_combatLevel_tro_copy")
        .unwrap();
    assert_eq!(
        copy.attributes()[2].display_value(),
        "armor_cuman_combat_level_2_copy (CombatLevel=0.5)"
    );
    assert_eq!(
        copy.attributes()[3].display_value(),
        "longswordTraining_copy (Amount=1)"
    );
}
#[test]
fn clone_same_id_in_two_classes_remaps_per_class() {
    // Perk "shared" and Buff "shared" are different rows:
    // each gets its own fresh id, typed references resolve
    // to their own class, unrelated text stays untouched.
    let pool = vec![
        item(
            "Perk",
            "shared",
            &[
                ("perk_id", "shared"),
                ("perk_name", "Shared"),
                ("description", "mentions shared here"),
            ],
        ),
        item(
            "Buff",
            "shared",
            &[("buff_id", "shared"), ("buff_name", "shared")],
        ),
        item(
            "PerkBuff",
            "shared+shared",
            &[("perk_id", "shared"), ("buff_id", "shared")],
        ),
    ];
    let taken: HashSet<(&str, &str)> = pool
        .iter()
        .map(|i| (i.entry.class, i.id.as_str()))
        .collect();
    let cloned = clone_bundle(&pool, &taken);
    let perk = cloned.iter().find(|i| i.entry.class == "Perk").unwrap();
    let buff = cloned.iter().find(|i| i.entry.class == "Buff").unwrap();
    let link = cloned.iter().find(|i| i.entry.class == "PerkBuff").unwrap();
    assert_eq!(perk.id, "shared_copy");
    assert_eq!(buff.id, "shared_copy", "per-class: no cross-class bump");
    assert_eq!(link.attr_string("perk_id").as_deref(), Some("shared_copy"));
    assert_eq!(link.attr_string("buff_id").as_deref(), Some("shared_copy"));
    assert_eq!(
        perk.attr_string("description").as_deref(),
        Some("mentions shared here"),
        "unrelated text must not be rewritten"
    );
}

#[test]
fn bundle_cap_reports_truncation() {
    // Chain of 60 perks each referencing the next: bundle
    // from the head caps at BUNDLE_CAP and says so; a
    // bundle that fits exactly is not truncated.
    let pool: Vec<ModItem> = (0..60)
        .map(|i| {
            let id = format!("p{i}");
            let next = format!("p{}", i + 1);
            item("Perk", &id, &[("perk_id", &id), ("parent_id", &next)])
        })
        .collect();
    let refs: Vec<&ModItem> = pool.iter().collect();
    let index = RelationIndex::build(refs.iter().copied());
    let bundle = index.bundle_positions(0);
    assert_eq!(bundle.positions.len(), BUNDLE_CAP);
    assert!(bundle.truncated);
    let tail = index.bundle_positions(59);
    assert_eq!(tail.positions.len(), BUNDLE_CAP);
    assert!(tail.truncated, "chain continues past the cap both ways");
    let small: Vec<ModItem> = pool[..3].to_vec();
    let refs: Vec<&ModItem> = small.iter().collect();
    let bundle = RelationIndex::build(refs.iter().copied()).bundle_positions(0);
    assert_eq!(bundle.positions.len(), 3);
    assert!(!bundle.truncated);
}
