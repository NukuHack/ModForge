use crate::catalog::{validate_item, validate_mod, Check, Issue, ItemCatalog, Severity};
use crate::model::{AttrValue, ModData, ModItem};
use crate::util::os_string;
use indexmap::IndexMap;
use std::path::Path;

use super::items::{load_items, read_items_from_xml};

/// Official-tool parity ("Create mod tables"): diff modified full tables
/// against reference (base-game) rows; return only new/changed rows.
#[must_use]
pub fn diff_table_rows(modified: &[ModItem], reference: &[ModItem]) -> Vec<ModItem> {
    let fingerprint = |item: &ModItem| -> Vec<(&'static str, String)> {
        let mut attrs: Vec<(&'static str, String)> = item
            .attributes()
            .iter()
            .map(|a| (a.name, a.serialize()))
            .collect();
        attrs.sort();
        attrs
    };
    // Index references only; fingerprinting all ~73k base rows to
    // diff a handful of modified ones serialized every attribute.
    let reference_map: IndexMap<(&'static str, &str), &ModItem> = reference
        .iter()
        .map(|i| ((i.entry.class, i.id.as_str()), i))
        .collect();
    modified
        .iter()
        .filter(|item| {
            reference_map
                .get(&(item.entry.class, item.id.as_str()))
                .is_none_or(|reference| fingerprint(reference) != fingerprint(item))
        })
        .cloned()
        .collect()
}

/// Load modified full tables from a folder: loose XML anywhere below it
/// (official editor workflow) and/or `.pak` files in it.
#[must_use]
pub fn load_modified_tables(folder: &Path) -> Vec<ModItem> {
    let mut items = Vec::new();
    let mut files = Vec::new();
    crate::pak::collect_files(folder, &mut files);
    files.sort();
    let mut pak_dirs = std::collections::HashSet::new();
    for file in files {
        let ext = os_string(file.extension()).to_lowercase();
        match ext.as_str() {
            "xml" => {
                if let Ok(bytes) = std::fs::read(&file) {
                    let rel = file
                        .strip_prefix(folder)
                        .unwrap_or(&file)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let inner = if rel.to_lowercase().starts_with("libs/") {
                        rel
                    } else {
                        format!("Libs/Tables/{rel}")
                    };
                    read_items_from_xml(&bytes, &format!("Tables.pak:{inner}"), &mut items);
                }
            }
            "pak" => {
                if let Some(parent) = file.parent() {
                    if pak_dirs.insert(parent.to_path_buf()) {
                        items.extend(load_items(parent));
                    }
                }
            }
            _ => {}
        }
    }
    items
}

// ── Item checks ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Finding {
    /// `None` = mod-level finding (was an empty-string sentinel).
    pub item_id: Option<String>,
    pub issue: Issue,
}

#[must_use]
pub fn check_mod_items(mod_data: &ModData, game_dir: &str) -> Vec<Finding> {
    let catalog = ItemCatalog::load(Path::new(game_dir));
    let catalog = match &catalog {
        Ok(c) => Some(c),
        Err(e) => {
            return vec![Finding {
                item_id: None,
                issue: Issue {
                    severity: Severity::Warning,
                    check: Check::GameData,
                    message: e.to_string(),
                    attribute: None,
                },
            }];
        }
    };
    let mut findings = Vec::new();
    let mut checked: Vec<(&str, IndexMap<String, String>)> = Vec::new();
    for item in &mod_data.items {
        let tag = item.entry.xml_obj_name;
        if catalog.and_then(|c| c.schema(tag)).is_none() {
            continue;
        }
        let mut attrs: IndexMap<String, String> = item
            .attributes()
            .iter()
            .filter(|a| !matches!(a.value, AttrValue::XmlNode(_)))
            .map(|a| (a.name.to_owned(), a.serialize()))
            .collect();
        if !item.entry.id_key.contains('+') {
            attrs
                .entry(item.entry.id_key.to_owned())
                .or_insert_with(|| item.id.clone());
        }
        for issue in validate_item(tag, &attrs, catalog) {
            findings.push(Finding {
                item_id: Some(item.id.clone()),
                issue,
            });
        }
        checked.push((tag, attrs));
    }
    for issue in validate_mod(&checked) {
        findings.push(Finding {
            item_id: None,
            issue,
        });
    }
    findings
}
