//! HotPak feeding — detect-and-point only.
//!
//! [KCD2Tools HotPak](https://github.com/tkhquang/KCD2Tools/tree/main/HotPak)
//! is an upstream dev tool (its README: "Dev tool, still in
//! development… Do not use it in normal play") that watches
//! the paks listed in `Paks=` in `KCD2_HotPak.ini` beside
//! `KCD2_HotPak.asi`, copies a rebuilt pak aside and mounts
//! it over the installed one in the running game. Runtime
//! mounting is engine-level and stays HotPak's, never
//! ported; ModForge's side is only feeding it: detect the
//! install, show what `Paks=` currently says, point it at
//! an exported pak (confirm + backup in the caller), and
//! surface the tail of `KCD2_HotPak.log` beside the ASI as
//! the reload status — the log's wording is upstream's, so
//! it is shown verbatim, never parsed into a verdict.
//!
//! What the README does *not* prove: the list separator
//! inside `Paks=` (comma? semicolon? one per line?) and any
//! section header. So pointing replaces the whole `Paks=`
//! value with the single pak path — valid under any list
//! reading — and never appends with a guessed separator.
//! The replaced value is returned so the caller can name
//! what was there before confirming. Everything else in
//! the INI (comments, other keys, line endings) is kept.

use crate::error::{Error, Result};
use std::path::{Path, PathBuf};

pub const HOTPAK_ASI: &str = "KCD2_HotPak.asi";
pub const HOTPAK_INI: &str = "KCD2_HotPak.ini";
pub const HOTPAK_LOG: &str = "KCD2_HotPak.log";
pub const HOTPAK_URL: &str = "https://github.com/tkhquang/KCD2Tools/tree/main/HotPak";

/// One detected HotPak install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotPakInstall {
    /// The `.asi` (or `.asi.disabled`) found.
    pub asi: PathBuf,
    /// Renamed off: the loader will not load it.
    pub disabled: bool,
    /// `KCD2_HotPak.ini` beside the ASI, when present.
    pub ini: Option<PathBuf>,
    /// Current raw `Paks=` value, when an INI with the key
    /// was readable. Opaque: separator unproven upstream.
    pub paks_value: Option<String>,
    /// `KCD2_HotPak.log` beside the ASI, when present.
    pub log: Option<PathBuf>,
}

impl HotPakInstall {
    /// Where the INI belongs (beside the ASI), present or not.
    #[must_use]
    pub fn ini_path(&self) -> PathBuf {
        self.asi.with_file_name(HOTPAK_INI)
    }
}

/// Detect HotPak in a game folder: game root, `Bin/<build>/`
/// and their `plugins/`/`scripts/` subfolders (the ASI
/// loader locations `native_mod` scans). Case-insensitive
/// file name; `.asi.disabled` counts as installed-but-off.
/// Sorted by path, duplicates removed. Never follows
/// symlinked directories.
#[must_use]
pub fn detect_hotpak(game_dir: &Path) -> Vec<HotPakInstall> {
    let mut dirs = vec![game_dir.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(game_dir.join("Bin")) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(entry.path());
            }
        }
    }
    let mut found: Vec<HotPakInstall> = Vec::new();
    for dir in &dirs {
        for sub in ["", "plugins", "scripts"] {
            let folder = if sub.is_empty() {
                dir.clone()
            } else {
                dir.join(sub)
            };
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let disabled = name.eq_ignore_ascii_case(&format!("{HOTPAK_ASI}.disabled"));
                if !disabled && !name.eq_ignore_ascii_case(HOTPAK_ASI) {
                    continue;
                }
                if !entry.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let asi = entry.path();
                if found.iter().any(|f| f.asi == asi) {
                    continue;
                }
                let ini = asi.with_file_name(HOTPAK_INI);
                let ini = ini.is_file().then_some(ini);
                let paks_value = ini
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .and_then(|text| paks_value(&text));
                let log = asi.with_file_name(HOTPAK_LOG);
                found.push(HotPakInstall {
                    asi,
                    disabled,
                    ini,
                    paks_value,
                    log: log.is_file().then_some(log),
                });
            }
        }
    }
    found.sort_by(|a, b| a.asi.cmp(&b.asi));
    found
}

/// The raw value of the first `Paks=` line (key matched
/// case-insensitively, `;`/`#` comment lines skipped), or
/// `None` when the INI has no such line.
#[must_use]
pub fn paks_value(ini_text: &str) -> Option<String> {
    ini_text.lines().find_map(|line| {
        let t = line.trim();
        if t.starts_with(';') || t.starts_with('#') {
            return None;
        }
        let (key, value) = t.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("Paks")
            .then(|| value.trim().to_owned())
    })
}

/// Point `Paks=` at exactly one pak: replace the whole
/// value (separator unproven — see module docs), keeping
/// every other line and the file's line-ending style. A
/// missing INI is created with just the `Paks=` line; a
/// missing key is appended. Returns the previous value
/// (`None` = no INI/key before) and the backup path when
/// an existing INI was backed up to `<ini>.modforge.bak`.
/// Refuses a non-UTF8 or symlinked INI rather than
/// truncating it.
pub fn point_paks(ini_path: &Path, pak_path: &Path) -> Result<(Option<String>, Option<PathBuf>)> {
    let pak = pak_path.display().to_string();
    if pak.contains(['\n', '\r']) {
        return Err(Error::msg(format!(
            "refusing to write a pak path with a line break into {}",
            ini_path.display()
        )));
    }
    let existing = match std::fs::symlink_metadata(ini_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(Error::msg(format!(
                    "refusing to edit {}: not a regular file",
                    ini_path.display()
                )));
            }
            Some(std::fs::read_to_string(ini_path).map_err(|e| {
                Error::msg(format!(
                    "refusing to edit {}: not readable UTF-8 text ({e})",
                    ini_path.display()
                ))
            })?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let previous = existing.as_deref().and_then(paks_value);
    let backup = match &existing {
        Some(text) => {
            let bak = ini_path.with_extension("ini.modforge.bak");
            std::fs::write(&bak, text)?;
            Some(bak)
        }
        None => None,
    };
    let new_text = match &existing {
        None => format!("Paks={pak}\n"),
        Some(text) => {
            let crlf = text.contains("\r\n");
            let mut replaced = false;
            let mut out: Vec<String> = Vec::new();
            for line in text.lines() {
                let t = line.trim();
                let is_paks = !t.starts_with(';')
                    && !t.starts_with('#')
                    && t.split_once('=')
                        .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("Paks"));
                if is_paks && !replaced {
                    out.push(format!("Paks={pak}"));
                    replaced = true;
                } else {
                    out.push(line.to_owned());
                }
            }
            if !replaced {
                out.push(format!("Paks={pak}"));
            }
            let eol = if crlf { "\r\n" } else { "\n" };
            out.join(eol) + eol
        }
    };
    if let Some(parent) = ini_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    crate::util::write_atomic(ini_path, new_text.as_bytes())?;
    Ok((previous, backup))
}

/// Last `max_lines` lines of the HotPak log, verbatim.
/// `None` when there is no readable log — no log means
/// HotPak has not run (or not logged), not "reload failed".
#[must_use]
pub fn log_tail(log_path: &Path, max_lines: usize) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(log_path).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    Some(lines[start..].iter().map(|l| (*l).to_owned()).collect())
}

#[cfg(test)]
mod tests;
