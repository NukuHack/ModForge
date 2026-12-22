//! Tests for `catalog` (split out of `catalog.rs` for readability).

use super::*;
use crate::pak::write_pak;

fn fixture_catalog() -> (std::path::PathBuf, ItemCatalog) {
    let dir = crate::util::temp_dir("catalog");
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="database"><xs:complexType/></xs:element>
      <xs:element name="MiscItem"><xs:complexType>
        <xs:attribute name="Id" type="xs:string" use="required"/>
        <xs:attribute name="Name" type="xs:NCName" use="required"/>
        <xs:attribute name="Price" type="xs:int"/>
        <xs:attribute name="Weight" type="xs:float"/>
        <xs:attribute name="IsQuestItem" type="xs:boolean"/>
      </xs:complexType></xs:element>
    </xs:schema>"#;
    let table = r#"<database><ItemClasses version="8">
      <MiscItem Id="aaaaaaaa-1111-2222-3333-444444444444" Name="apple" Price="10" Weight="0.5" IsQuestItem="false" Extra="7"/>
      <MiscItem Id="bbbbbbbb-1111-2222-3333-444444444444" Name="pear" Price="100" Weight="2.5" IsQuestItem="true" Extra="9"/>
    </ItemClasses></database>"#;
    write_pak(
        &dir.join("Data/Tables.pak"),
        &[
            ("Libs/Tables/item/item.xsd".into(), xsd.as_bytes().to_vec()),
            (
                "Libs/Tables/item/item.xml".into(),
                table.as_bytes().to_vec(),
            ),
        ],
    )
    .unwrap();
    let catalog = ItemCatalog::load(&dir).unwrap();
    (dir, catalog)
}

#[test]
fn catalog_and_validation() {
    let (dir, catalog) = fixture_catalog();
    assert_eq!(catalog.size(), 2);
    assert!(catalog.by_name("APPLE").is_some());
    let schema = catalog.schema("MiscItem").unwrap();
    let price = schema.iter().find(|s| s.name == "Price").unwrap();
    assert_eq!(
        price.numeric,
        Some(NumericInfo {
            kind: NumericKind::Int,
            lo: 10.0,
            hi: 100.0
        })
    );
    assert!(schema.iter().any(|s| s.name == "Extra")); // vanilla-only attr allowed

    let mut attrs = IndexMap::new();
    attrs.insert("Id".into(), "cccccccc-1111-2222-3333-444444444444".into());
    attrs.insert("Name".into(), "new_item".into());
    attrs.insert("Price".into(), "50".into());
    assert!(validate_item("MiscItem", &attrs, Some(&catalog)).is_empty());

    attrs.insert("Price".into(), "9999".into());
    let issues = validate_item("MiscItem", &attrs, Some(&catalog));
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].severity, Severity::Warning);

    attrs.insert("Name".into(), "apple".into());
    attrs.insert("Bogus".into(), "1".into());
    let issues = validate_item("MiscItem", &attrs, Some(&catalog));
    assert!(
        issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count()
            >= 2
    );

    assert_eq!(validate_item("Nope", &attrs, Some(&catalog)).len(), 1);
    assert_eq!(validate_item("MiscItem", &attrs, None).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn field_info_price_scale() {
    assert_eq!(field_info("Price").scale, 10.0);
    assert_eq!(field_info("Whatever").label_or("Whatever"), "Whatever");
}
