use crate::catalog::{validate_item, validate_mod, Check, Issue, ItemCatalog, Severity};
use crate::model::{AttrValue, ModData, ModItem};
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
        let ext = file.extension();
        match ext {
            Some(e) if e.eq_ignore_ascii_case("xml") => {
                if let Ok(bytes) = std::fs::read(&file) {
                    let rel = file
                        .strip_prefix(folder)
                        .unwrap_or(&file)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let inner = if crate::util::starts_with_ignore_case(&rel, "libs/") {
                        rel
                    } else {
                        format!("Libs/Tables/{rel}")
                    };
                    read_items_from_xml(&bytes, &format!("Tables.pak:{inner}"), &mut items);
                }
            }
            Some(e) if e.eq_ignore_ascii_case("pak") => {
                if let Some(parent) = file.parent()
                    && pak_dirs.insert(parent.to_path_buf())
                {
                    items.extend(load_items(parent));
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
    /// `None` = mod-level finding.
    pub item_id: Option<String>,
    pub issue: Issue,
}

#[must_use]
pub fn check_mod_items(mod_data: &ModData, game_dir: &str) -> Vec<Finding> {
    let catalog = ItemCatalog::load(Path::new(game_dir));
    let mut findings = Vec::new();
    // A supports wildcard covering future minor versions
    // (1.*, *) claims the mod works on game versions it was
    // never tested on; that is how the anyperk repackage
    // enabled a crasher on 1.5.6. Warn before export.
    // Digits in the modid: allowed (shipped mods use them,
    // the game loads them), but outside the preferred
    // letters-and-underscore rule — warn, never block.
    if crate::mods::classify_mod_id(&mod_data.id) == crate::mods::ModIdShape::Digits {
        findings.push(Finding {
            item_id: None,
            issue: Issue {
                severity: Severity::Warning,
                check: Check::Manifest,
                message: format!(
                    "modid '{}' contains digits; lowercase letters and underscore are preferred (warning only, export is not blocked)",
                    mod_data.id
                ),
                attribute: None,
            },
        });
    }
    for version in &mod_data.supports_game_versions {
        let v = version.trim();
        if crate::mods::classify_supports_version(v) == crate::mods::SupportsVersion::Broad {
            findings.push(Finding {
                item_id: None,
                issue: Issue {
                    severity: Severity::Warning,
                    check: Check::Manifest,
                    message: format!(
                        "supports '{v}' claims every future game version and might cause issues on untested ones; pin it to the version this mod was made for (e.g. 1.5.*) unless it was tested on newer (warning only, export is not blocked)"
                    ),
                    attribute: None,
                },
            });
        }
    }
    // Structural checks beyond Libs/Tables schema validation:
    // they need no game data, so they run even when the catalog
    // cannot load. Warnings first (domain forgiveness: made-up
    // names are allowed), errors only for unexportable rows.
    {
        let mut seen: std::collections::HashSet<(&str, &str)> = std::collections::HashSet::new();
        for item in &mod_data.items {
            if item.id.trim().is_empty() {
                findings.push(Finding {
                    item_id: Some(item.id.clone()),
                    issue: Issue {
                        severity: Severity::Error,
                        check: Check::Required,
                        message: format!("{} row has an empty id", item.entry.class),
                        attribute: None,
                    },
                });
            } else if !seen.insert((item.entry.class, item.id.as_str())) {
                findings.push(Finding {
                    item_id: Some(item.id.clone()),
                    issue: Issue {
                        severity: Severity::Warning,
                        check: Check::Duplicate,
                        message: format!(
                            "duplicate {} row id '{}' in this mod",
                            item.entry.class, item.id
                        ),
                        attribute: None,
                    },
                });
            }
            if let Some(storm) = item.storm() {
                for rule in &storm.rules {
                    if rule.selectors.is_empty() || rule.operations.is_empty() {
                        findings.push(Finding {
                            item_id: Some(item.id.clone()),
                            issue: Issue {
                                severity: Severity::Warning,
                                check: Check::Required,
                                message: format!(
                                    "STORM rule '{}' needs at least one selector and one operation",
                                    rule.name().unwrap_or("(unnamed)")
                                ),
                                attribute: None,
                            },
                        });
                    }
                }
            }
        }
        for icon in mod_data.icons() {
            if icon.data.is_empty() {
                findings.push(Finding {
                    item_id: None,
                    issue: Issue {
                        severity: Severity::Warning,
                        check: Check::Required,
                        message: format!("icon {} has no image data", icon.path),
                        attribute: None,
                    },
                });
            }
        }
    }
    let catalog = match &catalog {
        Ok(c) => Some(c),
        Err(e) => {
            findings.push(Finding {
                item_id: None,
                issue: Issue {
                    severity: Severity::Warning,
                    check: Check::GameData,
                    message: e.to_string(),
                    attribute: None,
                },
            });
            return findings;
        }
    };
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

#[cfg(test)]
mod tests;
