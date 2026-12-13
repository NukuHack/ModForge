//! String/number helpers ported from `Util.java` (bugs fixed where noted).

use crate::error::Result;
use std::fmt::Write as _;
use std::path::Path;

pub const XML_HEADER: &str = "<?xml version=\"1.0\" encoding=\"us-ascii\"?>";
pub const STORM_HEADER: &str = "<!DOCTYPE storm SYSTEM \"storm.dtd\">";

/// Case-insensitive substring search without allocating lowercase copies
/// of both sides (the item filter runs this over every base-game row).
/// ASCII fast path; non-ASCII falls back to full Unicode lowercasing.
#[must_use]
pub fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle.as_bytes());
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// ASCII case-insensitive suffix check, for file extensions: game files
/// are not consistent about `.XML` vs `.xml`, and lowercasing the whole
/// path just to check the end allocates.
#[must_use]
pub fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len() && text[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

#[must_use]
pub fn capital_start(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

#[must_use]
pub fn capital_start_only(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
    }
}

/// CamelCase -> `snake_case`, `_` before every non-initial uppercase
/// (acronyms become `x_m_l`, matching the Java version).
#[must_use]
pub fn convert_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for (i, c) in input.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

#[must_use]
pub fn remove_blank_lines(inp: &str) -> String {
    inp.lines()
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[must_use]
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

#[must_use]
pub fn escape_html(s: &str) -> String {
    escape_xml(s).replace("&apos;", "&#39;")
}

/// Single-pass reverse of the entities [`escape_xml`] emits (plus `&nbsp;`).
#[must_use]
pub fn unescape_xml(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

/// Filename stem: strips directory (only `/`) and last extension
/// (a leading dot is not an extension).
#[must_use]
pub fn stem_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

/// `<stem>__<id>.xml`, or `<stem>.xml` when `base`.
#[must_use]
pub fn mod_xml_file(file_name: &str, mod_id: &str, base: bool) -> String {
    let stem = if let Some(i) = file_name.find("__") {
        &file_name[..i]
    } else if let Some(s) = file_name.strip_suffix(".xml") {
        s
    } else {
        file_name
    };
    if base {
        format!("{stem}.xml")
    } else {
        format!("{stem}__{mod_id}.xml")
    }
}

/// Write XML the way the game files look: us-ascii header, no blank lines,
/// ` />` before self-closing tags. Unlike the Java version the `"/>`
/// replacement is not applied inside attribute values or text.
#[must_use]
pub fn normalize_xml(inp: &str) -> String {
    let body = remove_blank_lines(inp);
    let mut out = String::with_capacity(body.len() + 64);
    if !body.starts_with(XML_HEADER) {
        out.push_str(XML_HEADER);
        out.push('\n');
    }
    let mut in_tag = false;
    let mut quote: Option<char> = None;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                out.push(c);
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '<' => {
                    in_tag = true;
                    out.push(c);
                }
                '>' => {
                    in_tag = false;
                    out.push(c);
                }
                '"' | '\'' if in_tag => {
                    quote = Some(c);
                    out.push(c);
                }
                '/' if in_tag && chars.peek() == Some(&'>') => {
                    if !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push('/');
                }
                _ => out.push(c),
            },
        }
    }
    out
}

pub fn write_xml(inp: &str, out_file: &Path) -> Result<()> {
    write_atomic(out_file, normalize_xml(inp).as_bytes())
}

/// Write via a temp file in the same directory + rename, so a crash or
/// disk-full never leaves a truncated target. Temp name is unique per
/// process/call and never follows a pre-planted symlink at a fixed path.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
    let result = (|| -> Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        crate::props::replace_file(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Java `Double.toString`-ish formatting used for attribute values:
/// NaN/infinity become `1` (Java version), integral values lose the `.0`.
#[must_use]
pub fn format_double(d: f64) -> String {
    if !d.is_finite() {
        return "1".to_owned();
    }
    if d == d.round() && d.abs() < 9.007_199_254_740_992e15 {
        return format!("{}", d.round() as i64);
    }
    let s = format!("{d}");
    s
}

/// Buff-param values keep Java's `25.0` style.
#[must_use]
pub fn format_double_java(d: f64) -> String {
    if !d.is_finite() {
        return "1.0".to_owned();
    }
    if d == d.trunc() && d.abs() < 1e15 {
        return format!("{d:.1}");
    }
    format!("{d}")
}

/// Parse like Java `Double.parseDouble` where it matters: accepts
/// `NaN`, `Infinity`, trailing `d`/`f`, hex floats are rejected here.
#[must_use]
pub fn parse_double(s: &str) -> Option<f64> {
    let t = s.trim();
    match t {
        "NaN" | "+NaN" | "-NaN" => return Some(f64::NAN),
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    let t = t.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(t);
    if t.is_empty() || t.contains('_') {
        return None;
    }
    t.parse::<f64>().ok()
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        out.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    out.truncate(n);
    out
}

/// Lowercase hex string of `n` characters (Java: `1..=999_999`).
#[must_use]
pub fn random_string(n: usize) -> String {
    assert!(
        (1..=999_999).contains(&n),
        "chars must be between 1 and 999_999"
    );
    let bytes = random_bytes(n.div_ceil(2));
    let mut s = String::with_capacity(n);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s.truncate(n);
    s
}

#[must_use]
pub fn random_letters(n: usize) -> String {
    random_bytes(n)
        .iter()
        .map(|b| (b'a' + (b % 26)) as char)
        .collect()
}

#[must_use]
pub fn username() -> Option<String> {
    std::env::var("USERNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("USER").ok().filter(|s| !s.is_empty()))
}

/// `yyyy-MM-dd` for today (UTC; only used as a mod's created-on default).
#[must_use]
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `yyyyMMdd-HHmmss` / with millis, UTC, for backup/trash folder names.
/// Java used local time; the names only need to sort and be unique.
#[must_use]
pub fn timestamp(millis: bool) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    let base = format!(
        "{y:04}{mo:02}{d:02}-{:02}{:02}{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    );
    if millis {
        format!("{base}-{:03}", now.subsec_millis())
    } else {
        base
    }
}

#[must_use]
pub const fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Human timestamp for reports: `yyyy-MM-dd HH:mm:ss` UTC.
#[must_use]
pub fn datetime_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_ignore_case_cases() {
        assert!(contains_ignore_case("LongSword_01", "sword"));
        assert!(contains_ignore_case("abc", ""));
        assert!(!contains_ignore_case("abc", "abcd"));
        assert!(!contains_ignore_case("abc", "d"));
        assert!(contains_ignore_case("Magyar", "MAGYAR"));
        assert!(contains_ignore_case("Čeština", "češ"));
    }

    #[test]
    fn helpers() {
        assert_eq!(convert_case("ClearSky"), "clear_sky");
        assert_eq!(convert_case("XMLThing"), "x_m_l_thing");
        assert_eq!(stem_of("a/b/icon.dds"), "icon");
        assert_eq!(stem_of(".hidden"), ".hidden");
        assert_eq!(
            mod_xml_file("item__x.xml", "mymod", false),
            "item__mymod.xml"
        );
        assert_eq!(mod_xml_file("item.xml", "mymod", true), "item.xml");
        assert_eq!(format_double(30.0), "30");
        assert_eq!(format_double(f64::NAN), "1");
        assert_eq!(format_double_java(25.0), "25.0");
        assert_eq!(unescape_xml("&amp;lt;"), "&lt;");
        let x = normalize_xml("<a b=\"x/>\"><c/></a>");
        assert!(x.contains("b=\"x/>\""), "{x}");
        assert!(x.contains("<c />"), "{x}");
        assert!(x.starts_with(XML_HEADER));
        assert_eq!(random_string(8).len(), 8);
    }
}
