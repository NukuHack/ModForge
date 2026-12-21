//! `java.util.Properties` compatible reader/writer.
//!
//! Existing user files (`loadouts.properties`, `conflict-checker.properties`,
//! `workshop-titles.properties`, `update-check.properties`,
//! `kcd-converter.properties`) were written by Java; this module reads them
//! and writes the same escaping so downgrading still works.
//!
//! Every file written now carries `version=1` as its first key,
//! so a future format change has something to migrate from.
//! Reading tolerates a missing version (pre-versioning files)
//! and a higher one (newer ModForge): unknown keys are kept,
//! known keys are read best-effort, and a warning is logged.
//! The `version` key itself is not part of the map, so map
//! consumers (loadout names, workshop ids) never see it.

use crate::error::Result;
use indexmap::IndexMap;
use std::fmt::Write as _;
use std::path::Path;

/// Format version written by [`Properties::store`].
pub const PROPERTIES_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Properties {
    pub map: IndexMap<String, String>,
    /// `version=` as read from disk; 0 = missing (old file).
    pub version: u32,
}

impl Default for Properties {
    fn default() -> Self {
        Properties {
            map: IndexMap::new(),
            version: PROPERTIES_VERSION,
        }
    }
}

impl Properties {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.map.insert(key.into(), value.into());
    }

    /// Missing/corrupt file -> empty (every Java loader behaved this way).
    /// A `version=` newer than this build understands is logged
    /// and read best-effort, never refused.
    #[must_use]
    pub fn load(path: &Path) -> Properties {
        let props = std::fs::read_to_string(path).map_or_else(
            |_| Properties::default(),
            |text| Properties::parse(&text).unwrap_or_default(),
        );
        if props.version > PROPERTIES_VERSION
            && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        {
            crate::log::LogFile::in_config_dir(parent).warn(&format!(
                    "{} has properties version {} (this ModForge understands {}); reading it best-effort",
                    path.display(),
                    props.version,
                    PROPERTIES_VERSION
                ));
        }
        props
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Properties> {
        let mut map = IndexMap::new();
        let mut logical = String::new();
        let mut continuing = false;
        for raw in text.lines() {
            // Java strips leading whitespace on continuation lines
            let raw = if continuing {
                raw.trim_start_matches([' ', '\t', '\x0c'])
            } else {
                raw
            };
            // line continuation: odd number of trailing backslashes
            let trailing = raw.chars().rev().take_while(|c| *c == '\\').count();
            if trailing % 2 == 1 {
                logical.push_str(&raw[..raw.len() - 1]);
                continuing = true;
                continue;
            }
            continuing = false;
            logical.push_str(raw);
            let line = std::mem::take(&mut logical);
            parse_line(&line, &mut map)?;
        }
        if !logical.is_empty() {
            parse_line(&logical, &mut map)?;
        }
        // `version` is format metadata, not a data key: lift it
        // out of the map. Unparseable/missing = 0 (old file).
        let version = map
            .shift_remove("version")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0);
        Some(Properties { map, version })
    }

    #[must_use]
    pub fn store(&self, comment: &str) -> String {
        let mut out = String::new();
        if !comment.is_empty() {
            out.push('#');
            out.push_str(comment);
            out.push('\n');
        }
        let _ = writeln!(out, "#{}", crate::util::datetime_string());
        let _ = writeln!(out, "version={PROPERTIES_VERSION}");
        for (k, v) in &self.map {
            let _ = writeln!(
                out,
                "{}={}",
                escape_common(k, true),
                escape_common(v, false)
            );
        }
        out
    }

    pub fn save(&self, path: &Path, comment: &str) -> Result<()> {
        crate::util::write_atomic(path, self.store(comment).as_bytes())
    }

    /// Same atomic write (kept name: loadouts/conflict prefs call it).
    pub fn save_atomic(&self, path: &Path, comment: &str) -> Result<()> {
        self.save(path, comment)
    }
}

pub fn replace_file(tmp: &Path, target: &Path) -> Result<()> {
    // A folder at the target is never replaceable by a file.
    // Without this, the Windows fallback below moved the whole
    // folder aside and put the file in its place (found by
    // fault injection: save-as onto a folder "succeeded").
    if target
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
    {
        return Err(crate::error::Error::msg(format!(
            "cannot write {}: a folder is in the way",
            target.display()
        )));
    }
    // Random aside name: the old fixed `*.bak.tmp` collided
    // with a user's own backup file, which stale-aside
    // recovery then deleted beside a live target.
    let aside = aside_path(target);
    recover_stale_asides(target);
    if std::fs::rename(tmp, target).is_err() {
        // Windows rename cannot overwrite in some cases; move the old
        // file aside first so a failed retry does not lose it.
        let _ = std::fs::rename(target, &aside);
        match std::fs::rename(tmp, target) {
            Ok(()) => {
                // Cleanup only: the new target is already in place,
                // a leftover aside is recovered/removed next time.
                let _ = std::fs::remove_file(&aside);
            }
            Err(e) => {
                // Best-effort restore of the previous file; the
                // original error is the one the user needs.
                let _ = std::fs::rename(&aside, target);
                return Err(e.into());
            }
        }
    }
    Ok(())
}

/// `<file name>.modforge-bak-<12 hex>.tmp` beside `target`.
fn aside_path(target: &Path) -> std::path::PathBuf {
    let name = target
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
    target.with_file_name(format!(
        "{name}.modforge-bak-{}.tmp",
        crate::util::random_string(12)
    ))
}

fn is_aside_name(target_name: &str, name: &str) -> bool {
    name.strip_prefix(target_name)
        .and_then(|rest| rest.strip_prefix(".modforge-bak-"))
        .and_then(|rest| rest.strip_suffix(".tmp"))
        .is_some_and(|hex| hex.len() == 12 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A crash between "move old aside" and "move new in" leaves
/// an aside behind. On the next replace: if the target is
/// missing, an aside *is* the last good file — put one back;
/// if the target exists, asides are stale — remove them. A
/// planted symlink/dir is never followed or restored. The
/// legacy fixed `*.bak.tmp` aside is only restored when the
/// target is missing, never deleted beside a live target
/// (it may be the user's own backup).
fn recover_stale_asides(target: &Path) {
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty());
    let target_name = target
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut asides: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(parent.unwrap_or_else(|| Path::new("."))) {
        for entry in rd.filter_map(std::result::Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_aside_name(&target_name, &name) {
                asides.push(entry.path());
            }
        }
    }
    asides.sort();
    let legacy = target.with_extension("bak.tmp");
    if target.symlink_metadata().is_err() {
        // Restore the first regular aside (ours first, then
        // legacy); the rest are stale duplicates.
        let mut restored = false;
        for aside in asides.iter().chain(std::iter::once(&legacy)) {
            if !restored
                && aside.symlink_metadata().is_ok_and(|m| m.is_file())
                && std::fs::rename(aside, target).is_ok()
            {
                restored = true;
            }
        }
        if restored {
            for aside in &asides {
                let _ = std::fs::remove_file(aside);
            }
        }
        return;
    }
    for aside in &asides {
        let _ = std::fs::remove_file(aside);
    }
}

fn parse_line(line: &str, map: &mut IndexMap<String, String>) -> Option<()> {
    let s = line.trim_start_matches([' ', '\t', '\x0c']);
    if s.is_empty() || s.starts_with('#') || s.starts_with('!') {
        return Some(());
    }
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut key = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let (ch, n) = unescape(&chars, i)?;
            key.push(ch);
            i = n;
        } else if c == '=' || c == ':' || c == ' ' || c == '\t' || c == '\x0c' {
            break;
        } else {
            key.push(c);
            i += 1;
        }
    }
    let skip_ws = |mut i: usize| {
        while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\x0c') {
            i += 1;
        }
        i
    };
    i = skip_ws(i);
    if i < chars.len() && (chars[i] == '=' || chars[i] == ':') {
        i = skip_ws(i + 1);
    }
    let mut value = String::new();
    while i < chars.len() {
        if chars[i] == '\\' {
            let (ch, n) = unescape(&chars, i)?;
            value.push(ch);
            i = n;
        } else {
            value.push(chars[i]);
            i += 1;
        }
    }
    map.insert(key, value);
    Some(())
}

fn unescape(chars: &[char], start: usize) -> Option<(char, usize)> {
    let c = *chars.get(start + 1)?;
    let simple = match c {
        't' => '\t',
        'n' => '\n',
        'r' => '\r',
        'f' => '\x0c',
        'u' => {
            let hex: String = chars.get(start + 2..start + 6)?.iter().collect();
            let code = u32::from_str_radix(&hex, 16).ok()?;
            // surrogate pairs
            if (0xD800..0xDC00).contains(&code) {
                if chars.get(start + 6) == Some(&'\\') && chars.get(start + 7) == Some(&'u') {
                    let hex2: String = chars.get(start + 8..start + 12)?.iter().collect();
                    let low = u32::from_str_radix(&hex2, 16).ok()?;
                    if (0xDC00..0xE000).contains(&low) {
                        let cp = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                        return Some((char::from_u32(cp)?, start + 12));
                    }
                }
                return None;
            }
            return Some((char::from_u32(code)?, start + 6));
        }
        _ => c,
    };
    Some((simple, start + 2))
}

fn escape_common(s: &str, is_key: bool) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            ' ' if is_key || i == 0 => out.push_str("\\ "),
            '=' | ':' | '#' | '!' if is_key => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_round_trip() {
        let mut p = Properties::default();
        p.set("Savefile 1", "mod_one\nmod two");
        p.set("whitelist", "[Local] A\n[Workshop] B");
        p.set("lookupWorkshopNames", "true");
        let text = p.store("test");
        assert!(text.contains("Savefile\\ 1=mod_one\\nmod two"), "{text}");
        assert_eq!(Properties::parse(&text).unwrap(), p);
    }

    #[test]
    fn version_written_and_tolerated() {
        // Written first, lifted out of the map on read.
        let mut p = Properties::default();
        p.set("enabled", "true");
        let text = p.store("test");
        assert!(text.contains("\nversion=1\n"), "{text}");
        let back = Properties::parse(&text).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.version, 1);
        assert_eq!(back.get("version"), None);
        // Old file without version: reads fine, version 0, and
        // the next save stamps version=1.
        let old = Properties::parse("enabled=false\n").unwrap();
        assert_eq!(old.version, 0);
        assert_eq!(old.get("enabled"), Some("false"));
        assert!(old.store("t").contains("version=1"));
        // Newer version: best-effort read, keys kept.
        let newer = Properties::parse("version=99\nenabled=true\nfutureKey=x\n").unwrap();
        assert_eq!(newer.version, 99);
        assert_eq!(newer.get("enabled"), Some("true"));
        assert_eq!(newer.get("futureKey"), Some("x"));
        // Garbage version counts as missing, not corrupt.
        assert_eq!(Properties::parse("version=abc\na=1\n").unwrap().version, 0);
    }

    #[test]
    fn java_reading() {
        let p =
            Properties::parse("#c\n! also\na=1\nb: 2\nc 3\nd\\ e = x\\u0041\\\n  y\nbad").unwrap();
        assert_eq!(p.get("a"), Some("1"));
        assert_eq!(p.get("b"), Some("2"));
        assert_eq!(p.get("c"), Some("3"));
        assert_eq!(p.get("d e"), Some("xAy"));
        assert_eq!(p.get("bad"), Some(""));
        assert!(Properties::parse("a=\\u12zz").is_none());
    }

    #[test]
    fn replace_file_recovers_stale_aside() {
        let dir = crate::util::temp_dir("replace");
        let target = dir.join("config.properties");
        let aside = dir.join("config.properties.modforge-bak-0123456789ab.tmp");
        let tmp = dir.join("new.tmp");
        // Crash window: old file moved aside, new never landed,
        // target missing. Next replace restores the aside first,
        // then overwrites it with the new content.
        std::fs::write(&aside, "old").unwrap();
        std::fs::write(&tmp, "new").unwrap();
        replace_file(&tmp, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!aside.exists());
        // Stale aside next to a live target is removed, target kept
        // until the new file replaces it.
        std::fs::write(&aside, "stale").unwrap();
        std::fs::write(&tmp, "newer").unwrap();
        replace_file(&tmp, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "newer");
        assert!(!aside.exists());
        // A legacy fixed-name aside beside a live target may
        // be the user's own backup: never deleted.
        let legacy = dir.join("config.bak.tmp");
        std::fs::write(&legacy, "mine").unwrap();
        std::fs::write(&tmp, "newest").unwrap();
        replace_file(&tmp, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
