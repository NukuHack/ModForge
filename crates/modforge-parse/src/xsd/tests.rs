//! Tests for `xsd` (synthetic schema: no game schemas in repo).

use super::*;

const SCHEMA: &str = r#"<?xml version="1.0"?>
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="Quality">
    <xs:restriction base="xs:string">
      <xs:enumeration value="low"/><xs:enumeration value="high"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="Code">
    <xs:restriction base="xs:string"><xs:pattern value="[A-Z]+"/></xs:restriction>
  </xs:simpleType>
  <xs:complexType name="WidgetType">
    <xs:attribute name="Id" type="xs:NCName" use="required"/>
    <xs:attribute name="Count" type="xs:int"/>
    <xs:attribute name="Ratio" type="xs:float"/>
    <xs:attribute name="Enabled" type="xs:boolean"/>
    <xs:attribute name="Quality" type="Quality"/>
    <xs:attribute name="Level" type="xs:int">
      <xs:simpleType><xs:restriction base="xs:int">
        <xs:minInclusive value="1"/><xs:maxInclusive value="10"/>
      </xs:restriction></xs:simpleType>
    </xs:attribute>
  </xs:complexType>
  <xs:element name="database">
    <xs:complexType><xs:sequence>
      <xs:element name="Widgets"/>
    </xs:sequence></xs:complexType>
  </xs:element>
  <xs:element name="Widget" type="WidgetType"/>
</xs:schema>"#;

fn issues(xml: &str) -> Vec<XsdIssue> {
    let schema = parse_xsd(SCHEMA.as_bytes(), "widget.xsd").unwrap();
    validate_xml(&schema, &parse(xml.as_bytes()).unwrap())
}

#[test]
fn valid_rows_pass_and_bad_rows_are_named() {
    assert!(issues(
        r#"<database><Widgets><Widget Id="a" Count="3" Ratio="0.5" Enabled="true" Quality="low" Level="5"/></Widgets></database>"#
    )
    .is_empty());
    let bad = issues(
        r#"<database><Widgets>
          <Widget Count="three" Enabled="yes" Quality="mid" Level="99" Extra="1"/>
          <Widget Id="9bad" Count="-2"/>
        </Widgets></database>"#,
    );
    let kinds: Vec<&str> = bad.iter().map(|i| i.kind.name()).collect();
    assert!(kinds.contains(&"missing-required-attribute"), "{bad:?}");
    assert!(kinds.contains(&"unknown-attribute"), "{bad:?}");
    // Count, Enabled, Quality, Level, Id = five bad values.
    assert_eq!(
        bad.iter()
            .filter(|i| i.kind == XsdIssueKind::BadValue)
            .count(),
        5,
        "{bad:?}"
    );
    assert!(bad.iter().all(|i| i.location.contains("Widget")), "{bad:?}");
    assert!(
        bad.iter()
            .any(|i| i.detail.contains("\"Level\" must be <= 10")),
        "{bad:?}"
    );
}

#[test]
fn declared_schema_and_pattern_honesty() {
    let schema = parse_xsd(SCHEMA.as_bytes(), "widget.xsd").unwrap();
    assert_eq!(schema.unverifiable_patterns, ["Code"]);
    let root = parse(
        br#"<database xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="Libs/Tables/Widget.xsd"/>"#,
    )
    .unwrap();
    assert_eq!(declared_schema_name(&root).as_deref(), Some("Widget.xsd"));
    parse_xsd(b"not xml", "x.xsd").unwrap_err();
}

#[test]
fn discovery_finds_loose_schemas() {
    let dir = crate::util::temp_dir("xsd-discover");
    std::fs::create_dir_all(dir.join("Data/Libs/Tables/item")).unwrap();
    std::fs::write(dir.join("Data/Libs/Tables/item/item.xsd"), SCHEMA).unwrap();
    std::fs::write(dir.join("Data/readme.txt"), "x").unwrap();
    assert_eq!(discover_schemas(&dir), ["Data/Libs/Tables/item/item.xsd"]);
    let schema = read_schema(&dir, "Data/Libs/Tables/item/item.xsd").unwrap();
    assert!(schema.element("Widget").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn form_rows_fields_problems_and_unknown_preserved() {
    let schema = parse_xsd(
        br#"<?xml version="1.0"?>
        <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:simpleType name="Quality">
            <xs:restriction base="xs:string">
              <xs:enumeration value="low"/><xs:enumeration value="high"/>
            </xs:restriction>
          </xs:simpleType>
          <xs:element name="Widget">
            <xs:complexType>
              <xs:attribute name="Id" type="xs:string" use="required"/>
              <xs:attribute name="Count" type="xs:int" default="1">
                <xs:simpleType><xs:restriction base="xs:int">
                  <xs:minInclusive value="0"/><xs:maxInclusive value="10"/>
                </xs:restriction></xs:simpleType>
              </xs:attribute>
              <xs:attribute name="Quality" type="Quality"/>
              <xs:attribute name="Enabled" type="xs:boolean"/>
            </xs:complexType>
          </xs:element>
        </xs:schema>"#,
        "widget.xsd",
    )
    .expect("schema");
    let mut root = parse(
        br#"<database><!-- keep me --><Group><Widget Id="w1" Count="99" Quality="mid" Custom="keep"/></Group></database>"#,
    )
    .expect("doc");
    let (rows, total) = form_rows(&schema, &root, 10);
    assert_eq!(total, 1);
    let row = &rows[0];
    assert_eq!(row.path, vec![0, 0]);
    assert_eq!(row.unknown_attrs, vec![("Custom".into(), "keep".into())]);
    let field = |name: &str| row.fields.iter().find(|f| f.attr.name == name).expect(name);
    assert_eq!(field("Count").attr.field_kind(), FormFieldKind::Integer);
    assert_eq!(field("Count").attr.default.as_deref(), Some("1"));
    assert!(field("Count")
        .problem
        .as_deref()
        .is_some_and(|p| p.contains("<= 10")));
    assert_eq!(field("Quality").attr.field_kind(), FormFieldKind::Enum);
    assert!(field("Quality").problem.is_some());
    assert_eq!(field("Enabled").attr.field_kind(), FormFieldKind::Boolean);
    assert!(field("Enabled").problem.is_none());
    // Edit exactly one attribute; unknown + order survive.
    assert!(apply_form_edit(&mut root, &row.path, "Count", Some("3")));
    assert!(apply_form_edit(
        &mut root,
        &row.path,
        "Enabled",
        Some("true")
    ));
    let (rows, _) = form_rows(&schema, &root, 10);
    assert!(rows[0]
        .fields
        .iter()
        .all(|f| f.problem.is_none() || f.attr.name == "Quality"));
    assert_eq!(rows[0].unknown_attrs.len(), 1);
    let widget = &root.children[0].children[0];
    assert_eq!(widget.attr("Custom"), Some("keep"));
    assert_eq!(widget.attrs[0].0, "Id");
    // Removal + stale path.
    assert!(apply_form_edit(&mut root, &row.path, "Enabled", None));
    assert!(!apply_form_edit(&mut root, &[9, 9], "Count", Some("1")));
    // Cap names the total.
    let (capped, total) = form_rows(&schema, &root, 0);
    assert!(capped.is_empty() && total == 1);
}

#[test]
fn schema_for_document_declared_then_stem() {
    let available = vec![
        "Data/Tables.pak:Libs/Tables/item.xsd".to_owned(),
        "Data/preset.xsd".to_owned(),
    ];
    let declared = parse(
        br#"<database xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="InventoryPreset.xsd"/>"#,
    )
    .expect("doc");
    // Declared but not discovered: stem fallback only.
    assert_eq!(
        schema_for_document(&declared, "Libs/preset.xml", &available).as_deref(),
        Some("Data/preset.xsd")
    );
    let plain = parse(b"<database/>").expect("doc");
    assert_eq!(
        schema_for_document(&plain, "Libs/Tables/item.xml", &available).as_deref(),
        Some("Data/Tables.pak:Libs/Tables/item.xsd")
    );
    assert!(schema_for_document(&plain, "Libs/other.xml", &available).is_none());
}
