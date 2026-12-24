//! Tests for `data_tables` (split out of `data_tables.rs` for readability).

use super::*;

#[test]
fn typed_tables_consistent() {
    assert_eq!(ENTRIES.len(), 185);
    // Registry keys are global lookups: class and xml tag unique.
    let mut classes = std::collections::HashSet::new();
    let mut tags = std::collections::HashSet::new();
    for e in ENTRIES {
        assert!(classes.insert(e.class), "duplicate class {}", e.class);
        assert!(
            tags.insert(e.xml_obj_name),
            "duplicate tag {}",
            e.xml_obj_name
        );
    }
    // Generated Tables.pak coverage spot checks.
    for class in ["Skill", "Soul", "ShopData", "AlchemyRecipe", "Role"] {
        assert!(ENTRIES.iter().any(|e| e.class == class), "{class}");
    }
    assert!(ENTRIES
        .iter()
        .any(|e| e.class == "Perk" && e.id_key == "perk_id"));
    assert!(ENTRIES
        .iter()
        .any(|e| e.class == "Storm" && e.show_in_display));
    for (i, op) in BuffOp::ALL.iter().enumerate() {
        assert_eq!(op.info().op, *op);
        assert_eq!(op.info().value, i as i64);
        assert_eq!(BuffOp::from_char(op.as_char()), Some(*op));
    }
    assert_eq!(BuffOp::Percent.info().name, "MultiplyCurrent");
    assert_eq!(VALUE_ENUMS.len(), 35);
    assert_eq!(
        VALUE_ENUMS.iter().map(|e| e.values.len()).sum::<usize>(),
        385
    );
    assert_eq!(BUFF_PARAMS.len(), 378);
    assert_eq!(FIELD_INFO.len(), 56);
    assert_eq!(LANGUAGES.len(), 19);
    assert_eq!(ITEM_CATEGORY_INSTANCEABLE.len(), 29);
    assert!(BUFF_PARAMS.iter().any(|p| p.key == "strenght"));
}
