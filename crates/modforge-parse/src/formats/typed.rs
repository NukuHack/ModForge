//! Typed summary delta for the generic-registry families
//! where the raw XML tree is demonstrably painful:
//! `<BehaviorTrees>`, level `<Objects>`, unregistered
//! `<database>` tables, and Mannequin companion XML
//! (`<ControllerDef>`, `<TagDefinition>`, `<FragmentDefs>`,
//! `<mannequinConfig>`, `<MannequinPreview>`). Same shape
//! as the Prefab/`.cdf` scene delta: named rows with a
//! whitelist of safely editable attributes (present in the
//! file only — never invented), classified clickable
//! references, and shape warnings (duplicate identities,
//! non-numeric transforms, a tree with no `<Root>`).
//! Nothing here rewrites the document: rows carry the
//! child-index path of their element so the GUI edits
//! attributes in place in the same DOM the raw Form/Text
//! section serializes (trivia included), and unknown
//! elements/attributes are preserved by construction.

use super::scene::{
    child_sections, collect_refs, fields_of, push_warning, valid_transform, SceneField, SceneRef,
    SceneRow,
};
use crate::xml::XmlNode;

/// Which generic-registry family a root belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedKind {
    BehaviorTrees,
    LevelObjects,
    DatabaseTable,
    MannequinCompanion,
}

impl TypedKind {
    #[must_use]
    pub fn of_root(root: &XmlNode) -> Option<Self> {
        match root.tag.as_str() {
            "BehaviorTrees" => Some(Self::BehaviorTrees),
            "Objects" => Some(Self::LevelObjects),
            // Lowercase <database> is the unregistered-table
            // container; capital <Database> is Skald.
            "database" => Some(Self::DatabaseTable),
            "ControllerDef" | "TagDefinition" | "FragmentDefs" | "mannequinConfig"
            | "MannequinPreview" => Some(Self::MannequinCompanion),
            _ => None,
        }
    }

    /// Short family label for the detail title.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::BehaviorTrees => "Behavior trees",
            Self::LevelObjects => "Level objects",
            Self::DatabaseTable => "Database tables",
            Self::MannequinCompanion => "Mannequin companion",
        }
    }
}

/// Bounded typed view of one registry document (the scene
/// summary's shape, family-tagged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedSummary {
    pub kind: TypedKind,
    /// Root identity line (`BehaviorTrees`, `database`, …).
    pub title: String,
    pub root_fields: Vec<SceneField>,
    /// (label, count) pairs in display order.
    pub counts: Vec<(String, usize)>,
    pub rows: Vec<SceneRow>,
    /// Rows in the document, before the display limit.
    pub total_rows: usize,
    pub warnings: Vec<String>,
}

const TREE_FIELDS: &[&str] = &["name", "Name", "id", "Id"];
const OBJECT_FIELDS: &[&str] = &[
    "Name",
    "name",
    "Type",
    "EntityClass",
    "Id",
    "id",
    "Pos",
    "Rotate",
    "Scale",
];
const SECTION_FIELDS: &[&str] = &["name", "Name", "id", "Id", "version", "Version"];
const COMPANION_FIELDS: &[&str] = &["name", "Name", "id", "Id", "file", "File", "type", "Type"];

fn identity(node: &XmlNode) -> Option<&str> {
    ["name", "Name", "Id", "id", "AName"]
        .into_iter()
        .find_map(|attr| node.attr(attr))
        .filter(|value| !value.trim().is_empty())
}

fn make_row(
    path: Vec<usize>,
    node: &XmlNode,
    label: String,
    detail: String,
    whitelist: &[&str],
) -> SceneRow {
    let mut refs: Vec<SceneRef> = Vec::new();
    collect_refs(node, &mut refs);
    SceneRow {
        path,
        label,
        detail,
        fields: fields_of(node, whitelist),
        refs,
        child_sections: child_sections(node),
    }
}

fn dup_check<'a>(seen: &mut Vec<&'a str>, warnings: &mut Vec<String>, what: &str, name: &'a str) {
    if seen.contains(&name) {
        push_warning(warnings, format!("duplicate {what} \"{name}\""));
    } else {
        seen.push(name);
    }
}

/// Summarize a registry-family root, keeping at most
/// `limit` rows (counts and warnings cover the whole
/// document). `None` for any other root — the generic
/// tree stays the editor there.
#[must_use]
pub fn typed_summary(root: &XmlNode, limit: usize) -> Option<TypedSummary> {
    match TypedKind::of_root(root)? {
        TypedKind::BehaviorTrees => Some(behavior_trees(root, limit)),
        TypedKind::LevelObjects => Some(level_objects(root, limit)),
        TypedKind::DatabaseTable => Some(database_table(root, limit)),
        TypedKind::MannequinCompanion => Some(mannequin_companion(root, limit)),
    }
}

fn behavior_trees(root: &XmlNode, limit: usize) -> TypedSummary {
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut variables = 0;
    let mut parameters = 0;
    for (index, tree) in root.children.iter().enumerate() {
        if tree.tag != "BehaviorTree" {
            continue;
        }
        let name = identity(tree);
        match name {
            Some(name) => dup_check(&mut seen, &mut warnings, "behavior tree name", name),
            None => push_warning(&mut warnings, "a <BehaviorTree> has no name/id".to_owned()),
        }
        let mut has_root = false;
        for section in &tree.children {
            match section.tag.as_str() {
                "Root" => has_root = true,
                "Variables" => variables += section.children.len(),
                "Parameters" => parameters += section.children.len(),
                _ => {}
            }
        }
        if !has_root {
            push_warning(
                &mut warnings,
                format!(
                    "behavior tree {} has no <Root>",
                    name.unwrap_or("(unnamed)")
                ),
            );
        }
        if rows.len() < limit {
            let detail = tree
                .children
                .iter()
                .map(|section| section.tag.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            rows.push(make_row(
                vec![index],
                tree,
                name.map_or_else(|| "<BehaviorTree>".to_owned(), str::to_owned),
                detail,
                TREE_FIELDS,
            ));
        }
    }
    let total_rows = root
        .children
        .iter()
        .filter(|tree| tree.tag == "BehaviorTree")
        .count();
    if total_rows == 0 {
        push_warning(&mut warnings, "no <BehaviorTree> entries".to_owned());
    }
    let mut counts = vec![("trees".to_owned(), total_rows)];
    if variables > 0 {
        counts.push(("variables".to_owned(), variables));
    }
    if parameters > 0 {
        counts.push(("parameters".to_owned(), parameters));
    }
    TypedSummary {
        kind: TypedKind::BehaviorTrees,
        title: "BehaviorTrees".to_owned(),
        root_fields: fields_of(root, SECTION_FIELDS),
        counts,
        rows,
        total_rows,
        warnings,
    }
}

fn level_objects(root: &XmlNode, limit: usize) -> TypedSummary {
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut seen_ids: Vec<&str> = Vec::new();
    let mut entities = 0;
    let mut objects = 0;
    for (index, node) in root.children.iter().enumerate() {
        match node.tag.as_str() {
            "Entity" => entities += 1,
            "Object" => objects += 1,
            _ => continue,
        }
        let name = identity(node);
        if let Some(id) = node.attr("Id").or_else(|| node.attr("id"))
            && !id.trim().is_empty()
        {
            dup_check(&mut seen_ids, &mut warnings, "object Id", id);
        }
        for attr in ["Pos", "Rotate", "Scale"] {
            if let Some(value) = node.attr(attr)
                && !valid_transform(value)
            {
                push_warning(
                    &mut warnings,
                    format!(
                        "{} {}: {attr}=\"{value}\" is not a numeric vector",
                        node.tag,
                        name.unwrap_or("(unnamed)")
                    ),
                );
            }
        }
        if node.tag == "Entity" && node.attr("EntityClass").is_none() {
            push_warning(
                &mut warnings,
                format!("entity {} has no EntityClass", name.unwrap_or("(unnamed)")),
            );
        }
        if rows.len() < limit {
            let detail = [
                Some(node.tag.as_str()),
                node.attr("EntityClass"),
                node.attr("Type"),
                node.attr("Pos").map(|_| "placed"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            rows.push(make_row(
                vec![index],
                node,
                name.map_or_else(|| format!("<{}>", node.tag), str::to_owned),
                detail,
                OBJECT_FIELDS,
            ));
        }
    }
    let total_rows = entities + objects;
    if total_rows == 0 {
        push_warning(&mut warnings, "no <Entity>/<Object> entries".to_owned());
    }
    let mut counts = Vec::new();
    if entities > 0 {
        counts.push(("entities".to_owned(), entities));
    }
    if objects > 0 {
        counts.push(("objects".to_owned(), objects));
    }
    TypedSummary {
        kind: TypedKind::LevelObjects,
        title: "Objects (level)".to_owned(),
        root_fields: fields_of(root, SECTION_FIELDS),
        counts,
        rows,
        total_rows,
        warnings,
    }
}

fn database_table(root: &XmlNode, limit: usize) -> TypedSummary {
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut total_inner = 0;
    for (index, section) in root.children.iter().enumerate() {
        dup_check(&mut seen, &mut warnings, "database section", &section.tag);
        total_inner += section.children.len();
        if section.children.is_empty() && section.text.trim().is_empty() {
            push_warning(
                &mut warnings,
                format!("database section <{}> is empty", section.tag),
            );
        }
        if rows.len() < limit {
            // Section rows can be huge; references scan the
            // section element's own attributes plus a bounded
            // prefix of its rows (the raw tree shows the rest).
            // Shallow copy: section attributes only, so a
            // base-game-size table is never subtree-scanned
            // per section just to classify references.
            let shallow = XmlNode {
                tag: section.tag.clone(),
                attrs: section.attrs.clone(),
                children: Vec::new(),
                text: String::new(),
            };
            let mut row = make_row(
                vec![index],
                &shallow,
                section.tag.clone(),
                format!("{} row(s)", section.children.len()),
                SECTION_FIELDS,
            );
            row.child_sections = section
                .children
                .iter()
                .take(24)
                .map(|child| (child.tag.clone(), child.children.len()))
                .collect();
            rows.push(row);
        }
    }
    let total_rows = root.children.len();
    if total_rows == 0 {
        push_warning(&mut warnings, "database has no sections".to_owned());
    }
    TypedSummary {
        kind: TypedKind::DatabaseTable,
        title: match identity(root) {
            Some(name) => format!("database {name}"),
            None => "database".to_owned(),
        },
        root_fields: fields_of(root, SECTION_FIELDS),
        counts: vec![
            ("sections".to_owned(), total_rows),
            ("rows".to_owned(), total_inner),
        ],
        rows,
        total_rows,
        warnings,
    }
}

fn mannequin_companion(root: &XmlNode, limit: usize) -> TypedSummary {
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut total_rows = 0;
    // Rows are the grandchildren (section entries); a root
    // whose children are leaf entries (FragmentDefs) rows
    // those directly. Section names stay in the detail so
    // the grouping is never lost.
    for (section_index, section) in root.children.iter().enumerate() {
        if section.children.is_empty() {
            total_rows += 1;
            if rows.len() < limit {
                rows.push(make_row(
                    vec![section_index],
                    section,
                    identity(section).map_or_else(|| section.tag.clone(), str::to_owned),
                    root.tag.clone(),
                    COMPANION_FIELDS,
                ));
            }
            continue;
        }
        counts.push((section.tag.clone(), section.children.len()));
        let mut seen: Vec<&str> = Vec::new();
        for (index, entry) in section.children.iter().enumerate() {
            total_rows += 1;
            // Fragment/tag identity is often the tag itself
            // (ControllerDef FragmentDefs/<FragmentName>).
            let name = identity(entry).unwrap_or(&entry.tag);
            dup_check(
                &mut seen,
                &mut warnings,
                &format!("{} entry", section.tag),
                name,
            );
            if rows.len() < limit {
                rows.push(make_row(
                    vec![section_index, index],
                    entry,
                    name.to_owned(),
                    section.tag.clone(),
                    COMPANION_FIELDS,
                ));
            }
        }
    }
    if total_rows == 0 {
        push_warning(&mut warnings, format!("<{}> has no entries", root.tag));
    }
    if counts.is_empty() {
        counts.push(("entries".to_owned(), total_rows));
    }
    TypedSummary {
        kind: TypedKind::MannequinCompanion,
        title: root.tag.clone(),
        root_fields: fields_of(root, COMPANION_FIELDS),
        counts,
        rows,
        total_rows,
        warnings,
    }
}
