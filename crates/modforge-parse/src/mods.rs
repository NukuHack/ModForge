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

// ── mod_order.txt parsing ─────────────────────────────────────────────────

/// Parsed `mod_order.txt`: the enabled mods in load
/// order plus named warnings. Semantics (researched
/// 2026-12-30; the game side is not documented by
/// Warhorse, so this is the conservative reading):
///
/// - One entry per line: a modid or a mod folder name.
/// - The file is a whitelist: mods not listed are
///   disabled, listed order is load order.
/// - `#` starts a comment, whole-line or inline.
/// - `;;` is also read as a comment marker, defensively:
///   a Nexus comment claims the game uses `;;`, not `#`,
///   which is unverified. Accepting it only affects how
///   ModForge *reads* a preset — a `;;` line the game
///   treated as an entry would name no mod either way —
///   and every file using it is warned about by name, so
///   the unverified syntax is never silently blessed.
///   ModForge still writes `#` comments only.
/// - Blank lines are ignored; duplicate entries keep the
///   first occurrence and warn by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModOrder {
    pub entries: Vec<String>,
    pub warnings: Vec<String>,
}

#[must_use]
pub fn parse_mod_order(text: &str) -> ModOrder {
    let mut out = ModOrder::default();
    let mut saw_semicolon_comments = false;
    for (index, line) in text.lines().enumerate() {
        let line = if index == 0 {
            line.trim_start_matches('\u{feff}')
        } else {
            line
        };
        // Earliest comment marker wins; an entry cannot
        // contain either marker.
        let hash = line.find('#');
        let semis = line.find(";;");
        let cut = match (hash, semis) {
            (Some(h), Some(s)) => Some(h.min(s)),
            (Some(h), None) => Some(h),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        };
        if semis.is_some() && cut == semis {
            saw_semicolon_comments = true;
        }
        let entry = line[..cut.unwrap_or(line.len())].trim();
        if entry.is_empty() {
            continue;
        }
        if out.entries.iter().any(|e| e.eq_ignore_ascii_case(entry)) {
            out.warnings.push(format!(
                "duplicate mod_order.txt entry \"{entry}\" (line {}) ignored; first occurrence wins",
                index + 1
            ));
            continue;
        }
        out.entries.push(entry.to_owned());
    }
    if saw_semicolon_comments {
        out.warnings.push(
            "mod_order.txt uses ;; comments, which are not verified game syntax; \
             ModForge read them as comments for this preset (it writes # comments)"
                .to_owned(),
        );
    }
    out
}

#[cfg(test)]
mod tests;
