//! Item validation against the game's own `item.xsd` + vanilla value
//! ranges (`ItemCatalog`, `ItemValidator`, `FieldInfo`).

use crate::data_tables::FIELD_INFO;
use crate::error::{Error, Result};
use crate::pak::read_entries_filtered;
use crate::util::parse_double;
use crate::xml::parse;
use indexmap::IndexMap;
use std::path::Path;

/// The `type` an XSD attribute declares. Only boolean/NCName change
/// validation; anything else is `Other` (the name itself is never
/// read), and a spec extended from vanilla data (not in the XSD)
/// has no declared type at all — that was an empty-string
/// sentinel before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum XsdType {
    #[default]
    Undeclared,
    Boolean,
    NcName,
    Other,
}

impl XsdType {
    fn parse(raw: Option<&str>) -> XsdType {
        match raw.map(|t| t.trim_start_matches("xs:")) {
            None => XsdType::Undeclared,
            Some("boolean") => XsdType::Boolean,
            Some("NCName") => XsdType::NcName,
            Some(_) => XsdType::Other,
        }
    }
}

/// Whether every vanilla value is a whole number or any number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericKind {
    Int,
    Float,
}

/// Inferred from vanilla values: kind and observed range together —
/// a kind without a range (or vice versa) is unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NumericInfo {
    pub kind: NumericKind,
    pub lo: f64,
    pub hi: f64,
}

#[derive(Debug, Clone, Default)]
pub struct AttrSpec {
    pub name: String,
    pub xsd_type: XsdType,
    pub required: bool,
    /// Set when every vanilla value is numeric.
    pub numeric: Option<NumericInfo>,
}

#[derive(Debug, Clone)]
pub struct VanillaItem {
    pub guid: String,
    pub tag: String,
    /// `None` = the row has no (or an empty) `Name`.
    pub name: Option<String>,
    pub attrs: IndexMap<String, String>,
}

#[derive(Debug, Default)]
pub struct ItemCatalog {
    schemas: IndexMap<String, Vec<AttrSpec>>,
    /// tag -> attr name -> index into `schemas[tag]` (first
    /// spec wins, matching the old linear `find`). Per-attr
    /// linear spec scans ran for every vanilla row at load
    /// (extending the schema) and every validated attribute.
    spec_index: crate::util::FastMap<String, crate::util::FastMap<String, usize>>,
    by_guid: IndexMap<String, VanillaItem>,
    by_name: IndexMap<String, String>, // lowercased name -> guid
}

/// Lookup in a lowercase-keyed map without allocating when the
/// key is already lowercase (the common case for GUIDs).
fn get_lower<'a, V>(map: &'a IndexMap<String, V>, key: &str) -> Option<&'a V> {
    map.get(crate::util::lowercase_cow(key).as_ref())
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
        // Case/slash-insensitive path compare without allocating a
        // normalized copy of every entry name in the pak.
        let path_eq = |n: &str, target: &str| {
            n.len() == target.len()
                && n.bytes()
                    .zip(target.bytes())
                    .all(|(a, b)| a == b'\\' && b == b'/' || a.eq_ignore_ascii_case(&b))
        };
        let is_item_table = |n: &str| {
            const PREFIX: &str = "libs/tables/item/";
            if n.len() <= PREFIX.len()
                || !path_eq(&n[..PREFIX.len()], PREFIX)
                || !crate::util::ends_with_ignore_case(n, ".xml")
            {
                return false;
            }
            let file = n.rsplit(['/', '\\']).next().unwrap_or("");
            let stem = &file[..file.len() - 4];
            stem.eq_ignore_ascii_case("item")
                || stem
                    .get(..6)
                    .is_some_and(|p| p.eq_ignore_ascii_case("item__"))
        };
        // Only the xsd + item tables are decompressed, not all
        // of Tables.pak.
        let entries = read_entries_filtered(&pak_path, |n| {
            path_eq(n, "libs/tables/item/item.xsd") || is_item_table(n)
        })?;
        let xsd = entries
            .iter()
            .find(|e| path_eq(&e.name, "libs/tables/item/item.xsd"))
            .ok_or_else(|| Error::msg("item.xsd is missing from Tables.pak"))?;
        let mut catalog = ItemCatalog::default();
        catalog.parse_xsd(&xsd.data)?;

        let mut tables: Vec<&crate::pak::PakEntry> =
            entries.iter().filter(|e| is_item_table(&e.name)).collect();
        tables.sort_by(|a, b| a.name.cmp(&b.name));
        for table in tables {
            catalog.parse_table(table);
        }
        catalog.infer_numeric();
        Ok(catalog)
    }

    fn parse_xsd(&mut self, data: &[u8]) -> Result<()> {
        let root = parse(data).ok_or_else(|| Error::Parse {
            file: "item.xsd".to_owned(),
            detail: "not readable: malformed XML".to_owned(),
        })?;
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
                    xsd_type: XsdType::parse(attr.attr("type")),
                    required: attr.attr("use") == Some("required"),
                    ..AttrSpec::default()
                });
            }
            if !specs.is_empty() {
                let mut index = crate::util::FastMap::default();
                for (i, spec) in specs.iter().enumerate() {
                    index.entry(spec.name.clone()).or_insert(i);
                }
                self.spec_index.insert(name.to_owned(), index);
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
        for row in &classes.children {
            let Some(id) = row.attr("Id") else { continue };
            let guid = id.to_lowercase();
            let attrs: IndexMap<String, String> = row.attrs.iter().cloned().collect();
            let name = row
                .attr("Name")
                .filter(|n| !n.is_empty())
                .map(str::to_owned);
            // Extend schema with attributes vanilla uses but
            // XSD omits, via the spec index (a linear scan of
            // the specs per attribute per row was O(rows x
            // attrs x specs) at catalog load).
            if !self.schemas.contains_key(&row.tag) {
                self.schemas.insert(row.tag.clone(), Vec::new());
                self.spec_index.insert(row.tag.clone(), Default::default());
            }
            let (Some(specs), Some(index)) = (
                self.schemas.get_mut(&row.tag),
                self.spec_index.get_mut(&row.tag),
            ) else {
                continue;
            };
            for attr_name in attrs.keys() {
                if !index.contains_key(attr_name) {
                    index.insert(attr_name.clone(), specs.len());
                    specs.push(AttrSpec {
                        name: attr_name.clone(),
                        ..AttrSpec::default()
                    });
                }
            }
            if let Some(name) = &name {
                let key = name.to_lowercase();
                if !self.by_name.contains_key(&key) {
                    self.by_name.insert(key, guid.clone());
                }
            }
            if !self.by_guid.contains_key(&guid) {
                self.by_guid.insert(
                    guid.clone(),
                    VanillaItem {
                        guid,
                        tag: row.tag.clone(),
                        name,
                        attrs,
                    },
                );
            }
        }
    }

    fn infer_numeric(&mut self) {
        // One pass aggregating (lo, hi, is_float, all_numeric) per
        // (tag, attr); no observed-value lists are materialized.
        // Min/max/OR over finite values are order-independent,
        // so no guid sort is needed for a stable result.
        struct Agg {
            lo: f64,
            hi: f64,
            is_float: bool,
            all_numeric: bool,
        }
        let mut agg: crate::util::FastMap<(&str, &str), Agg> = Default::default();
        for item in self.by_guid.values() {
            for (n, v) in &item.attrs {
                let entry = agg.entry((item.tag.as_str(), n.as_str())).or_insert(Agg {
                    lo: f64::INFINITY,
                    hi: f64::NEG_INFINITY,
                    is_float: false,
                    all_numeric: true,
                });
                if !entry.all_numeric {
                    continue;
                }
                match parse_double(v) {
                    Some(d) if d.is_finite() => {
                        entry.lo = entry.lo.min(d);
                        entry.hi = entry.hi.max(d);
                        entry.is_float |= v.contains('.') || v.contains('e') || v.contains('E');
                    }
                    _ => entry.all_numeric = false,
                }
            }
        }
        for (tag, specs) in &mut self.schemas {
            for spec in specs.iter_mut() {
                if spec.xsd_type == XsdType::Boolean {
                    continue;
                }
                let Some(agg) = agg.get(&(tag.as_str(), spec.name.as_str())) else {
                    continue;
                };
                if agg.all_numeric {
                    spec.numeric = Some(NumericInfo {
                        kind: if agg.is_float {
                            NumericKind::Float
                        } else {
                            NumericKind::Int
                        },
                        lo: agg.lo,
                        hi: agg.hi,
                    });
                }
            }
        }
    }

    #[must_use]
    pub fn item(&self, guid: &str) -> Option<&VanillaItem> {
        get_lower(&self.by_guid, guid)
    }
    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<&VanillaItem> {
        get_lower(&self.by_name, name).and_then(|g| self.by_guid.get(g))
    }
    pub fn schema(&self, tag: &str) -> Option<&[AttrSpec]> {
        self.schemas.get(tag).map(Vec::as_slice)
    }
    /// One attribute's spec by tag + name, via the index.
    #[must_use]
    pub fn spec(&self, tag: &str, attr: &str) -> Option<&AttrSpec> {
        let index = *self.spec_index.get(tag)?.get(attr)?;
        self.schemas.get(tag)?.get(index)
    }
    #[must_use]
    pub fn size(&self) -> usize {
        self.by_guid.len()
    }
}

// ── FieldInfo ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct FieldInfo {
    /// `None` = no curated label; fall back to the attribute name
    /// via [`FieldInfo::label_or`] (was an empty-string sentinel).
    pub label: Option<&'static str>,
    pub group: &'static str,
    pub help: Option<&'static str>,
    pub scale: f64,
    pub unit: Option<&'static str>,
}

#[must_use]
pub fn field_info(attribute: &str) -> FieldInfo {
    // Indexed once: the grouped table is not sorted (group
    // order is display order), and this runs per attribute
    // row per frame in the item editor. Label falls back to
    // the attribute name itself via label_or(attribute).
    static INDEX: std::sync::OnceLock<crate::util::FastMap<&'static str, usize>> =
        std::sync::OnceLock::new();
    let index = INDEX.get_or_init(|| {
        FIELD_INFO
            .iter()
            .enumerate()
            .map(|(i, e)| (e.attribute, i))
            .collect()
    });
    index.get(attribute).map(|&i| &FIELD_INFO[i]).map_or(
        FieldInfo {
            label: None,
            group: "Other",
            help: None,
            scale: 1.0,
            unit: None,
        },
        |e| FieldInfo {
            label: Some(e.label),
            group: e.group,
            help: e.help,
            scale: e.scale,
            unit: e.unit,
        },
    )
}

impl FieldInfo {
    #[must_use]
    pub const fn label_or<'a>(&self, attribute: &'a str) -> &'a str
    where
        'static: 'a,
    {
        match self.label {
            Some(label) => label,
            None => attribute,
        }
    }
}

// ── Validator ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// Which validation check produced an issue (was a magic string
/// compared/printed verbatim; the set is closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    GameData,
    ItemType,
    Guid,
    Name,
    Override,
    Attribute,
    Required,
    Value,
    Balance,
    Duplicate,
    Manifest,
}

impl Check {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Check::GameData => "Game data",
            Check::ItemType => "Item type",
            Check::Guid => "GUID",
            Check::Name => "Name",
            Check::Override => "Override",
            Check::Attribute => "Attribute",
            Check::Required => "Required",
            Check::Value => "Value",
            Check::Balance => "Balance",
            Check::Duplicate => "Duplicate",
            Check::Manifest => "Manifest",
        }
    }
}

impl std::fmt::Display for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub check: Check,
    pub message: String,
    pub attribute: Option<String>,
}

impl Issue {
    fn new(severity: Severity, check: Check, message: String, attribute: Option<&str>) -> Self {
        Issue {
            severity,
            check,
            message,
            attribute: attribute.map(str::to_owned),
        }
    }
    fn error(check: Check, message: String, attribute: Option<&str>) -> Self {
        Self::new(Severity::Error, check, message, attribute)
    }
    fn warning(check: Check, message: String, attribute: Option<&str>) -> Self {
        Self::new(Severity::Warning, check, message, attribute)
    }
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.check, self.message)
    }
}

fn is_canonical_guid(s: &str) -> bool {
    // Alloc-free: this runs per validated item.
    let mut parts = s.split('-');
    [8, 4, 4, 4, 12].iter().all(|len| {
        parts.next().is_some_and(|p| {
            p.len() == *len
                && p.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
    }) && parts.next().is_none()
}

fn is_ncname(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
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
            Check::GameData,
            "Game data is not available. Set the KCD2 install folder in Settings.".into(),
            None,
        )];
    };
    let Some(schema) = catalog.schema(tag) else {
        return vec![Issue::error(
            Check::ItemType,
            format!("'{tag}' is not an item type of this game version."),
            None,
        )];
    };
    let mut issues = Vec::new();
    let guid = attrs.get("Id").map_or("", String::as_str);
    let name = attrs.get("Name").map_or("", String::as_str);
    if !is_canonical_guid(guid) {
        issues.push(Issue::error(
            Check::Guid,
            format!("'{guid}' is not a canonical lowercase GUID."),
            Some("Id"),
        ));
    }
    if !name.is_empty() && !is_ncname(name) {
        issues.push(Issue::error(
            Check::Name,
            format!("Internal name '{name}' may only contain letters, digits, '_', '-' and '.'."),
            Some("Name"),
        ));
    }
    match catalog.item(guid) {
        Some(vanilla) if vanilla.tag != tag => issues.push(Issue::error(
            Check::Override,
            format!("The original item is a {}, not a {tag}.", vanilla.tag),
            Some("Id"),
        )),
        None if !name.is_empty() => {
            if let Some(clash) = catalog.by_name(name) {
                issues.push(Issue::error(
                    Check::Name,
                    format!(
                        "Internal name '{name}' is already used by the vanilla item {}.",
                        clash.guid
                    ),
                    Some("Name"),
                ));
            }
        }
        _ => {}
    }
    for attr in attrs.keys() {
        if catalog.spec(tag, attr).is_none() {
            issues.push(Issue::error(
                Check::Attribute,
                format!(
                    "'{attr}' is not a valid attribute for {tag}. The game would refuse to load the item table."
                ),
                Some(attr),
            ));
        }
    }
    for spec in schema.iter().filter(|s| s.required) {
        if attrs.get(&spec.name).map_or("", |s| s.trim()).is_empty() {
            issues.push(Issue::error(
                Check::Required,
                format!("Required attribute '{}' is missing.", spec.name),
                Some(&spec.name),
            ));
        }
    }
    for (attr, value) in attrs {
        if attr == "Id" || attr == "Name" {
            continue;
        }
        let Some(spec) = catalog.spec(tag, attr) else {
            continue;
        };
        let info = field_info(attr);
        let label = info.label_or(attr);
        if spec.xsd_type == XsdType::Boolean {
            if value != "true" && value != "false" {
                issues.push(Issue::error(
                    Check::Value,
                    format!("{label} must be true or false."),
                    Some(attr),
                ));
            }
            continue;
        }
        if let Some(numeric) = spec.numeric {
            match parse_double(value) {
                None => issues.push(Issue::error(
                    Check::Value,
                    format!("{label} must be a number, got '{value}'."),
                    Some(attr),
                )),
                Some(d) => {
                    if numeric.kind == NumericKind::Int && d.fract() != 0.0 {
                        issues.push(Issue::error(
                            Check::Value,
                            format!("{label} must be a whole number."),
                            Some(attr),
                        ));
                    }
                    {
                        let (lo, hi) = (numeric.lo, numeric.hi);
                        let bound = if d > hi {
                            Some(("above the highest", hi))
                        } else if d < lo {
                            Some(("below the lowest", lo))
                        } else {
                            None
                        };
                        if let Some((where_, bound)) = bound {
                            issues.push(Issue::warning(
                                Check::Balance,
                                format!(
                                    "{label} {} is {where_} vanilla value ({}).",
                                    fmt_bound(d),
                                    fmt_bound(bound)
                                ),
                                Some(attr),
                            ));
                        }
                    }
                }
            }
        }
        if spec.xsd_type == XsdType::NcName && !value.is_empty() && !is_ncname(value) {
            issues.push(Issue::error(
                Check::Value,
                format!("{label} contains characters the game does not accept: '{value}'."),
                Some(attr),
            ));
        }
    }
    issues
}

/// Duplicate GUID/name within a mod. Items are (tag, attrs).
#[must_use]
pub fn validate_mod(items: &[(&str, IndexMap<String, String>)]) -> Vec<Issue> {
    // Borrowed keys/labels (name lowercased only when it has
    // uppercase): cloning every guid/name/label into ordered
    // maps was the whole cost at mod scale. Issue order is
    // item order either way.
    let mut issues = Vec::new();
    let mut guids: crate::util::FastMap<&str, &str> =
        crate::util::FastMap::with_capacity_and_hasher(items.len(), Default::default());
    let mut names: crate::util::FastMap<std::borrow::Cow<'_, str>, &str> =
        crate::util::FastMap::with_capacity_and_hasher(items.len(), Default::default());
    for (_tag, attrs) in items {
        let guid = attrs.get("Id").map_or("", String::as_str);
        let name = attrs.get("Name").map_or("", String::as_str);
        let label = if name.is_empty() { guid } else { name };
        if let Some(first) = guids.get(guid) {
            issues.push(Issue::error(
                Check::Duplicate,
                format!("'{label}' and '{first}' share a GUID."),
                Some("Id"),
            ));
        }
        guids.insert(guid, label);
        let name_lo = crate::util::lowercase_cow(name);
        if let Some(first) = names.get(name_lo.as_ref()) {
            issues.push(Issue::error(
                Check::Duplicate,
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
}
