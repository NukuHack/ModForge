//! Tests for `items` (split out of `items.rs` for readability).

use super::*;

fn summarize(items: &[ModItem]) -> Vec<String> {
    items
        .iter()
        .map(|i| {
            let attrs: Vec<String> = i
                .attributes()
                .iter()
                .map(|a| format!("{}={}", a.name, a.serialize()))
                .collect();
            format!("{}|{}|{}", i.entry.class, i.id, attrs.join(","))
        })
        .collect()
}

#[test]
fn streaming_matches_tree_parse() {
    // Flat rows, numeric-looking id (raw text kept),
    // entities, unknown rows skipped, tree rows with
    // children/text/duplicate sibling tags.
    let xml = r#"<?xml version="1.0"?><database>
      <perks version="1">
        <perk perk_id="007" perk_name="A &amp; B" level="3"/>
        <perk perk_id="p2" perk_name="Two"></perk>
        <unknown_thing x="1"><nested/></unknown_thing>
      </perks>
      <BlacksmithRecipes>
        <BlacksmithRecipe Id="r1"><Ingredient Name="iron" Amount="2"/><Ingredient Name="wood" Amount="1"/><Note>hi &lt;there&gt;</Note></BlacksmithRecipe>
      </BlacksmithRecipes>
    </database>"#;
    let source = ItemPath::new(Some("Tables.pak"), "Libs/Tables/rpg/perk.xml");
    let streamed = read_table_items_streaming(xml.as_bytes(), &source).unwrap();
    let root = parse(xml.as_bytes()).unwrap();
    let mut tree = Vec::new();
    read_items_from_root(&root, &source, &mut tree, GenericItems::Skip);
    assert_eq!(summarize(&streamed), summarize(&tree));
    assert_eq!(streamed.len(), 3);
    assert_eq!(streamed[0].id, "007");
    // Root-as-item and malformed fall back to the tree path.
    assert!(read_table_items_streaming(b"<perk perk_id=\"x\"/>", &source).is_none());
    assert!(read_table_items_streaming(b"<database><perks>", &source).is_none());
}

#[test]
fn dedupe_keeps_first_and_order() {
    let perk = ItemEntry::by_class("Perk").unwrap();
    let mk = |id: &str| ModItem::new(perk, id, "Tables.pak:Libs/Tables/perk.xml");
    let out = dedupe_items(vec![mk("a"), mk("b"), mk("a"), mk("c"), mk("b")]);
    let ids: Vec<&str> = out.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
}
