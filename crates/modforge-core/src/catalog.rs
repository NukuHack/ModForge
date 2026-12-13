//! Item validation against the game's own `item.xsd` + vanilla value
//! ranges (`ItemCatalog`, `ItemValidator`, `FieldInfo`).

use crate::data_tables::FIELD_INFO;
use crate::error::{Error, Result};
use crate::pak::read_entries;
use crate::util::parse_double;
use crate::xml::parse;
use indexmap::IndexMap;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct AttrSpec {
    pub name: String,
    pub xsd_type: String,
    pub required: bool,
    /// Some("int"/"float") when every vanilla value is numeric.
    pub numeric: Option<&'static str>,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct VanillaItem {
    pub guid: String,
    pub tag: String,
    pub name: String,
    pub attrs: IndexMap<String, String>,
    pub source_table: String,
}

#[derive(Debug, Default)]
pub struct ItemCatalog {
    schemas: IndexMap<String, Vec<AttrSpec>>,
    by_guid: HashMap<String, VanillaItem>,
    by_name: HashMap<String, String>, // lowercased name -> guid
}

impl ItemCatalog {
    pub fn load(game_dir: &Path) -> Result<ItemCatalog> {
        let pak_path = game_dir.join("Data").join("Tables.pak");
        if !pak_path.is_file() {
            return Err(Error::msg(format!(
                "Tables.pak not found in {}",
                game_dir.display()
            )));
        }
        let entries = read_entries(&pak_path)?;
        let normalized = |n: &str| n.replace('\\', "/").to_lowercase();
        let xsd = entries
            .iter()
            .find(|e| normalized(&e.name) == "libs/tables/item/item.xsd")
            .ok_or_else(|| Error::msg("item.xsd is missing from Tables.pak"))?;
        let mut catalog = ItemCatalog::default();
        catalog.parse_xsd(&xsd.data)?;

        let mut tables: Vec<&crate::pak::PakEntry> = entries
            .iter()
            .filter(|e| {
                let n = normalized(&e.name);
                if !n.starts_with("libs/tables/item/")
                    || !crate::util::ends_with_ignore_case(&n, ".xml")
                {
                    return false;
                }
                let stem = n.rsplit('/').next().unwrap_or("").trim_end_matches(".xml");
                stem == "item" || stem.starts_with("item__")
            })
            .collect();
        tables.sort_by(|a, b| a.name.cmp(&b.name));
        for table in tables {
            catalog.parse_table(table);
        }
        catalog.infer_numeric();
        Ok(catalog)
    }

    fn parse_xsd(&mut self, data: &[u8]) -> Result<()> {
        let root =
            parse(data).ok_or_else(|| Error::msg("item.xsd is not readable: malformed XML"))?;
        for element in &root.children {
            if !element.tag.ends_with("element") {
                continue;
            }
            let Some(name) = element.attr("name") else {
                continue;
            };
            if name == "database" || name == "ItemClasses" {
                continue;
            }
            let Some(complex) = element
                .children
                .iter()
                .find(|c| c.tag.ends_with("complexType"))
            else {
                continue;
            };
            let mut specs = Vec::new();
            for attr in &complex.children {
                if !attr.tag.ends_with("attribute") {
                    continue;
                }
                let Some(attr_name) = attr.attr("name") else {
                    continue;
                };
                specs.push(AttrSpec {
                    name: attr_name.to_owned(),
                    xsd_type: attr
                        .attr("type")
                        .unwrap_or("")
                        .trim_start_matches("xs:")
                        .to_owned(),
                    required: attr.attr("use") == Some("required"),
                    numeric: None,
                    lo: None,
                    hi: None,
                });
            }
            if !specs.is_empty() {
                self.schemas.insert(name.to_owned(), specs);
            }
        }
        Ok(())
    }

    fn parse_table(&mut self, table: &crate::pak::PakEntry) {
        let Some(root) = parse(&table.data) else {
            return;
        };
        let Some(classes) = root.children.iter().find(|c| c.tag == "ItemClasses") else {
            return;
        };
        let source = table
            .name
            .rsplit('/')
            .next()
            .unwrap_or(&table.name)
            .to_owned();
        for row in &classes.children {
            let Some(id) = row.attr("Id") else { continue };
            let guid = id.to_lowercase();
            let mut attrs = IndexMap::new();
            for (n, v) in &row.attrs {
                attrs.insert(n.clone(), v.clone());
            }
            let name = row.attr("Name").unwrap_or("").to_owned();
            // extend schema with attributes vanilla uses but XSD omits
            let specs = self.schemas.entry(row.tag.clone()).or_default();
            for attr_name in attrs.keys() {
                if !specs.iter().any(|s| &s.name == attr_name) {
                    specs.push(AttrSpec {
                        name: attr_name.clone(),
                        xsd_type: String::new(),
                        required: false,
                        numeric: None,
                        lo: None,
                        hi: None,
                    });
                }
            }
            if !name.is_empty() {
                self.by_name
                    .entry(name.to_lowercase())
                    .or_insert_with(|| guid.clone());
            }
            self.by_guid.entry(guid.clone()).or_insert(VanillaItem {
                guid,
                tag: row.tag.clone(),
                name,
                attrs,
                source_table: source.clone(),
            });
        }
    }

    fn infer_numeric(&mut self) {
        // collect observed values per (tag, attr)
        let mut observed: std::collections::BTreeMap<(String, String), Vec<String>> =
            std::collections::BTreeMap::new();
        let mut items: Vec<&VanillaItem> = self.by_guid.values().collect();
        items.sort_by(|a, b| a.guid.cmp(&b.guid));
        for item in items {
            for (n, v) in &item.attrs {
                observed
                    .entry((item.tag.clone(), n.clone()))
                    .or_default()
                    .push(v.clone());
            }
        }
        for (tag, specs) in &mut self.schemas {
            for spec in specs.iter_mut() {
                if spec.xsd_type == "boolean" {
                    continue;
                }
                let Some(values) = observed.get(&(tag.clone(), spec.name.clone())) else {
                    continue;
                };
                let mut lo = f64::INFINITY;
                let mut hi = f64::NEG_INFINITY;
                let mut is_float = false;
                let mut all_numeric = true;
                for v in values {
                    match parse_double(v) {
                        Some(d) if d.is_finite() => {
                            lo = lo.min(d);
                            hi = hi.max(d);
                            if v.contains('.') || v.contains('e') || v.contains('E') {
                                is_float = true;
                            }
                        }
                        _ => {
                            all_numeric = false;
                            break;
                        }
                    }
                }
                if all_numeric && !values.is_empty() {
                    spec.numeric = Some(if is_float { "float" } else { "int" });
                    spec.lo = Some(lo);
                    spec.hi = Some(hi);
                }
            }
        }
    }

    #[must_use]
    pub fn item(&self, guid: &str) -> Option<&VanillaItem> {
        self.by_guid.get(&guid.to_lowercase())
    }
    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<&VanillaItem> {
        self.by_name
            .get(&name.to_lowercase())
            .and_then(|g| self.by_guid.get(g))
    }
    pub fn schema(&self, tag: &str) -> Option<&[AttrSpec]> {
        self.schemas.get(tag).map(Vec::as_slice)
    }
    #[must_use]
    pub fn size(&self) -> usize {
        self.by_guid.len()
    }
    pub fn types(&self) -> Vec<&str> {
        self.schemas.keys().map(String::as_str).collect()
    }
}

// ── FieldInfo ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct FieldInfo {
    pub label: &'static str,
    pub group: &'static str,
    pub help: &'static str,
    pub scale: f64,
    pub unit: &'static str,
}

pub const GROUP_ORDER: &[&str] = &[
    "Combat",
    "Protection",
    "Consumable",
    "Requirements",
    "Durability",
    "Economy",
    "Appearance",
    "Model & Visuals",
    "Other",
];

#[must_use]
pub fn field_info(attribute: &str) -> FieldInfo {
    for entry in FIELD_INFO {
        if entry.attribute == attribute {
            return FieldInfo {
                label: entry.label,
                group: entry.group,
                help: entry.help,
                scale: entry.scale,
                unit: entry.unit,
            };
        }
    }
    // label falls back to the attribute name itself; leak is avoided by
    // using a thread-local-free approach: callers use label_or(attribute).
    FieldInfo {
        label: "",
        group: "Other",
        help: "",
        scale: 1.0,
        unit: "",
    }
}

impl FieldInfo {
    #[must_use]
    pub const fn label_or<'a>(&self, attribute: &'a str) -> &'a str
    where
        'static: 'a,
    {
        if self.label.is_empty() {
            attribute
        } else {
            self.label
        }
    }
    #[must_use]
    pub fn to_display(&self, stored: &str) -> String {
        if self.scale == 1.0 {
            return stored.to_owned();
        }
        match parse_double(stored) {
            Some(d) => trim_scaled(d / self.scale),
            None => stored.to_owned(),
        }
    }
    #[must_use]
    pub fn to_stored(&self, shown: &str) -> String {
        if self.scale == 1.0 {
            return shown.to_owned();
        }
        match parse_double(shown) {
            Some(d) => trim_scaled(d * self.scale),
            None => shown.to_owned(),
        }
    }
}

fn trim_scaled(d: f64) -> String {
    if d == d.round() && d.abs() < 9e15 {
        return format!("{}", d as i64);
    }
    // BigDecimal scale 6 HALF_UP, trailing zeros stripped
    let rounded = (d * 1e6).round() / 1e6;
    let mut s = format!("{rounded:.6}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

// ── Validator ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub check: String,
    pub message: String,
    pub attribute: Option<String>,
}

impl Issue {
    fn error(check: &str, message: String, attribute: Option<&str>) -> Self {
        Issue {
            severity: Severity::Error,
            check: check.to_owned(),
            message,
            attribute: attribute.map(str::to_owned),
        }
    }
    fn warning(check: &str, message: String, attribute: Option<&str>) -> Self {
        Issue {
            severity: Severity::Warning,
            check: check.to_owned(),
            message,
            attribute: attribute.map(str::to_owned),
        }
    }
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.check, self.message)
    }
}

fn is_canonical_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(len, p)| {
            p.len() == *len
                && p.chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        })
}

fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn fmt_bound(d: f64) -> String {
    if d == d.round() {
        format!("{}", d as i64)
    } else {
        format!("{d}")
    }
}

#[must_use]
pub fn validate_item(
    tag: &str,
    attrs: &IndexMap<String, String>,
    catalog: Option<&ItemCatalog>,
) -> Vec<Issue> {
    let Some(catalog) = catalog else {
        return vec![Issue::error(
            "Game data",
            "Game data is not available. Set the KCD2 install folder in Settings.".into(),
            None,
        )];
    };
    let Some(schema) = catalog.schema(tag) else {
        return vec![Issue::error(
            "Item type",
            format!("'{tag}' is not an item type of this game version."),
            None,
        )];
    };
    let mut issues = Vec::new();
    let guid = attrs.get("Id").cloned().unwrap_or_default();
    let name = attrs.get("Name").cloned().unwrap_or_default();
    if !is_canonical_guid(&guid) {
        issues.push(Issue::error(
            "GUID",
            format!("'{guid}' is not a canonical lowercase GUID."),
            Some("Id"),
        ));
    }
    if !name.is_empty() && !is_ncname(&name) {
        issues.push(Issue::error(
            "Name",
            format!("Internal name '{name}' may only contain letters, digits, '_', '-' and '.'."),
            Some("Name"),
        ));
    }
    match catalog.item(&guid) {
        Some(vanilla) => {
            if vanilla.tag != tag {
                issues.push(Issue::error(
                    "Override",
                    format!("The original item is a {}, not a {tag}.", vanilla.tag),
                    Some("Id"),
                ));
            }
        }
        None => {
            if let Some(clash) = catalog.by_name(&name) {
                if !name.is_empty() {
                    issues.push(Issue::error(
                        "Name",
                        format!(
                            "Internal name '{name}' is already used by the vanilla item {}.",
                            clash.guid
                        ),
                        Some("Name"),
                    ));
                }
            }
        }
    }
    for attr in attrs.keys() {
        if !schema.iter().any(|s| &s.name == attr) {
            issues.push(Issue::error(
                "Attribute",
                format!(
                    "'{attr}' is not a valid attribute for {tag}. The game would refuse to load the item table."
                ),
                Some(attr),
            ));
        }
    }
    for spec in schema {
        if spec.required {
            let value = attrs.get(&spec.name).map_or("", |s| s.trim());
            if value.is_empty() {
                issues.push(Issue::error(
                    "Required",
                    format!("Required attribute '{}' is missing.", spec.name),
                    Some(&spec.name),
                ));
            }
        }
    }
    for (attr, value) in attrs {
        if attr == "Id" || attr == "Name" {
            continue;
        }
        let Some(spec) = schema.iter().find(|s| &s.name == attr) else {
            continue;
        };
        let info = field_info(attr);
        let label = info.label_or(attr);
        if spec.xsd_type == "boolean" {
            if value != "true" && value != "false" {
                issues.push(Issue::error(
                    "Value",
                    format!("{label} must be true or false."),
                    Some(attr),
                ));
            }
            continue;
        }
        if let Some(kind) = spec.numeric {
            match parse_double(value) {
                None => issues.push(Issue::error(
                    "Value",
                    format!("{label} must be a number, got '{value}'."),
                    Some(attr),
                )),
                Some(d) => {
                    if kind == "int" && d.fract() != 0.0 {
                        issues.push(Issue::error(
                            "Value",
                            format!("{label} must be a whole number."),
                            Some(attr),
                        ));
                    }
                    if let (Some(lo), Some(hi)) = (spec.lo, spec.hi) {
                        if d > hi {
                            issues.push(Issue::warning(
                                "Balance",
                                format!(
                                    "{label} {} is above the highest vanilla value ({}).",
                                    fmt_bound(d),
                                    fmt_bound(hi)
                                ),
                                Some(attr),
                            ));
                        } else if d < lo {
                            issues.push(Issue::warning(
                                "Balance",
                                format!(
                                    "{label} {} is below the lowest vanilla value ({}).",
                                    fmt_bound(d),
                                    fmt_bound(lo)
                                ),
                                Some(attr),
                            ));
                        }
                    }
                }
            }
        }
        if spec.xsd_type == "NCName" && !value.is_empty() && !is_ncname(value) {
            issues.push(Issue::error(
                "Value",
                format!("{label} contains characters the game does not accept: '{value}'."),
                Some(attr),
            ));
        }
    }
    issues
}

/// Duplicate GUID/name within a mod. Items are (tag, attrs).
#[must_use]
pub fn validate_mod(items: &[(String, IndexMap<String, String>)]) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut guids: HashMap<String, String> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    for (_tag, attrs) in items {
        let guid = attrs.get("Id").cloned().unwrap_or_default();
        let name = attrs.get("Name").cloned().unwrap_or_default();
        let label = if name.is_empty() {
            guid.clone()
        } else {
            name.clone()
        };
        if let Some(first) = guids.get(&guid) {
            issues.push(Issue::error(
                "Duplicate",
                format!("'{label}' and '{first}' share a GUID."),
                Some("Id"),
            ));
        }
        guids.insert(guid, label.clone());
        let name_lo = name.to_lowercase();
        if let Some(first) = names.get(&name_lo) {
            issues.push(Issue::error(
                "Duplicate",
                format!("'{label}' and '{first}' share an internal name."),
                Some("Name"),
            ));
        }
        names.insert(name_lo, label);
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pak::write_pak;

    fn fixture_catalog() -> (std::path::PathBuf, ItemCatalog) {
        let dir = std::env::temp_dir().join(format!("modforge-catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(price.numeric, Some("int"));
        assert_eq!((price.lo, price.hi), (Some(10.0), Some(100.0)));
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
        let price = field_info("Price");
        assert_eq!(price.to_display("1500"), "150");
        assert_eq!(price.to_stored("150.5"), "1505");
        assert_eq!(field_info("Whatever").label_or("Whatever"), "Whatever");
    }
}
