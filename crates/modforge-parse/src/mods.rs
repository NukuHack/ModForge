//! Mod identity and `mod_order.txt` format rules: what a valid
//! modid looks like (digits warn, never block) and appending an
//! installed mod to the load-order file. Folder/loadout/trash
//! logic stays in `modforge-core::mods`, which re-exports these
//! so existing `mods::` call sites are unchanged. Archive
//! install (in this crate) needs both, which is why they live
//! on the format side of the boundary.

use crate::error::Result;
use std::path::Path;

/// Shape of a modid, as ModForge treats it. Preferred is
/// lowercase letters + underscore. Digits are allowed —
/// shipped mods use them (`zfast_forward_r3`) and the game
/// loads those fine; refusing made such a mod unexportable
/// here — but they warn everywhere (editor, export checks,
/// `--validate`), like a broad supports version: kept
/// verbatim, never blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModIdShape {
    /// `^[a-z][a-z_]{0,63}$` — the preferred rule.
    Preferred,
    /// Valid shape, but carries a digit: warn, never block.
    Digits,
    /// Outside `^[a-z][a-z0-9_]{0,63}$` entirely.
    Invalid,
}

#[must_use]
pub fn classify_mod_id(id: &str) -> ModIdShape {
    let valid = id.len() <= 64
        && id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !valid {
        ModIdShape::Invalid
    } else if id.chars().any(|c| c.is_ascii_digit()) {
        ModIdShape::Digits
    } else {
        ModIdShape::Preferred
    }
}

/// Allowed at all (preferred or digits); digits only warn.
#[must_use]
pub fn mod_id_valid(id: &str) -> bool {
    classify_mod_id(id) != ModIdShape::Invalid
}

/// Append a freshly installed mod to `mod_order.txt` when the file exists
/// (otherwise the game loads alphabetically and needs no entry).
pub fn enable_in_mod_order(mods_dir: &Path, id: &str) -> Result<()> {
    let target = mods_dir.join("mod_order.txt");
    if !target.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(&target)?;
    if existing.lines().any(|l| l.trim() == id) {
        return Ok(());
    }
    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(id);
    content.push('\n');
    crate::util::write_atomic(&target, content.as_bytes())
}
