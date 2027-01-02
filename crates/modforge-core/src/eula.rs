//! `modding_eula.txt` copy-if-found for new mods.
//!
//! Research (2026-12-30): the official Modding Tools'
//! Mod Generator copies a bundled `modding_eula.txt`
//! into each generated mod and calls it required, but
//! Warhorse's published manual-install requirements list
//! only `mod.manifest`, and no official page found states
//! mods must ship the file. The requirement is therefore
//! unproven: ModForge copies the file verbatim when a
//! source exists in the game/tools install (never
//! fabricates EULA text), names the source, and warns by
//! name when none is found. Existing mods are untouched.

use crate::error::{Error, Result};
use std::path::{Path, PathBuf};

pub const EULA_FILE: &str = "modding_eula.txt";

/// Bounded search for a `modding_eula.txt` source:
/// game root, `Tools/` under the game dir (depth <= 3),
/// sibling folders of the game dir with "modding" in the
/// name (Steam `common/` layout, depth <= 3), and
/// `<config>/tools`. First match in that order wins;
/// symlinks are not followed.
#[must_use]
pub fn find_modding_eula(game_dir: &Path, config_dir: &Path) -> Option<PathBuf> {
    let direct = game_dir.join(EULA_FILE);
    if is_plain_file(&direct) {
        return Some(direct);
    }
    if let Some(found) = search_depth(&game_dir.join("Tools"), 3) {
        return Some(found);
    }
    if let Some(parent) = game_dir.parent()
        && let Ok(entries) = std::fs::read_dir(parent)
    {
        let mut siblings: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p != game_dir
                    && p.file_name().is_some_and(|n| {
                        n.to_string_lossy().to_ascii_lowercase().contains("modding")
                    })
            })
            .collect();
        siblings.sort();
        for sibling in siblings {
            if let Some(found) = search_depth(&sibling, 3) {
                return Some(found);
            }
        }
    }
    search_depth(&config_dir.join("tools"), 3)
}

fn is_plain_file(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
}

fn search_depth(dir: &Path, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    let direct = dir.join(EULA_FILE);
    if is_plain_file(&direct) {
        return Some(direct);
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.symlink_metadata()
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        })
        .collect();
    children.sort();
    children
        .iter()
        .find_map(|child| search_depth(child, depth - 1))
}

/// What a copy attempt did.
#[derive(Debug, PartialEq, Eq)]
pub enum EulaCopy {
    Copied {
        source: PathBuf,
        dest: PathBuf,
    },
    AlreadyIdentical {
        dest: PathBuf,
    },
    /// No source found in the searched locations.
    SourceMissing,
}

/// Copy `modding_eula.txt` into `mod_folder` from the
/// first found source. Refuses to overwrite a differing
/// existing file (named error); identical is a no-op.
pub fn copy_eula_to_mod(mod_folder: &Path, game_dir: &Path, config_dir: &Path) -> Result<EulaCopy> {
    let Some(source) = find_modding_eula(game_dir, config_dir) else {
        return Ok(EulaCopy::SourceMissing);
    };
    let dest = mod_folder.join(EULA_FILE);
    let bytes = std::fs::read(&source)?;
    if dest.exists() {
        if std::fs::read(&dest).is_ok_and(|existing| existing == bytes) {
            return Ok(EulaCopy::AlreadyIdentical { dest });
        }
        return Err(Error::msg(format!(
            "refusing to overwrite differing {} with {}",
            dest.display(),
            source.display()
        )));
    }
    std::fs::create_dir_all(mod_folder)?;
    std::fs::write(&dest, &bytes)?;
    Ok(EulaCopy::Copied { source, dest })
}

#[cfg(test)]
mod tests;
