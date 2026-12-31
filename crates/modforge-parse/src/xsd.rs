//! Generic XSD schema validation for table XML — the
//! schema-driven engine behind "more `.xsd`-derived
//! editors + schema validation beyond item.xsd".
//!
//! The game ships XSDs beside its tables (`item.xsd` is
//! the known one; tables also carry
//! `xsi:noNamespaceSchemaLocation="InventoryPreset.xsd"`
//! and friends). This parses the XSD subset those files
//! use — top-level `xs:element` with inline or named
//! `xs:complexType`, `xs:attribute` (name/type/use/
//! default/fixed), named `xs:simpleType` restrictions
//! (enumeration, pattern, min/maxInclusive/Exclusive,
//! length/minLength/maxLength) — and validates an XML
//! document's rows against it with named issues.
//!
//! Deliberately not a full XSD implementation: no
//! imports/includes resolution, no mixed content, no
//! occurrence counting beyond required attributes, and
//! `xs:pattern` is reported as a named *unverifiable*
//! facet instead of guessed at (no regex engine in the
//! tree, and XSD patterns are implicitly anchored — a
//! hand-rolled matcher would bless wrong values).
//! Unknown attribute *types* are accepted as strings:
//! the schema is the game's, and refusing a type this
//! engine does not know would flag valid rows.

use crate::error::{Error, Result};
use crate::xml::{parse, XmlNode};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One attribute declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsdAttr {
    pub name: String,
    /// Declared type with any `xs:`/namespace prefix
    /// stripped; a named simpleType resolves to its
    /// restriction at parse time.
    pub ty: String,
    pub required: bool,
    pub default: Option<String>,
    pub fixed: Option<String>,
    pub enumeration: Vec<String>,
    pub pattern: Option<String>,
    pub min_inclusive: Option<String>,
    pub max_inclusive: Option<String>,
    pub min_exclusive: Option<String>,
    pub max_exclusive: Option<String>,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
}

/// One element declaration: its attributes and the child
/// element names its complexType allows (empty = leaf /
/// unconstrained children are not checked).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XsdElement {
    pub name: String,
    pub attrs: Vec<XsdAttr>,
    pub children: Vec<String>,
}

/// A parsed schema: elements by name (first wins).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XsdSchema {
    pub elements: BTreeMap<String, XsdElement>,
    /// Named simpleTypes that carried a pattern facet:
    /// named so callers can say what was not verified.
    pub unverifiable_patterns: Vec<String>,
}

impl XsdSchema {
    #[must_use]
    pub fn element(&self, name: &str) -> Option<&XsdElement> {
        self.elements.get(name)
    }
}

fn local(tag: &str) -> &str {
    tag.rsplit(':').next().unwrap_or(tag)
}

fn strip_prefix(ty: &str) -> &str {
    ty.rsplit(':').next().unwrap_or(ty)
}

#[derive(Default)]
struct SimpleType {
    base: String,
    enumeration: Vec<String>,
    pattern: Option<String>,
    min_inclusive: Option<String>,
    max_inclusive: Option<String>,
    min_exclusive: Option<String>,
    max_exclusive: Option<String>,
    min_length: Option<usize>,
    max_length: Option<usize>,
}

fn parse_simple_type(node: &XmlNode) -> SimpleType {
    let mut out = SimpleType::default();
    for child in &node.children {
        if local(&child.tag) != "restriction" {
            continue;
        }
        strip_prefix(child.attr("base").unwrap_or("string")).clone_into(&mut out.base);
        for facet in &child.children {
            let value = facet.attr("value").unwrap_or_default().to_owned();
            match local(&facet.tag) {
                "enumeration" => out.enumeration.push(value),
                "pattern" => out.pattern = Some(value),
                "minInclusive" => out.min_inclusive = Some(value),
                "maxInclusive" => out.max_inclusive = Some(value),
                "minExclusive" => out.min_exclusive = Some(value),
                "maxExclusive" => out.max_exclusive = Some(value),
                "length" => {
                    out.min_length = value.parse().ok();
                    out.max_length = value.parse().ok();
                }
                "minLength" => out.min_length = value.parse().ok(),
                "maxLength" => out.max_length = value.parse().ok(),
                _ => {}
            }
        }
    }
    out
}

fn parse_attr(node: &XmlNode, simple: &BTreeMap<String, SimpleType>) -> Option<XsdAttr> {
    let name = node.attr("name")?.to_owned();
    let declared = strip_prefix(node.attr("type").unwrap_or("string")).to_owned();
    // Inline simpleType under the attribute, else a named one.
    let inline = node
        .children
        .iter()
        .find(|c| local(&c.tag) == "simpleType")
        .map(parse_simple_type);
    let restriction = inline.as_ref().or_else(|| simple.get(&declared));
    let ty = restriction.map_or_else(
        || declared.clone(),
        |r| {
            if r.base.is_empty() {
                declared.clone()
            } else {
                r.base.clone()
            }
        },
    );
    Some(XsdAttr {
        name,
        ty,
        required: node.attr("use") == Some("required"),
        default: node.attr("default").map(str::to_owned),
        fixed: node.attr("fixed").map(str::to_owned),
        enumeration: restriction.map_or_else(Vec::new, |r| r.enumeration.clone()),
        pattern: restriction.and_then(|r| r.pattern.clone()),
        min_inclusive: restriction.and_then(|r| r.min_inclusive.clone()),
        max_inclusive: restriction.and_then(|r| r.max_inclusive.clone()),
        min_exclusive: restriction.and_then(|r| r.min_exclusive.clone()),
        max_exclusive: restriction.and_then(|r| r.max_exclusive.clone()),
        min_length: restriction.and_then(|r| r.min_length),
        max_length: restriction.and_then(|r| r.max_length),
    })
}

fn parse_complex_type(
    node: &XmlNode,
    simple: &BTreeMap<String, SimpleType>,
) -> (Vec<XsdAttr>, Vec<String>) {
    let mut attrs = Vec::new();
    let mut children = Vec::new();
    for child in &node.children {
        match local(&child.tag) {
            "attribute" => {
                if let Some(attr) = parse_attr(child, simple) {
                    attrs.push(attr);
                }
            }
            "sequence" | "choice" | "all" => {
                for grand in &child.children {
                    if local(&grand.tag) == "element"
                        && let Some(name) = grand.attr("name").or_else(|| grand.attr("ref"))
                    {
                        children.push(strip_prefix(name).to_owned());
                    }
                }
            }
            "complexContent" | "simpleContent" => {
                for grand in &child.children {
                    if matches!(local(&grand.tag), "extension" | "restriction") {
                        let (mut a, mut c) = parse_complex_type(grand, simple);
                        attrs.append(&mut a);
                        children.append(&mut c);
                    }
                }
            }
            _ => {}
        }
    }
    (attrs, children)
}

/// Parse an XSD document. `Err` only when the bytes are
/// not XML at all; a schema with no element declarations
/// parses to an empty schema (callers name that).
pub fn parse_xsd(data: &[u8], source_name: &str) -> Result<XsdSchema> {
    let root = parse(data).ok_or_else(|| Error::Parse {
        file: source_name.to_owned(),
        detail: "not readable: malformed XML".to_owned(),
    })?;
    let mut simple: BTreeMap<String, SimpleType> = BTreeMap::new();
    let mut complex: BTreeMap<String, (Vec<XsdAttr>, Vec<String>)> = BTreeMap::new();
    // Named types first, so elements can reference them.
    for child in &root.children {
        match local(&child.tag) {
            "simpleType" => {
                if let Some(name) = child.attr("name") {
                    simple.insert(name.to_owned(), parse_simple_type(child));
                }
            }
            "complexType" => {
                if let Some(name) = child.attr("name") {
                    // Attributes may reference simpleTypes
                    // declared later; resolved in a second
                    // pass below by re-parsing with the full
                    // simple map.
                    complex.insert(name.to_owned(), (Vec::new(), Vec::new()));
                }
            }
            _ => {}
        }
    }
    for child in &root.children {
        if local(&child.tag) == "complexType"
            && let Some(name) = child.attr("name")
        {
            complex.insert(name.to_owned(), parse_complex_type(child, &simple));
        }
    }
    let mut schema = XsdSchema {
        unverifiable_patterns: simple
            .iter()
            .filter(|(_, t)| t.pattern.is_some())
            .map(|(name, _)| name.clone())
            .collect(),
        ..XsdSchema::default()
    };
    for child in &root.children {
        if local(&child.tag) != "element" {
            continue;
        }
        let Some(name) = child.attr("name") else {
            continue;
        };
        let (attrs, children) = if let Some(inline) = child
            .children
            .iter()
            .find(|c| local(&c.tag) == "complexType")
        {
            parse_complex_type(inline, &simple)
        } else if let Some(ty) = child.attr("type") {
            complex.get(strip_prefix(ty)).cloned().unwrap_or_default()
        } else {
            (Vec::new(), Vec::new())
        };
        schema
            .elements
            .entry(name.to_owned())
            .or_insert_with(|| XsdElement {
                name: name.to_owned(),
                attrs,
                children,
            });
    }
    Ok(schema)
}

/// What one validation issue is. Severity is the caller's
/// mapping; the kind is named in every message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XsdIssueKind {
    MissingRequiredAttr,
    UnknownAttr,
    BadValue,
    UnknownElement,
}

impl XsdIssueKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::MissingRequiredAttr => "missing-required-attribute",
            Self::UnknownAttr => "unknown-attribute",
            Self::BadValue => "bad-value",
            Self::UnknownElement => "unknown-element",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsdIssue {
    pub kind: XsdIssueKind,
    /// Row identity for humans: `<tag>[@Id=…]`-ish path.
    pub location: String,
    pub detail: String,
}

impl std::fmt::Display for XsdIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.kind.name(), self.location, self.detail)
    }
}

fn is_ncname(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn value_problem(attr: &XsdAttr, value: &str) -> Option<String> {
    if let Some(fixed) = &attr.fixed
        && value != fixed
    {
        return Some(format!(
            "attribute \"{}\" is fixed to \"{fixed}\", got \"{value}\"",
            attr.name
        ));
    }
    if !attr.enumeration.is_empty() && !attr.enumeration.iter().any(|e| e == value) {
        return Some(format!(
            "attribute \"{}\" must be one of [{}], got \"{value}\"",
            attr.name,
            attr.enumeration.join(", ")
        ));
    }
    let numeric = |bound: &Option<String>| bound.as_deref().and_then(|b| b.parse::<f64>().ok());
    let check_range = |v: f64| -> Option<String> {
        if let Some(min) = numeric(&attr.min_inclusive)
            && v < min
        {
            return Some(format!(
                "attribute \"{}\" must be >= {min}, got \"{value}\"",
                attr.name
            ));
        }
        if let Some(max) = numeric(&attr.max_inclusive)
            && v > max
        {
            return Some(format!(
                "attribute \"{}\" must be <= {max}, got \"{value}\"",
                attr.name
            ));
        }
        if let Some(min) = numeric(&attr.min_exclusive)
            && v <= min
        {
            return Some(format!(
                "attribute \"{}\" must be > {min}, got \"{value}\"",
                attr.name
            ));
        }
        if let Some(max) = numeric(&attr.max_exclusive)
            && v >= max
        {
            return Some(format!(
                "attribute \"{}\" must be < {max}, got \"{value}\"",
                attr.name
            ));
        }
        None
    };
    let bad = |want: &str| {
        Some(format!(
            "attribute \"{}\" must be {want}, got \"{value}\"",
            attr.name
        ))
    };
    match attr.ty.as_str() {
        "boolean" => {
            if !matches!(value, "true" | "false" | "1" | "0") {
                return bad("a boolean (true/false/1/0)");
            }
        }
        "byte" | "short" | "int" | "long" | "integer" | "nonNegativeInteger"
        | "positiveInteger" | "unsignedByte" | "unsignedShort" | "unsignedInt" | "unsignedLong" => {
            let Ok(v) = value.trim().parse::<i64>() else {
                return bad("a whole number");
            };
            if (attr.ty.starts_with("unsigned") || attr.ty == "nonNegativeInteger") && v < 0 {
                return bad("a non-negative whole number");
            }
            if attr.ty == "positiveInteger" && v <= 0 {
                return bad("a positive whole number");
            }
            if let Some(problem) = check_range(v as f64) {
                return Some(problem);
            }
        }
        "decimal" | "float" | "double" => {
            let Ok(v) = value.trim().parse::<f64>() else {
                return bad("a number");
            };
            if !v.is_finite() && !matches!(value.trim(), "INF" | "-INF" | "NaN") {
                return bad("a finite number");
            }
            if let Some(problem) = check_range(v) {
                return Some(problem);
            }
        }
        "NCName" | "Name" | "ID" | "IDREF" | "token" if !value.is_empty() && !is_ncname(value) => {
            return bad("an NCName");
        }
        _ => {}
    }
    let len = value.chars().count();
    if let Some(min) = attr.min_length
        && len < min
    {
        return Some(format!(
            "attribute \"{}\" must be at least {min} character(s), got \"{value}\"",
            attr.name
        ));
    }
    if let Some(max) = attr.max_length
        && len > max
    {
        return Some(format!(
            "attribute \"{}\" must be at most {max} character(s), got \"{value}\"",
            attr.name
        ));
    }
    None
}

fn row_label(node: &XmlNode) -> String {
    for key in ["Id", "id", "Name", "name", "StringName"] {
        if let Some(v) = node.attr(key).filter(|v| !v.is_empty()) {
            return format!("<{} {key}=\"{v}\">", node.tag);
        }
    }
    format!("<{}>", node.tag)
}

fn validate_node(schema: &XsdSchema, node: &XmlNode, issues: &mut Vec<XsdIssue>, depth: usize) {
    // Table shape: <database><Group><Row/></Group></database>.
    // A node whose tag the schema declares is validated;
    // undeclared containers are walked through, and only
    // flagged when a declared parent restricts children.
    if depth > 64 {
        return;
    }
    if let Some(element) = schema.element(&node.tag) {
        let location = row_label(node);
        for attr in &element.attrs {
            match node.attr(&attr.name) {
                None => {
                    if attr.required {
                        issues.push(XsdIssue {
                            kind: XsdIssueKind::MissingRequiredAttr,
                            location: location.clone(),
                            detail: format!(
                                "required attribute \"{}\" ({}) is missing",
                                attr.name, attr.ty
                            ),
                        });
                    }
                }
                Some(value) => {
                    if let Some(detail) = value_problem(attr, value) {
                        issues.push(XsdIssue {
                            kind: XsdIssueKind::BadValue,
                            location: location.clone(),
                            detail,
                        });
                    }
                }
            }
        }
        if !element.attrs.is_empty() {
            for (name, _) in &node.attrs {
                if name.starts_with("xmlns") || name.contains(':') {
                    continue;
                }
                if !element.attrs.iter().any(|a| &a.name == name) {
                    issues.push(XsdIssue {
                        kind: XsdIssueKind::UnknownAttr,
                        location: location.clone(),
                        detail: format!(
                            "attribute \"{name}\" is not declared for <{}> in the schema",
                            node.tag
                        ),
                    });
                }
            }
        }
        if !element.children.is_empty() {
            for child in &node.children {
                if !element.children.iter().any(|c| c == &child.tag) {
                    issues.push(XsdIssue {
                        kind: XsdIssueKind::UnknownElement,
                        location: location.clone(),
                        detail: format!(
                            "child <{}> is not declared under <{}> (allowed: {})",
                            child.tag,
                            node.tag,
                            element.children.join(", ")
                        ),
                    });
                }
            }
        }
    }
    for child in &node.children {
        validate_node(schema, child, issues, depth + 1);
    }
}

/// Validate one XML document against a schema. Issues in
/// document order; callers sort/dedupe for display.
#[must_use]
pub fn validate_xml(schema: &XsdSchema, root: &XmlNode) -> Vec<XsdIssue> {
    let mut issues = Vec::new();
    validate_node(schema, root, &mut issues, 0);
    issues
}

/// The schema a document names for itself:
/// `xsi:noNamespaceSchemaLocation="Foo.xsd"` (any prefix),
/// as a bare file name.
#[must_use]
pub fn declared_schema_name(root: &XmlNode) -> Option<String> {
    root.attrs.iter().find_map(|(name, value)| {
        (local(name) == "noNamespaceSchemaLocation")
            .then(|| value.rsplit(['/', '\\']).next().unwrap_or(value).to_owned())
    })
}

// --- Schema-derived editor form ------------------------------------
//
// The typed form behind "more .xsd-derived editors": any
// discovered schema (not just item.xsd) yields editable
// rows for the elements it declares, wherever they sit in
// the document. Fields carry the schema facts the editor
// renders (enum choices, numeric/boolean kind, required,
// default/fixed) and the live validation problem for the
// current value — the same `value_problem` the validator
// uses, so form and `--validate` never disagree. Unknown
// attributes/elements are listed as preserved, never
// edited or dropped: applying an edit touches exactly one
// attribute in the DOM, so the trivia-preserving
// serializer keeps comments/layout/unknowns in place.

/// How a form field edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormFieldKind {
    Text,
    Integer,
    Number,
    Boolean,
    Enum,
}

impl XsdAttr {
    #[must_use]
    pub fn field_kind(&self) -> FormFieldKind {
        if self.enumeration.is_empty() {
            match self.ty.as_str() {
                "boolean" => FormFieldKind::Boolean,
                "decimal" | "float" | "double" => FormFieldKind::Number,
                "byte" | "short" | "int" | "long" | "integer" | "nonNegativeInteger"
                | "positiveInteger" | "unsignedByte" | "unsignedShort" | "unsignedInt"
                | "unsignedLong" => FormFieldKind::Integer,
                _ => FormFieldKind::Text,
            }
        } else {
            FormFieldKind::Enum
        }
    }
    /// Live problem for a candidate value (`None` value =
    /// attribute absent): required-missing, enum/range/
    /// type/length/fixed — validator-identical wording.
    #[must_use]
    pub fn problem_for(&self, value: Option<&str>) -> Option<String> {
        match value {
            None if self.required => Some(format!(
                "required attribute \"{}\" ({}) is missing",
                self.name, self.ty
            )),
            None => None,
            Some(value) => value_problem(self, value),
        }
    }
}

/// One editable field of a form row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsdFormField {
    pub attr: XsdAttr,
    pub value: Option<String>,
    pub problem: Option<String>,
}

/// One schema-declared element as a form row: DOM path
/// (child indices from the root), human label, declared
/// fields in schema order, and the unknown attributes
/// present on the element (preserved verbatim).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsdFormRow {
    pub path: Vec<usize>,
    pub label: String,
    pub fields: Vec<XsdFormField>,
    pub unknown_attrs: Vec<(String, String)>,
}

/// Form rows for every schema-declared element in the
/// document (document order, capped at `cap` rows; second
/// value is the uncapped total so the UI can name what it
/// is not showing).
#[must_use]
pub fn form_rows(schema: &XsdSchema, root: &XmlNode, cap: usize) -> (Vec<XsdFormRow>, usize) {
    fn walk(
        schema: &XsdSchema,
        node: &XmlNode,
        path: &mut Vec<usize>,
        rows: &mut Vec<XsdFormRow>,
        total: &mut usize,
        cap: usize,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        if let Some(element) = schema.element(&node.tag) {
            *total += 1;
            if rows.len() < cap {
                let fields = element
                    .attrs
                    .iter()
                    .map(|attr| {
                        let value = node.attr(&attr.name).map(str::to_owned);
                        let problem = attr.problem_for(value.as_deref());
                        XsdFormField {
                            attr: attr.clone(),
                            value,
                            problem,
                        }
                    })
                    .collect();
                let unknown_attrs = node
                    .attrs
                    .iter()
                    .filter(|(name, _)| {
                        !name.starts_with("xmlns")
                            && !name.contains(':')
                            && !element.attrs.iter().any(|a| &a.name == name)
                    })
                    .cloned()
                    .collect();
                rows.push(XsdFormRow {
                    path: path.clone(),
                    label: row_label(node),
                    fields,
                    unknown_attrs,
                });
            }
        }
        for (i, child) in node.children.iter().enumerate() {
            path.push(i);
            walk(schema, child, path, rows, total, cap, depth + 1);
            path.pop();
        }
    }
    let mut rows = Vec::new();
    let mut total = 0;
    walk(schema, root, &mut Vec::new(), &mut rows, &mut total, cap, 0);
    (rows, total)
}

/// Apply one form edit at a row path: set (`Some`) or
/// remove (`None`) exactly that attribute, preserving
/// attribute order and every unknown attribute/element.
/// False when the path no longer resolves (stale form).
pub fn apply_form_edit(
    root: &mut XmlNode,
    path: &[usize],
    attr_name: &str,
    value: Option<&str>,
) -> bool {
    let mut node = root;
    for &index in path {
        let Some(child) = node.children.get_mut(index) else {
            return false;
        };
        node = child;
    }
    match value {
        Some(value) => node.set_attr(attr_name, value.to_owned()),
        None => node.attrs.retain(|(name, _)| name != attr_name),
    }
    true
}

/// Which discovered schema a document uses: its declared
/// `noNamespaceSchemaLocation` first, else a schema whose
/// stem matches the document's file stem (`item.xml` →
/// `item.xsd`), case-insensitively. `available` are
/// display paths from [`discover_schemas`] or an index;
/// the returned value is the matching entry verbatim.
#[must_use]
pub fn schema_for_document(root: &XmlNode, inner: &str, available: &[String]) -> Option<String> {
    let file_name = |path: &str| {
        path.rsplit(['/', '\\', ':'])
            .next()
            .unwrap_or(path)
            .to_owned()
    };
    if let Some(declared) = declared_schema_name(root)
        && let Some(found) = available
            .iter()
            .find(|candidate| file_name(candidate).eq_ignore_ascii_case(&declared))
    {
        return Some(found.clone());
    }
    let stem = file_name(inner);
    let stem = stem.rsplit_once('.').map_or(stem.as_str(), |(s, _)| s);
    available
        .iter()
        .find(|candidate| {
            let name = file_name(candidate);
            name.rsplit_once('.').is_some_and(|(s, ext)| {
                ext.eq_ignore_ascii_case("xsd") && s.eq_ignore_ascii_case(stem)
            })
        })
        .cloned()
}

/// Discover `.xsd` files in a game folder: loose under
/// `Data/` (bounded walk) and entries of `Data/*.pak`
/// (central directories only, via the pak index).
/// Returns sorted display paths (`Data/Tables.pak:Libs/…`
/// for packed). Discovery only — reading a schema is the
/// caller's explicit step.
#[must_use]
pub fn discover_schemas(game_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let data = game_dir.join("Data");
    fn walk(dir: &Path, base: &Path, depth: usize, out: &mut Vec<String>) {
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&path, base, depth - 1, out);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xsd"))
                && let Ok(rel) = path.strip_prefix(base)
            {
                out.push(crate::util::slash_path(rel));
            }
        }
    }
    walk(&data, game_dir, 6, &mut out);
    if let Ok(entries) = std::fs::read_dir(&data) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
            {
                continue;
            }
            if let Ok(index) = crate::pak::entry_index(&path) {
                for (name, _) in index {
                    if crate::util::ends_with_ignore_case(&name, ".xsd") {
                        out.push(format!(
                            "Data/{}:{}",
                            entry.file_name().to_string_lossy(),
                            name.replace('\\', "/")
                        ));
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Read one schema by a [`discover_schemas`] display path
/// or a plain filesystem path.
pub fn read_schema(game_dir: &Path, display: &str) -> Result<XsdSchema> {
    if let Some((pak, inner)) = display.split_once(':')
        && crate::util::ends_with_ignore_case(pak, ".pak")
    {
        let entries = crate::pak::read_entries_filtered(&game_dir.join(pak), |name| {
            name.replace('\\', "/").eq_ignore_ascii_case(inner)
        })?;
        let entry = entries
            .first()
            .ok_or_else(|| Error::msg(format!("{inner} not found in {pak}")))?;
        return parse_xsd(&entry.data, display);
    }
    let path: PathBuf = if Path::new(display).is_absolute() {
        PathBuf::from(display)
    } else {
        game_dir.join(display)
    };
    let bytes = std::fs::read(&path)?;
    parse_xsd(&bytes, display)
}

#[cfg(test)]
mod tests;
