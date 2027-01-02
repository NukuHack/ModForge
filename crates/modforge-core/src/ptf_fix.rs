//! PTF fix offer: the two validation findings with a safe
//! mechanical fix — a 0-byte vanilla-named `.tbl` (crashes
//! KCD2 1.5.6 startup; dropping it is the fix) and dummy
//! table rows with an empty `id` (cleaning them is the
//! fix). Plan first, exact entries shown, apply only on
//! explicit request: nothing here rewrites silently.
//! Originals are copied to a backup dir before any change,
//! every action re-checks its precondition at apply time
//! (a file that changed since the plan is skipped, with
//! the reason reported), and pak rewrites go through the
//! atomic verified `write_pak` (duplicate-entry paks error
//! there and are skipped whole, never half-rewritten).
//! Binary `.tbl`s are real data and never touched.

use crate::error::{Error, Result};
use crate::validate::{FindingKind, Origin};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtfFixAction {
    /// Delete a loose 0-byte vanilla-named `.tbl`.
    DropLooseTbl { rel: String },
    /// Remove a 0-byte vanilla-named `.tbl` entry from a pak.
    DropPakTbl { pak: String, inner: String },
    /// Remove empty-`id` rows from a loose table XML
    /// (rewritten in the canonical table layout).
    CleanDummyRowsLoose { rel: String, rows: usize },
    /// Same, for a table XML entry inside a pak.
    CleanDummyRowsPak {
        pak: String,
        inner: String,
        rows: usize,
    },
}

impl PtfFixAction {
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::DropLooseTbl { rel } => {
                format!("drop loose 0-byte vanilla .tbl {rel}")
            }
            Self::DropPakTbl { pak, inner } => {
                format!("drop 0-byte vanilla .tbl {inner} from {pak} (pak re-packed)")
            }
            Self::CleanDummyRowsLoose { rel, rows } => {
                format!("remove {rows} empty-id dummy row(s) from {rel} (XML rewritten)")
            }
            Self::CleanDummyRowsPak { pak, inner, rows } => {
                format!("remove {rows} empty-id dummy row(s) from {inner} in {pak} (pak re-packed)")
            }
        }
    }

    fn pak(&self) -> Option<&str> {
        match self {
            Self::DropPakTbl { pak, .. } | Self::CleanDummyRowsPak { pak, .. } => Some(pak),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct PtfFixOutcome {
    pub applied: Vec<String>,
    /// Action + why it did not happen; never silent.
    pub skipped: Vec<String>,
}

/// The exact fixable entries in a mod folder, in validation
/// order. Empty when nothing fixable was found.
pub fn plan_ptf_fix(mod_dir: &Path) -> Result<Vec<PtfFixAction>> {
    let report = crate::validate::validate_mod_folder(mod_dir)?;
    let mut actions = Vec::new();
    for finding in &report.findings {
        let rows = finding
            .detail
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(0);
        let action = match (&finding.kind, &finding.origin) {
            (FindingKind::EmptyVanillaTbl, Origin::Loose) => PtfFixAction::DropLooseTbl {
                rel: finding.path.clone(),
            },
            (FindingKind::EmptyVanillaTbl, Origin::Pak(pak)) => PtfFixAction::DropPakTbl {
                pak: pak.clone(),
                inner: finding.path.clone(),
            },
            (FindingKind::DummyEmptyIdRow, Origin::Loose) => PtfFixAction::CleanDummyRowsLoose {
                rel: finding.path.clone(),
                rows,
            },
            (FindingKind::DummyEmptyIdRow, Origin::Pak(pak)) => PtfFixAction::CleanDummyRowsPak {
                pak: pak.clone(),
                inner: finding.path.clone(),
                rows,
            },
            _ => continue,
        };
        if !actions.contains(&action) {
            actions.push(action);
        }
    }
    Ok(actions)
}

/// Unique backup dir for one fix run:
/// `<config>/Backups/ptf-fix/<folder>`, suffixed rather
/// than merged into an earlier backup. Shared by the CLI
/// and the GUI fix offer.
#[must_use]
pub fn backup_dir_for(config_dir: &Path, folder: &Path) -> PathBuf {
    backup_dir_for_kind(config_dir, folder, "ptf-fix")
}

/// [`backup_dir_for`] for another operation kind
/// (`ptf-convert`): same uniqueness rule, own subtree.
#[must_use]
pub fn backup_dir_for_kind(config_dir: &Path, folder: &Path, kind: &str) -> PathBuf {
    let base = config_dir
        .join("Backups")
        .join(kind)
        .join(folder.file_name().unwrap_or_default());
    let mut backup_dir = base.clone();
    let mut n = 2;
    while backup_dir.exists() {
        backup_dir = base.with_file_name(format!(
            "{}-{n}",
            base.file_name().unwrap_or_default().to_string_lossy()
        ));
        n += 1;
    }
    backup_dir
}

/// Apply a plan. `backup_dir` receives a copy of every
/// touched file/pak (same relative path) before it changes;
/// a failed backup skips that action. Actions whose
/// precondition no longer holds are skipped with a reason.
pub fn apply_ptf_fix(
    mod_dir: &Path,
    actions: &[PtfFixAction],
    backup_dir: &Path,
) -> Result<PtfFixOutcome> {
    if !mod_dir.is_dir() {
        return Err(Error::msg(format!(
            "mod folder not found: {}",
            mod_dir.display()
        )));
    }
    let mut outcome = PtfFixOutcome::default();
    // Loose actions individually; pak actions grouped so each
    // pak is re-packed once.
    let mut pak_groups: BTreeMap<&str, Vec<&PtfFixAction>> = BTreeMap::new();
    for action in actions {
        match action.pak() {
            Some(pak) => pak_groups.entry(pak).or_default().push(action),
            None => apply_loose(mod_dir, action, backup_dir, &mut outcome),
        }
    }
    for (pak, group) in pak_groups {
        apply_pak(mod_dir, pak, &group, backup_dir, &mut outcome);
    }
    Ok(outcome)
}

/// `rel` (slash form) resolved inside `mod_dir`, refusing
/// anything that escapes it.
fn inside(mod_dir: &Path, rel: &str) -> Option<PathBuf> {
    let path = Path::new(rel);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return None;
    }
    Some(mod_dir.join(path))
}

fn backup(mod_dir: &Path, rel: &str, backup_dir: &Path) -> std::result::Result<(), String> {
    let src = inside(mod_dir, rel).ok_or_else(|| format!("unsafe path {rel}"))?;
    let dest = inside(backup_dir, rel).ok_or_else(|| format!("unsafe path {rel}"))?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("backup dir: {e}"))?;
    }
    std::fs::copy(&src, &dest).map_err(|e| format!("backup of {rel}: {e}"))?;
    Ok(())
}

fn skip(outcome: &mut PtfFixOutcome, action: &PtfFixAction, why: &str) {
    outcome
        .skipped
        .push(format!("{} — skipped: {why}", action.describe()));
}

fn apply_loose(
    mod_dir: &Path,
    action: &PtfFixAction,
    backup_dir: &Path,
    outcome: &mut PtfFixOutcome,
) {
    let (PtfFixAction::DropLooseTbl { rel } | PtfFixAction::CleanDummyRowsLoose { rel, .. }) =
        action
    else {
        return;
    };
    let Some(path) = inside(mod_dir, rel) else {
        skip(outcome, action, "path escapes the mod folder");
        return;
    };
    if let Err(why) = backup(mod_dir, rel, backup_dir) {
        skip(outcome, action, &why);
        return;
    }
    let result = match action {
        PtfFixAction::DropLooseTbl { .. } => match std::fs::metadata(&path) {
            Ok(meta) if meta.len() == 0 => std::fs::remove_file(&path).map_err(|e| e.to_string()),
            Ok(_) => Err("file is no longer 0 bytes".to_owned()),
            Err(e) => Err(e.to_string()),
        },
        PtfFixAction::CleanDummyRowsLoose { .. } => std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                clean_dummy_rows(&bytes).ok_or_else(|| "no empty-id dummy rows anymore".to_owned())
            })
            .and_then(|cleaned| {
                crate::util::write_atomic(&path, &cleaned).map_err(|e| e.to_string())
            }),
        _ => Err("not a loose action".to_owned()),
    };
    match result {
        Ok(()) => outcome.applied.push(action.describe()),
        Err(why) => skip(outcome, action, &why),
    }
}

fn apply_pak(
    mod_dir: &Path,
    pak: &str,
    group: &[&PtfFixAction],
    backup_dir: &Path,
    outcome: &mut PtfFixOutcome,
) {
    let Some(pak_path) = inside(mod_dir, pak) else {
        for action in group {
            skip(outcome, action, "path escapes the mod folder");
        }
        return;
    };
    if let Err(why) = backup(mod_dir, pak, backup_dir) {
        for action in group {
            skip(outcome, action, &why);
        }
        return;
    }
    let entries = match crate::pak::read_entries(&pak_path) {
        Ok(entries) => entries,
        Err(e) => {
            for action in group {
                skip(outcome, action, &e.to_string());
            }
            return;
        }
    };
    let mut kept: Vec<(String, Vec<u8>)> = entries
        .into_iter()
        .map(|entry| (entry.name, entry.data))
        .collect();
    let mut done: Vec<&PtfFixAction> = Vec::new();
    for action in group {
        match action {
            PtfFixAction::DropPakTbl { inner, .. } => {
                let before = kept.len();
                kept.retain(|(name, data)| !(name.eq_ignore_ascii_case(inner) && data.is_empty()));
                if kept.len() == before {
                    skip(outcome, action, "entry gone or no longer 0 bytes");
                } else {
                    done.push(action);
                }
            }
            PtfFixAction::CleanDummyRowsPak { inner, .. } => {
                let mut cleaned_any = false;
                for (name, data) in &mut kept {
                    if name.eq_ignore_ascii_case(inner)
                        && let Some(cleaned) = clean_dummy_rows(data)
                    {
                        *data = cleaned;
                        cleaned_any = true;
                    }
                }
                if cleaned_any {
                    done.push(action);
                } else {
                    skip(outcome, action, "no empty-id dummy rows anymore");
                }
            }
            _ => {}
        }
    }
    if done.is_empty() {
        return;
    }
    match crate::pak::write_pak(&pak_path, &kept) {
        Ok(()) => outcome
            .applied
            .extend(done.iter().map(|action| action.describe())),
        Err(e) => {
            for action in done {
                skip(outcome, action, &format!("pak re-pack failed: {e}"));
            }
        }
    }
}

/// Table XML bytes with empty-`id` rows removed, in the
/// canonical layout; `None` when nothing was removed (or
/// the XML no longer parses — never rewrite blind).
fn clean_dummy_rows(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut root = crate::xml::parse(bytes)?;
    fn retain(node: &mut crate::xml::XmlNode) -> usize {
        let before = node.children.len();
        node.children.retain(|child| {
            !child
                .attrs
                .iter()
                .any(|(n, v)| n.eq_ignore_ascii_case("id") && v.trim().is_empty())
        });
        let mut removed = before - node.children.len();
        for child in &mut node.children {
            removed += retain(child);
        }
        removed
    }
    // Rows live below the root, matching the detector.
    let mut removed = 0;
    for child in &mut root.children {
        removed += retain(child);
    }
    // The detector also counts direct children of the root.
    let before = root.children.len();
    root.children.retain(|child| {
        !child
            .attrs
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("id") && v.trim().is_empty())
    });
    removed += before - root.children.len();
    if removed == 0 {
        return None;
    }
    Some(crate::util::normalize_xml(&crate::util::to_us_ascii(&root.render(0))).into_bytes())
}

#[cfg(test)]
mod tests;
