//! Typed summary of the two scene-shaped XML families —
//! `<Prefab>` and `.cdf` `<CharacterDefinition>` — for the
//! Browser Files detail. The generic XML tree/text editor
//! already edits these files whole; this is the delta that
//! beats it: named objects/attachments with their transforms,
//! model/material/texture references classified for clickable
//! jumps, and the few field shapes worth warning about
//! (non-numeric transforms, duplicate attachment names, a
//! `.cdf` with no `<Model>`). Nothing here rewrites the
//! document: rows carry the child-index path of their element
//! so the GUI edits attributes in place in the same DOM the
//! raw section serializes, and unknown elements/attributes
//! are preserved by construction (never touched).

use crate::xml::XmlNode;

/// Which scene family a root belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneKind {
    Prefab,
    CharacterDefinition,
}

impl SceneKind {
    #[must_use]
    pub fn of_root(root: &XmlNode) -> Option<Self> {
        match root.tag.as_str() {
            "Prefab" => Some(Self::Prefab),
            "CharacterDefinition" => Some(Self::CharacterDefinition),
            _ => None,
        }
    }
}

/// What a referenced path points at, for the goto target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneRefKind {
    Model,
    Material,
    Texture,
    File,
}

impl SceneRefKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Material => "material",
            Self::Texture => "texture",
            Self::File => "file",
        }
    }
}

/// One model/material/texture/file reference found on a row
/// element or one of its descendants (`<Brush File=…>`,
/// `<Attachment Binding=… Material=…>`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneRef {
    pub kind: SceneRefKind,
    /// Element carrying the reference (`Object`, `Brush`, …).
    pub element: String,
    pub attr: String,
    pub value: String,
}

/// One safely editable attribute of a row (or the root):
/// present in the file and on the family's whitelist, so the
/// typed editor never invents attributes the game did not
/// ship — adding fields stays the raw tree's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneField {
    pub attr: String,
    pub value: String,
    /// Transform-shaped (`Pos`/`Rotate`/`Scale`): the GUI
    /// warns while the value is not a numeric vector.
    pub numeric: bool,
}

/// One object / attachment / model row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneRow {
    /// Child-index path from the root to this element.
    pub path: Vec<usize>,
    pub label: String,
    pub detail: String,
    pub fields: Vec<SceneField>,
    pub refs: Vec<SceneRef>,
    /// Direct child sections as (tag, child count), in file
    /// order — what the row carries beyond its attributes.
    pub child_sections: Vec<(String, usize)>,
}

/// Bounded typed view of one scene document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneSummary {
    pub kind: SceneKind,
    /// Root identity line (`Prefab Id=…`, `CharacterDefinition`).
    pub title: String,
    pub root_fields: Vec<SceneField>,
    /// (label, count) pairs in display order.
    pub counts: Vec<(String, usize)>,
    pub rows: Vec<SceneRow>,
    /// Rows in the document, before the display limit.
    pub total_rows: usize,
    pub warnings: Vec<String>,
}

const PREFAB_OBJECT_FIELDS: &[&str] = &[
    "Name",
    "Type",
    "EntityClass",
    "Id",
    "Pos",
    "Rotate",
    "Scale",
];
const CDF_MODEL_FIELDS: &[&str] = &["File", "Material"];
const CDF_ATTACHMENT_FIELDS: &[&str] = &["Type", "AName", "Binding", "Material", "Flags"];
/// References collected per row; a brush-heavy object must
/// not flood the detail pane (the raw tree shows the rest).
const MAX_REFS_PER_ROW: usize = 12;
const MAX_WARNINGS: usize = 12;

/// Transform value shape: 1–4 comma/space separated finite
/// numbers (`Pos="1,2,3"`, quaternion `Rotate`, uniform or
/// per-axis `Scale`). Empty is not a transform.
#[must_use]
pub fn valid_transform(value: &str) -> bool {
    let mut count = 0;
    for part in value.split([',', ' ', '\t']).filter(|p| !p.is_empty()) {
        count += 1;
        if count > 4 || !part.parse::<f64>().is_ok_and(f64::is_finite) {
            return false;
        }
    }
    count > 0
}

pub(super) fn fields_of(node: &XmlNode, whitelist: &[&str]) -> Vec<SceneField> {
    whitelist
        .iter()
        .filter_map(|attr| {
            node.attr(attr).map(|value| SceneField {
                attr: (*attr).to_owned(),
                value: value.to_owned(),
                numeric: matches!(*attr, "Pos" | "Rotate" | "Scale"),
            })
        })
        .collect()
}

/// Classify one attribute value as a reference, if it is
/// one. Extension decides first (a `File="x.mtl"` is a
/// material whatever the attribute is called); the known
/// reference attributes (`Binding`, `Material`, `File`, …)
/// count even without a recognized extension, because a
/// `.cdf` material is often a bare material name.
fn classify_ref(attr: &str, value: &str) -> Option<SceneRefKind> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let by_ext = [
        (".mtl", SceneRefKind::Material),
        (".dds", SceneRefKind::Texture),
        (".tif", SceneRefKind::Texture),
        (".tiff", SceneRefKind::Texture),
        (".cgf", SceneRefKind::Model),
        (".cga", SceneRefKind::Model),
        (".chr", SceneRefKind::Model),
        (".skin", SceneRefKind::Model),
        (".cdf", SceneRefKind::Model),
        (".xml", SceneRefKind::File),
        (".ent", SceneRefKind::File),
        (".lua", SceneRefKind::File),
        (".adb", SceneRefKind::File),
        (".gfx", SceneRefKind::File),
        (".bk2", SceneRefKind::File),
        (".ogg", SceneRefKind::File),
        (".wav", SceneRefKind::File),
    ]
    .into_iter()
    .find(|(ext, _)| lower.ends_with(ext))
    .map(|(_, kind)| kind);
    if by_ext.is_some() {
        return by_ext;
    }
    match attr {
        "Binding" | "Model" => Some(SceneRefKind::Model),
        "Material" => Some(SceneRefKind::Material),
        "Texture" => Some(SceneRefKind::Texture),
        "File" if value.contains(['/', '\\']) => Some(SceneRefKind::File),
        _ => None,
    }
}

pub(super) fn collect_refs(node: &XmlNode, out: &mut Vec<SceneRef>) {
    if out.len() >= MAX_REFS_PER_ROW {
        return;
    }
    for (attr, value) in &node.attrs {
        if let Some(kind) = classify_ref(attr, value) {
            let reference = SceneRef {
                kind,
                element: node.tag.clone(),
                attr: attr.clone(),
                value: value.trim().to_owned(),
            };
            if !out.contains(&reference) {
                out.push(reference);
                if out.len() >= MAX_REFS_PER_ROW {
                    return;
                }
            }
        }
    }
    for child in &node.children {
        collect_refs(child, out);
        if out.len() >= MAX_REFS_PER_ROW {
            return;
        }
    }
}

pub(super) fn child_sections(node: &XmlNode) -> Vec<(String, usize)> {
    node.children
        .iter()
        .map(|child| (child.tag.clone(), child.children.len()))
        .collect()
}

pub(super) fn push_warning(warnings: &mut Vec<String>, warning: String) {
    if warnings.len() < MAX_WARNINGS && !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

/// Summarize a `<Prefab>` / `<CharacterDefinition>` root,
/// keeping at most `limit` rows (counts and warnings still
/// cover the whole document). `None` for any other root.
#[must_use]
pub fn scene_summary(root: &XmlNode, limit: usize) -> Option<SceneSummary> {
    match SceneKind::of_root(root)? {
        SceneKind::Prefab => Some(prefab_summary(root, limit)),
        SceneKind::CharacterDefinition => Some(cdf_summary(root, limit)),
    }
}

fn prefab_summary(root: &XmlNode, limit: usize) -> SceneSummary {
    let mut rows = Vec::new();
    let mut total_rows = 0;
    let mut warnings = Vec::new();
    let mut tags = 0;
    let mut links = 0;
    for (section_index, section) in root.children.iter().enumerate() {
        match section.tag.as_str() {
            "Tags" => tags += section.children.len(),
            "NestedLinks" => links += section.children.len(),
            "Objects" => {
                for (index, object) in section.children.iter().enumerate() {
                    total_rows += 1;
                    let name = object.attr("Name").unwrap_or("");
                    for attr in ["Pos", "Rotate", "Scale"] {
                        if let Some(value) = object.attr(attr)
                            && !valid_transform(value)
                        {
                            push_warning(
                                &mut warnings,
                                format!(
                                    "object {}: {attr}=\"{value}\" is not a numeric vector",
                                    if name.is_empty() { "(unnamed)" } else { name }
                                ),
                            );
                        }
                    }
                    if rows.len() >= limit {
                        continue;
                    }
                    let mut refs = Vec::new();
                    collect_refs(object, &mut refs);
                    let detail = [
                        object.attr("Type"),
                        object.attr("EntityClass"),
                        object.attr("Pos").map(|_| "placed"),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                    rows.push(SceneRow {
                        path: vec![section_index, index],
                        label: if name.is_empty() {
                            format!("<{}>", object.tag)
                        } else {
                            name.to_owned()
                        },
                        detail,
                        fields: fields_of(object, PREFAB_OBJECT_FIELDS),
                        refs,
                        child_sections: child_sections(object),
                    });
                }
            }
            _ => {}
        }
    }
    if total_rows == 0 {
        push_warning(&mut warnings, "prefab has no objects".to_owned());
    }
    let mut counts = vec![("objects".to_owned(), total_rows)];
    if tags > 0 {
        counts.push(("tags".to_owned(), tags));
    }
    if links > 0 {
        counts.push(("nested links".to_owned(), links));
    }
    SceneSummary {
        kind: SceneKind::Prefab,
        title: match root.attr("Id") {
            Some(id) => format!("Prefab Id={id}"),
            None => "Prefab".to_owned(),
        },
        root_fields: fields_of(root, &["Id", "GenerateHLod"]),
        counts,
        rows,
        total_rows,
        warnings,
    }
}

fn cdf_summary(root: &XmlNode, limit: usize) -> SceneSummary {
    let mut rows = Vec::new();
    let mut total_rows = 0;
    let mut warnings = Vec::new();
    let mut attachments = 0;
    let mut modifiers = 0;
    let mut has_model = false;
    let mut seen_names: Vec<&str> = Vec::new();
    for (section_index, section) in root.children.iter().enumerate() {
        match section.tag.as_str() {
            "Model" => {
                has_model = true;
                total_rows += 1;
                if rows.len() < limit {
                    let mut refs = Vec::new();
                    collect_refs(section, &mut refs);
                    rows.push(SceneRow {
                        path: vec![section_index],
                        label: "Model".to_owned(),
                        detail: section.attr("File").unwrap_or("").to_owned(),
                        fields: fields_of(section, CDF_MODEL_FIELDS),
                        refs,
                        child_sections: child_sections(section),
                    });
                }
            }
            "AttachmentList" => {
                for (index, attachment) in section.children.iter().enumerate() {
                    attachments += 1;
                    total_rows += 1;
                    let name = attachment.attr("AName").unwrap_or("");
                    if !name.is_empty() {
                        if seen_names.contains(&name) {
                            push_warning(
                                &mut warnings,
                                format!("duplicate attachment AName \"{name}\""),
                            );
                        } else {
                            seen_names.push(name);
                        }
                    }
                    if rows.len() >= limit {
                        continue;
                    }
                    let mut refs = Vec::new();
                    collect_refs(attachment, &mut refs);
                    rows.push(SceneRow {
                        path: vec![section_index, index],
                        label: if name.is_empty() {
                            format!("<{}>", attachment.tag)
                        } else {
                            name.to_owned()
                        },
                        detail: attachment.attr("Type").unwrap_or("").to_owned(),
                        fields: fields_of(attachment, CDF_ATTACHMENT_FIELDS),
                        refs,
                        child_sections: child_sections(attachment),
                    });
                }
            }
            "Modifiers" => modifiers += section.children.len(),
            _ => {}
        }
    }
    if !has_model {
        push_warning(
            &mut warnings,
            "character definition has no <Model>".to_owned(),
        );
    }
    let mut counts = vec![("attachments".to_owned(), attachments)];
    if modifiers > 0 {
        counts.push(("modifiers".to_owned(), modifiers));
    }
    SceneSummary {
        kind: SceneKind::CharacterDefinition,
        title: "CharacterDefinition".to_owned(),
        root_fields: fields_of(root, &["Name"]),
        counts,
        rows,
        total_rows,
        warnings,
    }
}

/// Resolve a row path to its element, mutably — the GUI's
/// in-place field edits. `None` when the document changed
/// under the summary (raw edit removed the element).
pub fn scene_row_mut<'a>(root: &'a mut XmlNode, path: &[usize]) -> Option<&'a mut XmlNode> {
    let mut node = root;
    for &index in path {
        node = node.children.get_mut(index)?;
    }
    Some(node)
}
