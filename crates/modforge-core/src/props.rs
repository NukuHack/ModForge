//! `java.util.Properties` compatible reader/writer.
//!
//! Existing user files (`loadouts.properties`, `conflict-checker.properties`,
//! `workshop-titles.properties`, `update-check.properties`,
//! `kcd-converter.properties`) were written by Java; this module reads them
//! and writes the same escaping so downgrading still works.

use crate::error::Result;
use indexmap::IndexMap;
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Properties {
    pub map: IndexMap<String, String>,
}

impl Properties {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.map.insert(key.into(), value.into());
    }

    /// Missing/corrupt file -> empty (every Java loader behaved this way).
    #[must_use]
    pub fn load(path: &Path) -> Properties {
        match std::fs::read_to_string(path) {
            Ok(text) => Properties::parse(&text).unwrap_or_default(),
            Err(_) => Properties::default(),
        }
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
        Some(Properties { map })
    }

    #[must_use]
    pub fn store(&self, comment: &str) -> String {
        let mut out = String::new();
        if !comment.is_empty() {
            out.push('#');
            out.push_str(comment);
            out.push('\n');
        }
        out.push('#');
        out.push_str(&crate::util::datetime_string());
        out.push('\n');
        for (k, v) in &self.map {
            out.push_str(&escape_key(k));
            out.push('=');
            out.push_str(&escape_value(v));
            out.push('\n');
        }
        out
    }

    pub fn save(&self, path: &Path, comment: &str) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        crate::util::write_atomic(path, self.store(comment).as_bytes())
    }

    /// Write via `<file>.tmp` + replace (loadouts/conflict prefs did this).
    pub fn save_atomic(&self, path: &Path, comment: &str) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension(format!(
            "{}.tmp",
            path.extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
        std::fs::write(&tmp, self.store(comment))?;
        replace_file(&tmp, path)
    }
}

pub fn replace_file(tmp: &Path, target: &Path) -> Result<()> {
    if std::fs::rename(tmp, target).is_err() {
        // Windows rename cannot overwrite in some cases; move the old
        // file aside first so a failed retry does not lose it.
        let aside = target.with_extension("bak.tmp");
        let _ = std::fs::rename(target, &aside);
        match std::fs::rename(tmp, target) {
            Ok(()) => {
                let _ = std::fs::remove_file(&aside);
            }
            Err(e) => {
                let _ = std::fs::rename(&aside, target);
                return Err(e.into());
            }
        }
    }
    Ok(())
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
    while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\x0c') {
        i += 1;
    }
    if i < chars.len() && (chars[i] == '=' || chars[i] == ':') {
        i += 1;
        while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\x0c') {
            i += 1;
        }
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
        't' => Some('\t'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        'f' => Some('\x0c'),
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
        _ => Some(c),
    };
    simple.map(|ch| (ch, start + 2))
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

fn escape_key(s: &str) -> String {
    escape_common(s, true)
}
fn escape_value(s: &str) -> String {
    escape_common(s, false)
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
}
