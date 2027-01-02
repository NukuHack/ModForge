//! Replace/import a texture in place: encode first, plan
//! every write/overwrite/removal/backup by exact path, and
//! only then touch disk. The Browser Textures confirm modal
//! renders [`ReplacePlan::describe`]; cancelling drops the
//! encoded bytes and changes nothing.
//!
//! Safety rules (never silent loss):
//! * existing set members at the destination that the new
//!   set does not rewrite are named removals (stale parts),
//!   never quietly left to shadow the new chain;
//! * every overwritten/removed file is copied to the backup
//!   dir first — a failed backup aborts before any write;
//! * case-variant existing members (`X.DDS.1` for `x.dds`)
//!   are rewritten at their existing path, so a
//!   case-sensitive filesystem never grows a duplicate set;
//! * symlink/directory targets refuse the whole plan.

use crate::image::FormatProfile;
use crate::tex::convert::{encode_import, Options};
use crate::tex::kcd::suffixed;
use crate::tex::set::part_kind;
use crate::tex::{Result, TexError};
use crate::util::same_path;
use std::path::{Path, PathBuf};

/// Output shape for a replace: match the existing set
/// (split when it ships mip parts, combined when it is one
/// `.dds`), or force either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SetShape {
    #[default]
    MatchExisting,
    Split,
    Combined,
}

impl SetShape {
    /// Resolve to "write split parts" given whether the
    /// existing set ships colour mip parts.
    #[must_use]
    pub const fn is_split(self, existing_split: bool) -> bool {
        match self {
            SetShape::MatchExisting => existing_split,
            SetShape::Split => true,
            SetShape::Combined => false,
        }
    }
}

/// A fully encoded replace, ready to confirm and apply.
pub struct ReplacePlan {
    pub input: PathBuf,
    /// Destination main file (`…/x.dds`).
    pub dest_base: PathBuf,
    pub width: u32,
    pub height: u32,
    pub profile: FormatProfile,
    pub profile_manual: bool,
    pub target_label: &'static str,
    pub split: bool,
    /// `(path, bytes)` to write, main first.
    pub writes: Vec<(PathBuf, Vec<u8>)>,
    /// Existing files the writes overwrite (subset of writes).
    pub overwrites: Vec<PathBuf>,
    /// Existing stale files to remove after the writes.
    pub removals: Vec<PathBuf>,
    /// Where overwritten/removed originals are copied first.
    pub backup_dir: PathBuf,
    pub warnings: Vec<String>,
}

impl std::fmt::Debug for ReplacePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplacePlan")
            .field("input", &self.input)
            .field("dest_base", &self.dest_base)
            .field("writes", &self.writes.len())
            .field("removals", &self.removals)
            .finish_non_exhaustive()
    }
}

/// Outcome of [`apply_replace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceOutcome {
    pub written: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    /// Actual backup dir used (`None` when nothing existed
    /// to back up); may be a suffixed sibling of the planned
    /// dir if that was taken between plan and apply.
    pub backup_dir: Option<PathBuf>,
}

/// Existing set members beside `dest_base`: files in its
/// folder whose name is the same set base (case-insensitive)
/// plus a part suffix. Sorted for deterministic reports.
fn existing_members(dest_base: &Path) -> Vec<PathBuf> {
    let Some(parent) = dest_base.parent() else {
        return Vec::new();
    };
    let Some(base_name) = dest_base
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .is_some_and(|name| {
                    part_kind(&name).is_some_and(|(base, _)| base.eq_ignore_ascii_case(&base_name))
                })
        })
        .collect();
    out.sort();
    out
}

/// Inputs to [`plan_replace`].
#[derive(Debug, Clone)]
pub struct ReplaceRequest {
    pub input: PathBuf,
    /// Destination main file (`…/x.dds`).
    pub dest_base: PathBuf,
    /// Current set ships colour mip parts (shape matching).
    pub existing_split: bool,
    pub shape: SetShape,
    /// Manual profile override (`None` = destination suffix).
    pub profile: Option<FormatProfile>,
    pub separate_gloss: bool,
    pub backup_dir: PathBuf,
    /// Further existing files the replace supersedes (e.g.
    /// the `.tif` a DDS set replaces).
    pub extra_removals: Vec<PathBuf>,
}

/// Encode the request's input and plan its replace.
/// Nothing is written here.
pub fn plan_replace(request: &ReplaceRequest) -> Result<ReplacePlan> {
    let ReplaceRequest {
        input,
        dest_base,
        existing_split,
        shape,
        profile,
        separate_gloss,
        backup_dir,
        extra_removals,
    } = request;
    let (input, dest_base) = (input.as_path(), dest_base.as_path());
    let (existing_split, shape, profile, separate_gloss) =
        (*existing_split, *shape, *profile, *separate_gloss);
    let dest_name = dest_base
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if part_kind(&dest_name).is_none_or(|(_, kind)| kind != crate::tex::set::PartKind::Main) {
        return Err(TexError::msg(format!(
            "replace destination {dest_name} is not a main .dds file"
        )));
    }
    if same_path(dest_base, input) {
        return Err(TexError::msg(
            "input image is the destination texture; refusing to overwrite it",
        ));
    }
    let split = shape.is_split(existing_split);
    let opts = Options {
        save_raw_dds: !split,
        separate_gloss,
        profile,
        ..Default::default()
    };
    let encoded = encode_import(input, &opts, &dest_name)?;

    let existing = existing_members(dest_base);
    // Existing path per suffix (case-insensitive), so a
    // case-variant member is rewritten in place.
    let existing_for = |suffix: &str| -> Option<PathBuf> {
        existing
            .iter()
            .find(|path| {
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .is_some_and(|name| {
                        part_kind(&name)
                            .is_some_and(|(_, kind)| kind.suffix().eq_ignore_ascii_case(suffix))
                    })
            })
            .cloned()
    };
    let mut writes: Vec<(PathBuf, Vec<u8>)> = Vec::with_capacity(encoded.files.len());
    for (suffix, bytes) in encoded.files {
        let path = existing_for(&suffix).unwrap_or_else(|| suffixed(dest_base, &suffix));
        if same_path(&path, input) {
            return Err(TexError::msg(
                "input image is one of the destination files; refusing to overwrite it",
            ));
        }
        writes.push((path, bytes));
    }
    let is_write = |path: &Path| writes.iter().any(|(w, _)| same_path(w, path));
    let overwrites: Vec<PathBuf> = writes
        .iter()
        .map(|(path, _)| path.clone())
        .filter(|path| path.symlink_metadata().is_ok())
        .collect();
    let mut removals: Vec<PathBuf> = existing
        .into_iter()
        .chain(extra_removals.iter().cloned())
        .filter(|path| path.symlink_metadata().is_ok() && !is_write(path))
        .collect();
    removals.sort();
    removals.dedup();
    // Refuse symlink/directory targets up front: writing or
    // removing through them is never what replace means.
    for path in overwrites.iter().chain(&removals) {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(TexError::msg(format!(
                "{} is a {}; refusing to replace through it",
                path.display(),
                if meta.file_type().is_symlink() {
                    "symlink"
                } else {
                    "directory"
                }
            )));
        }
    }
    Ok(ReplacePlan {
        input: input.to_path_buf(),
        dest_base: dest_base.to_path_buf(),
        width: encoded.width,
        height: encoded.height,
        profile: encoded.profile,
        profile_manual: encoded.profile_manual,
        target_label: encoded.target_label,
        split,
        writes,
        overwrites,
        removals,
        backup_dir: backup_dir.clone(),
        warnings: encoded.warnings,
    })
}

impl ReplacePlan {
    /// Confirm-modal body: exact files, no summaries that
    /// hide a path. Sizes are the new bytes for writes.
    #[must_use]
    pub fn describe(&self) -> String {
        use std::fmt::Write as _;
        let mut out = format!(
            "Replace {} with {} ({}×{}, {} profile{}, {}, {}).\n\nWrite:\n",
            self.dest_base.display(),
            self.input.display(),
            self.width,
            self.height,
            self.profile.display_name(),
            if self.profile_manual {
                ", manual"
            } else {
                ", by suffix"
            },
            self.target_label,
            if self.split {
                "split set"
            } else {
                "combined DDS"
            },
        );
        for (path, bytes) in &self.writes {
            let _ = writeln!(
                out,
                "  {} ({}{})",
                path.display(),
                crate::util::human_bytes(bytes.len() as u64),
                if self.overwrites.iter().any(|o| same_path(o, path)) {
                    ", overwrite"
                } else {
                    ", new"
                }
            );
        }
        if !self.removals.is_empty() {
            out.push_str("\nRemove stale file(s) the new set does not rewrite:\n");
            for path in &self.removals {
                let _ = writeln!(out, "  {}", path.display());
            }
        }
        if self.overwrites.is_empty() && self.removals.is_empty() {
            out.push_str("\nNothing existing is overwritten or removed.\n");
        } else {
            let _ = write!(
                out,
                "\nOriginals are backed up to {} first.",
                self.backup_dir.display()
            );
        }
        for warning in &self.warnings {
            let _ = write!(out, "\n⚠ {warning}");
        }
        out
    }
}

/// Unique sibling of `dir` when it already exists (a backup
/// dir is never merged into an earlier one).
fn unique_dir(dir: &Path) -> PathBuf {
    if !dir.exists() {
        return dir.to_path_buf();
    }
    let mut n = 2;
    loop {
        let candidate = dir.with_file_name(format!(
            "{}-{n}",
            dir.file_name().unwrap_or_default().to_string_lossy()
        ));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Apply a confirmed plan: back up, write (each atomic),
/// then remove stale files. A backup failure aborts before
/// any write; a removal failure is reported with the writes
/// already in place and the backup location named.
pub fn apply_replace(plan: &ReplacePlan) -> Result<ReplaceOutcome> {
    // Re-check targets: the folder may have changed behind
    // the confirm modal.
    for path in plan.overwrites.iter().chain(&plan.removals) {
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && (meta.file_type().is_symlink() || !meta.is_file())
        {
            return Err(TexError::msg(format!(
                "{} changed since the plan was made; nothing was written",
                path.display()
            )));
        }
    }
    let to_backup: Vec<&PathBuf> = plan
        .overwrites
        .iter()
        .chain(&plan.removals)
        .filter(|path| path.is_file())
        .collect();
    let backup_dir = if to_backup.is_empty() {
        None
    } else {
        let dir = unique_dir(&plan.backup_dir);
        std::fs::create_dir_all(&dir)?;
        for path in &to_backup {
            let name = path.file_name().unwrap_or_default();
            std::fs::copy(path, dir.join(name)).map_err(|e| {
                TexError::msg(format!(
                    "backup of {} failed ({e}); nothing was written",
                    path.display()
                ))
            })?;
        }
        Some(dir)
    };
    if let Some(parent) = plan.dest_base.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut written = Vec::with_capacity(plan.writes.len());
    for (path, bytes) in &plan.writes {
        crate::util::write_atomic(path, bytes)
            .map_err(|e| TexError::msg(format!("write {}: {e}", path.display())))?;
        written.push(path.clone());
    }
    let mut removed = Vec::new();
    for path in &plan.removals {
        match std::fs::remove_file(path) {
            Ok(()) => removed.push(path.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(TexError::msg(format!(
                    "new texture written, but stale {} could not be removed ({e}); \
                     remove it manually or it may shadow the new set{}",
                    path.display(),
                    backup_dir.as_ref().map_or_else(String::new, |dir| {
                        format!("; originals are in {}", dir.display())
                    })
                )));
            }
        }
    }
    Ok(ReplaceOutcome {
        written,
        removed,
        backup_dir,
    })
}

#[cfg(test)]
mod tests;
