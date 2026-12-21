//! Row-kind raw anchor: an Items/Storm/Localization row ->
//! its containing file plus the element identity inside it,
//! so the Browser raw section can open the containing XML
//! at the row (highlighted) instead of a read-only note.
//!
//! The anchor is element identity, not a byte offset: table
//! rows are found by tag + id attribute values (composite
//! keys included), STORM/file-handler rows are the whole
//! document, localization rows are the `Row` whose first
//! `Cell` is the key. That survives reserialization (the
//! raw editor's semantic round-trip) where a byte/line
//! offset would not. Duplicate rows with identical identity
//! resolve to the first match — the same limitation the
//! selection identity already states.

use crate::files::IndexedFile;
use crate::language::Language;
use crate::model::ModItem;
use crate::paths::{child_dirs_ci, existing_child_ci};
use crate::xml::XmlNode;
use std::path::{Path, PathBuf};

/// Element identity of one row inside its containing XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAnchor {
    /// Table row: element tag + (id attribute, value) pairs.
    /// Values are the row's verbatim id parts, so a raw edit
    /// that changes the id makes the anchor miss — which is
    /// exactly the honest signal the typed section needs.
    Item {
        tag: String,
        id_attrs: Vec<(String, String)>,
    },
    /// The whole document is the row (STORM, file-handler
    /// roots): the root element is the anchor.
    WholeDocument,
    /// Localization key: `Row` whose first `Cell` text is
    /// the key (the shape `localization::parse_table` reads).
    LangKey { key: String },
}

impl RowAnchor {
    #[must_use]
    pub fn for_item(item: &ModItem) -> RowAnchor {
        if item.is_storm() || item.entry.is_file_handler() {
            return RowAnchor::WholeDocument;
        }
        // id parts joined with '+' in `item.id`; a part may
        // itself contain '+', so prefer the attribute values
        // when the row carries them, else split the id.
        let parts: Vec<String> = item
            .entry
            .id_keys()
            .map(|key| {
                item.find_attr_exact(key)
                    .map(crate::model::Attribute::serialize)
                    .unwrap_or_default()
            })
            .collect();
        let id_attrs = if parts.iter().all(String::is_empty) && !item.id.is_empty() {
            item.entry
                .id_keys()
                .zip(item.id.split('+'))
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect()
        } else {
            item.entry
                .id_keys()
                .zip(parts)
                .map(|(key, value)| (key.to_owned(), value))
                .collect()
        };
        RowAnchor::Item {
            tag: item.entry.xml_obj_name.to_owned(),
            id_attrs,
        }
    }

    #[must_use]
    pub fn for_lang_key(key: &str) -> RowAnchor {
        RowAnchor::LangKey {
            key: key.to_owned(),
        }
    }

    /// Short label for warnings ("perk_x", the lang key).
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            RowAnchor::Item { id_attrs, .. } => id_attrs
                .iter()
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>()
                .join("+"),
            RowAnchor::WholeDocument => "document".to_owned(),
            RowAnchor::LangKey { key } => key.clone(),
        }
    }

    fn matches(&self, node: &XmlNode) -> bool {
        match self {
            RowAnchor::Item { tag, id_attrs } => {
                node.tag == *tag
                    && id_attrs
                        .iter()
                        .all(|(name, value)| node.attr(name).unwrap_or("") == value)
            }
            RowAnchor::WholeDocument => true,
            RowAnchor::LangKey { key } => {
                node.tag == "Row"
                    && node
                        .children
                        .iter()
                        .find(|c| c.tag == "Cell")
                        .is_some_and(|cell| cell.text.trim() == key)
            }
        }
    }

    /// Element path (child indices from the root; empty =
    /// the root itself) of the first matching element, or
    /// `None` when the row is not in this document — the
    /// file changed since the row was loaded, or a raw edit
    /// removed/renamed it. Never a namesake guess.
    #[must_use]
    pub fn find_in(&self, root: &XmlNode) -> Option<Vec<usize>> {
        if matches!(self, RowAnchor::WholeDocument) || self.matches(root) {
            return Some(Vec::new());
        }
        fn walk(anchor: &RowAnchor, node: &XmlNode, path: &mut Vec<usize>) -> Option<Vec<usize>> {
            for (i, child) in node.children.iter().enumerate() {
                path.push(i);
                if anchor.matches(child) {
                    return Some(path.clone());
                }
                if let Some(found) = walk(anchor, child, path) {
                    return Some(found);
                }
                path.pop();
            }
            None
        }
        walk(self, root, &mut Vec::new())
    }

    /// Typed-parse check of a (possibly raw-edited) document:
    /// does the row still exist in it, in the shape the
    /// typed parser reads? A lang row needs its third Cell
    /// (the value) too — `parse_table` skips rows without
    /// one, so a raw edit deleting it must read as missing,
    /// not present.
    #[must_use]
    pub fn check_in(&self, root: &XmlNode) -> RowCheck {
        let Some(path) = self.find_in(root) else {
            return RowCheck::Missing;
        };
        if let RowAnchor::LangKey { .. } = self {
            let mut node = root;
            for &i in &path {
                let Some(child) = node.children.get(i) else {
                    return RowCheck::Missing;
                };
                node = child;
            }
            let cells = node.children.iter().filter(|c| c.tag == "Cell").count();
            if cells < 3 {
                return RowCheck::Missing;
            }
        }
        RowCheck::Present
    }
}

/// Result of checking a row anchor against a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowCheck {
    Present,
    Missing,
}

/// Why a row's containing file could not be resolved to a
/// readable file. Each variant is shown to the user as-is
/// (no silent read-only fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainingFile {
    Found(Box<IndexedFile>),
    /// The pak/loose file is not on disk (a mod row copied
    /// in but not exported yet, a deleted pak, …).
    NotOnDisk(String),
    /// The file is there but does not contain the row/key
    /// (changed since load, key added in the editor and not
    /// exported yet, …).
    RowNotInFile(String),
}

fn data_dirs(root: &Path, root_is_mod: bool) -> Vec<PathBuf> {
    if !root_is_mod {
        // Base game: root is the Data dir itself.
        return vec![root.to_path_buf()];
    }
    // Mod folder: every case-variant Data dir, canonical
    // spelling first — the same set the mod load reads.
    let mut dirs = child_dirs_ci(root, "Data");
    if dirs.is_empty() {
        dirs.push(root.join("Data"));
    }
    dirs
}

/// Loose file under `dir` at `inner`, segment by segment
/// case-insensitively (pak inner casing vs disk casing).
fn loose_under(dir: &Path, inner: &str) -> Option<PathBuf> {
    let mut path = dir.to_path_buf();
    for part in inner
        .replace('\\', "/")
        .split('/')
        .filter(|p| !p.is_empty())
    {
        if part == ".." {
            return None;
        }
        path = existing_child_ci(&path, part);
    }
    path.is_file().then_some(path)
}

/// Resolve an item/storm row's containing file. `root` is
/// the game Data dir (base game) or the mod folder.
/// The row's own pak is authoritative: a loose namesake
/// beside it is never substituted (wrong-source rule), and
/// a pak that is not on disk yet (copied row, unexported
/// mod) reports `NotOnDisk` instead of opening the base
/// game's file under the mod row's name.
#[must_use]
pub fn resolve_item_file(root: &Path, root_is_mod: bool, item: &ModItem) -> ContainingFile {
    let inner = item.path.inner();
    let dirs = data_dirs(root, root_is_mod);
    if let Some(pak_name) = item.path.pak() {
        for dir in &dirs {
            let pak = existing_child_ci(dir, pak_name);
            if !pak.is_file() {
                continue;
            }
            let Ok(index) = crate::pak::entry_index(&pak) else {
                continue;
            };
            if let Some((entry_inner, size)) = index
                .into_iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(inner))
            {
                // Source label as the Files index spells
                // it for this root, so the shared raw
                // detail slot recognizes the same file.
                let source = if root_is_mod {
                    let data_name = dir
                        .file_name()
                        .map_or_else(|| "Data".into(), |n| n.to_string_lossy().into_owned());
                    let pak_file = pak
                        .file_name()
                        .map_or_else(|| pak_name.into(), |n| n.to_string_lossy().into_owned());
                    format!("{data_name}/{pak_file}")
                } else {
                    pak.file_name()
                        .map_or_else(|| pak_name.into(), |n| n.to_string_lossy().into_owned())
                };
                return ContainingFile::Found(Box::new(IndexedFile::from_parts(
                    Some(pak),
                    source,
                    entry_inner,
                    size,
                    None,
                )));
            }
            return ContainingFile::RowNotInFile(format!(
                    "{inner} is not in {} — the file changed since this row was loaded; reload the source",
                    pak.display()
                ));
        }
        ContainingFile::NotOnDisk(format!(
            "{} is not on disk under {} — export the mod first, or reload the source",
            pak_name,
            root.display()
        ))
    } else {
        for dir in &dirs {
            if let Some(path) = loose_under(dir, inner) {
                let size = std::fs::metadata(&path).map_or(0, |m| m.len());
                return ContainingFile::Found(Box::new(IndexedFile::from_parts(
                    None,
                    "loose".to_owned(),
                    inner.to_owned(),
                    size,
                    Some(path),
                )));
            }
        }
        ContainingFile::NotOnDisk(format!(
            "{inner} is not on disk under {} — export the mod first, or reload the source",
            root.display()
        ))
    }
}

/// Resolve a localization key's containing file: the
/// `<Language>_xml.pak` under `root` (game dir or mod
/// folder — both load from `Localization/` there), picking
/// the entry that wins the load-time dedupe for this key
/// (`text__<mod>.xml` first, then `<language>_xml__<mod>.xml`,
/// then any other name; see `localization::merge_table_entries`).
/// Reads the pak's XML entries, so callers run this on a
/// worker, never on the click frame.
#[must_use]
pub fn resolve_lang_file(root: &Path, lang: Language, key: &str) -> ContainingFile {
    let pak = existing_child_ci(
        &existing_child_ci(root, "Localization"),
        &format!("{}_xml.pak", lang.pak_stem()),
    );
    if !pak.is_file() {
        return ContainingFile::NotOnDisk(format!(
            "{} is not on disk — export the mod first, or reload the source",
            pak.display()
        ));
    }
    let entries = match crate::pak::read_entries_filtered(&pak, |name| {
        crate::util::ends_with_ignore_case(name, ".xml")
    }) {
        Ok(entries) => entries,
        Err(e) => {
            return ContainingFile::NotOnDisk(format!("cannot read {}: {e}", pak.display()));
        }
    };
    // Same priority as the load merge, so the file shown is
    // the file the displayed value came from.
    let mut sorted: Vec<&crate::pak::PakEntry> = entries.iter().collect();
    sorted.sort_by_cached_key(|e| {
        (
            crate::localization::table_file_rank(&e.name),
            e.name.as_str(),
        )
    });
    for entry in sorted {
        if crate::localization::parse_table(&entry.data).contains_key(key) {
            let source = pak.file_name().map_or_else(
                || "localization.pak".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
            return ContainingFile::Found(Box::new(IndexedFile::from_parts(
                Some(pak),
                format!("Localization/{source}"),
                entry.name.clone(),
                entry.data.len() as u64,
                None,
            )));
        }
    }
    ContainingFile::RowNotInFile(format!(
        "key {key} is not in {} yet — export the mod first, or reload the source",
        pak.display()
    ))
}

#[cfg(test)]
mod tests;
