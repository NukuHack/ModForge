//! Localization tables: `<Table><Row><Cell>key</Cell><Cell/><Cell>text</Cell>`
//! for both game paks and the bundled UI translations.

use crate::language::Language;
use crate::paths::loc_import;
use crate::util::{escape_xml, write_xml};
use crate::xml::parse;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

pub type LangMap = BTreeMap<Language, IndexMap<String, String>>;

#[must_use]
pub fn parse_table(bytes: &[u8]) -> IndexMap<String, String> {
    let Some(root) = parse(bytes) else {
        return IndexMap::new();
    };
    let mut out = IndexMap::with_capacity(root.children.len());
    for row in root.children.iter().filter(|r| r.tag == "Row") {
        // First and third Cell, without collecting a Vec per row
        // (tens of thousands of rows per language).
        let mut cells = row.children.iter().filter(|c| c.tag == "Cell");
        let (Some(key_cell), Some(_), Some(value_cell)) =
            (cells.next(), cells.next(), cells.next())
        else {
            continue;
        };
        let key = key_cell.text.trim();
        if !key.is_empty() {
            // empty values are kept: a mod may blank a game string
            out.insert(key.to_owned(), value_cell.text.clone());
        }
    }
    out
}

/// Load-merge priority of a localization table file name:
/// `text__<mod>.xml` first, then `<language>_xml__<mod>.xml`,
/// then any other name. Alloc-free (the patterns are ASCII, so
/// ASCII-insensitive matching equals the old lowercased check);
/// shared with the row-anchor containing-file search, which
/// must agree with the merge or it shows the wrong file.
#[must_use]
pub(crate) fn table_file_rank(name: &str) -> u8 {
    let file = name.rsplit('/').next().unwrap_or(name);
    if file
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("text__"))
    {
        0
    } else if crate::util::contains_ignore_case(file, "_xml__") {
        1
    } else {
        2
    }
}

/// Merge localization pak entries into one map, deduped by
/// key: the same key in several files (a mod shipping both
/// `text__<mod>.xml` and `english_xml__<mod>.xml`, or a
/// hand-named `text_fastforward.xml` beside them) counts
/// once. Priority is the items-style `text__<mod>.xml`
/// first, then `<language>_xml__<mod>.xml`, then any other
/// name; first file wins per key, later duplicates are
/// ignored instead of silently overwriting by sort order.
#[must_use]
pub fn merge_table_entries<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> IndexMap<String, String> {
    let mut sorted: Vec<(&str, &[u8])> = entries.into_iter().collect();
    // Cached key: rank() per comparison re-scanned the name
    // (and the old rank lowercased it) O(n log n) times.
    sorted.sort_by_cached_key(|(name, _)| (table_file_rank(name), *name));
    let mut map = IndexMap::new();
    for (_, data) in sorted {
        for (key, value) in parse_table(data) {
            map.entry(key).or_insert(value);
        }
    }
    map
}

/// True when pak entries repeat a localization key across
/// files (export regenerates those into one file instead of
/// preserving the duplicated pak byte-for-byte).
#[must_use]
pub fn has_duplicate_keys<'a>(entries: impl IntoIterator<Item = &'a [u8]>) -> bool {
    let mut seen = std::collections::HashSet::new();
    entries
        .into_iter()
        .flat_map(|data| parse_table(data).into_keys())
        .any(|key| !seen.insert(key))
}

#[must_use]
pub fn render_table(entries: &IndexMap<String, String>) -> String {
    let mut sorted: Vec<(&String, &String)> = entries
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .collect();
    sorted.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut out =
        String::with_capacity(sorted.iter().map(|(k, v)| k.len() * 2 + v.len() + 64).sum());
    out.push_str("<Table>\n");
    for (key, value) in sorted {
        fn esc(t: &str) -> std::borrow::Cow<'_, str> {
            // escape_xml allocates even when nothing needs escaping
            if t.contains(['&', '<', '>', '"', '\'']) {
                std::borrow::Cow::Owned(escape_xml(t))
            } else {
                std::borrow::Cow::Borrowed(t)
            }
        }
        let _ = write!(
            out,
            "  <Row>\n    <Cell>{}</Cell>\n    <Cell>{}</Cell>\n    <Cell>{}</Cell>\n  </Row>\n",
            esc(key),
            esc(key),
            esc(value)
        );
    }
    out.push_str("</Table>");
    out
}

pub fn write_table(entries: &IndexMap<String, String>, path: &Path) -> crate::error::Result<()> {
    write_xml(&render_table(entries), path)
}

/// Load every `<game>/Localization/<Language>_xml.pak` that exists.
#[must_use]
pub fn load_game_localizations(game_dir: &str) -> LangMap {
    load_localizations_for(game_dir, Language::valid())
}

/// Load only the named languages. Startup loads the configured
/// language + English fallback; the other fourteen game languages
/// (tens of thousands of rows each) load on demand in the Lang page
/// instead of taxing every launch.
#[must_use]
pub fn load_localizations_for(
    game_dir: &str,
    langs: impl IntoIterator<Item = Language>,
) -> LangMap {
    if game_dir.trim().is_empty() {
        return LangMap::new();
    }
    langs
        .into_iter()
        .filter_map(|lang| load_one_language(game_dir, lang).map(|map| (lang, map)))
        .collect()
}

/// One language's table from `<dir>/Localization/<Language>_xml.pak`.
#[must_use]
pub fn load_one_language(game_dir: &str, lang: Language) -> Option<IndexMap<String, String>> {
    let pak = loc_import(game_dir, lang);
    let entries = crate::pak::read_entries(&pak).ok()?;
    let map = merge_table_entries(
        entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.data.as_slice())),
    );
    (!map.is_empty()).then_some(map)
}

/// Resolve a localization key: mod first, then base game.
#[must_use]
pub fn resolve<'a>(
    key: &str,
    lang: Language,
    mod_map: Option<&'a LangMap>,
    game_map: &'a LangMap,
) -> Option<&'a str> {
    let key = key.trim();
    // mod, then base game, then both again in English
    [
        (mod_map, lang),
        (Some(game_map), lang),
        (mod_map, Language::ENGLISH),
        (Some(game_map), Language::ENGLISH),
    ]
    .into_iter()
    .find_map(|(map, lang)| map.and_then(|m| m.get(&lang)).and_then(|m| m.get(key)))
    .map(String::as_str)
}

// ── Bundled UI translations ───────────────────────────────────────────────

fn ui_source(lang: Language) -> Option<&'static str> {
    macro_rules! table {
        ($($name:literal),* $(,)?) => {
            &[$(($name, include_str!(concat!(
                "../../../assets/localization/",
                $name,
                ".xml"
            )))),*]
        };
    }
    // File stems differ from display names only for the two Chineses.
    let files: &[(&str, &str)] = table!(
        "Chinese_Simplified",
        "Chinese_Traditional",
        "Czech",
        "English",
        "French",
        "German",
        "Hungarian",
        "Italian",
        "Japanese",
        "Korean",
        "Polish",
        "Portuguese",
        "Russian",
        "Slovak",
        "Spanish",
        "Turkish",
        "Ukrainian"
    );
    let stem = match lang.name() {
        "Chinese (Simplified)" => "Chinese_Simplified",
        "Chinese (Traditional)" => "Chinese_Traditional",
        name => name,
    };
    files
        .iter()
        .find(|(n, _)| *n == stem)
        .map(|(_, text)| *text)
}

#[derive(Debug, Clone, Default)]
pub struct UiStrings {
    map: LangMap,
}

impl UiStrings {
    /// Every bundled locale. The GUI uses [`Self::load_for`]
    /// instead: parsing all 17 tables (~469 KB) cost ~7 ms on
    /// every `Forge::new`, headless CLI runs included, for the
    /// one language actually shown.
    #[must_use]
    pub fn load() -> UiStrings {
        UiStrings {
            map: Language::valid()
                .filter_map(|lang| ui_source(lang).map(|text| (lang, text)))
                .map(|(lang, text)| (lang, parse_table(text.as_bytes())))
                .collect(),
        }
    }

    /// One language plus the English fallback — all `get` /
    /// `get_ref` ever read. Switching language reloads.
    #[must_use]
    pub fn load_for(lang: Language) -> UiStrings {
        let mut ui = UiStrings::default();
        ui.ensure(lang);
        ui
    }

    /// Parse `lang` (and English) if not already loaded.
    pub fn ensure(&mut self, lang: Language) {
        for lang in [lang, Language::ENGLISH] {
            if !self.map.contains_key(&lang)
                && let Some(text) = ui_source(lang)
            {
                self.map.insert(lang, parse_table(text.as_bytes()));
            }
        }
    }

    /// Configured language -> English -> raw key. `{0}`/`{1}` substitution
    /// like Java `MessageFormat` (without its whitespace collapsing).
    pub fn get(&self, lang: Language, key: &str, args: &[&str]) -> String {
        if key.trim().is_empty() {
            return args.join(" ");
        }
        let raw = self
            .map
            .get(&lang)
            .and_then(|m| m.get(key))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.map.get(&Language::ENGLISH).and_then(|m| m.get(key)))
            .map_or(key, String::as_str);
        if !raw.contains("''") && !raw.contains('{') {
            return raw.to_owned();
        }
        // Single pass over the template: the chained-`replace`
        // version allocated once per arg (plus once for `''`)
        // and rescanned already-inserted args, so an arg that
        // itself contained `{1}` or `''` was substituted again.
        // Inserted text is literal here. Placeholders with no
        // matching arg (or a leading zero, `{01}`) stay verbatim,
        // as they did when no `replace` pattern matched them.
        let bytes = raw.as_bytes();
        let mut out = String::with_capacity(raw.len());
        let (mut i, mut start) = (0, 0);
        while i < bytes.len() {
            match bytes[i] {
                b'\'' if bytes.get(i + 1) == Some(&b'\'') => {
                    out.push_str(&raw[start..i]);
                    out.push('\'');
                    i += 2;
                    start = i;
                }
                b'{' => {
                    let mut j = i + 1;
                    let mut idx: usize = 0;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        idx = idx
                            .saturating_mul(10)
                            .saturating_add(usize::from(bytes[j] - b'0'));
                        j += 1;
                    }
                    let digits = j - i - 1;
                    let arg = (digits > 0
                        && bytes.get(j) == Some(&b'}')
                        && !(digits > 1 && bytes[i + 1] == b'0'))
                        .then(|| args.get(idx))
                        .flatten();
                    match arg {
                        Some(arg) => {
                            out.push_str(&raw[start..i]);
                            out.push_str(arg);
                            i = j + 1;
                            start = i;
                        }
                        None => i += 1,
                    }
                }
                _ => i += 1,
            }
        }
        out.push_str(&raw[start..]);
        out
    }

    /// Borrowed lookup for the common no-args, no-escapes case:
    /// per-frame labels (sidebar) should not allocate a String
    /// per label per frame.
    pub fn get_ref<'a>(&'a self, lang: Language, key: &'a str) -> std::borrow::Cow<'a, str> {
        if key.trim().is_empty() {
            return std::borrow::Cow::Borrowed("");
        }
        let raw = self
            .map
            .get(&lang)
            .and_then(|m| m.get(key))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.map.get(&Language::ENGLISH).and_then(|m| m.get(key)))
            .map_or(key, String::as_str);
        if raw.contains("''") || raw.contains('{') {
            std::borrow::Cow::Owned(self.get(lang, key, &[]))
        } else {
            std::borrow::Cow::Borrowed(raw)
        }
    }

    pub fn keys(&self, lang: Language) -> usize {
        self.map.get(&lang).map_or(0, IndexMap::len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_round_trip() {
        let xml = "<Table><Row><Cell>k1</Cell><Cell>x</Cell><Cell>v &lt;1&gt;</Cell></Row>\
                   <Row><Cell></Cell><Cell/><Cell>blank key</Cell></Row>\
                   <Row><Cell>k2</Cell><Cell/><Cell></Cell></Row></Table>";
        let map = parse_table(xml.as_bytes());
        assert_eq!(map.len(), 2); // empty value kept (blanking)
        assert_eq!(map["k1"], "v <1>");
        let rendered = render_table(&map);
        assert_eq!(parse_table(rendered.as_bytes()), map);
    }

    #[test]
    fn merge_dedupes_keys_preferring_text_style() {
        let dup =
            |v: &str| format!("<Table><Row><Cell>k</Cell><Cell/><Cell>{v}</Cell></Row></Table>");
        let (a, b, c) = (dup("hand"), dup("items"), dup("new"));
        let map = merge_table_entries([
            ("text_fastforward.xml", a.as_bytes()),
            ("english_xml__my_mod.xml", c.as_bytes()),
            ("text__my_mod.xml", b.as_bytes()),
        ]);
        assert_eq!(map.len(), 1);
        assert_eq!(map["k"], "items");
        assert!(has_duplicate_keys([a.as_bytes(), b.as_bytes()]));
        assert!(!has_duplicate_keys([a.as_bytes()]));
    }

    #[test]
    fn substitution_is_single_pass() {
        // Raw key is its own template when untranslated.
        let ui = UiStrings::default();
        let get = |key: &str, args: &[&str]| ui.get(Language::ENGLISH, key, args);
        assert_eq!(get("Open {0} ({1})", &["Mods", "42"]), "Open Mods (42)");
        assert_eq!(get("it''s {0}", &["fine"]), "it's fine");
        // Regression: inserted args are literal, never rescanned
        // for placeholders or '' escapes.
        assert_eq!(get("{0}", &["{1}", "x"]), "{1}");
        assert_eq!(get("{0}", &["it''s"]), "it''s");
        // Unmatched / malformed placeholders stay verbatim.
        assert_eq!(get("{5} {01} {{0}} {0", &["x"]), "{5} {01} {x} {0");
        assert_eq!(get("{10}", &["a"; 11]), "a");
    }

    #[test]
    fn ui_strings_bundled() {
        let ui = UiStrings::load();
        assert!(ui.keys(Language::ENGLISH) > 200);
        assert_ne!(
            ui.get(Language::ENGLISH, "ui_open_mods", &[]),
            "ui_open_mods"
        );
        // missing key falls back to the key itself
        assert_eq!(
            ui.get(Language::ENGLISH, "xx_nope_nope", &[]),
            "xx_nope_nope"
        );
        // Hungarian falls back to English for untranslated keys, never raw for known ones
        let hu = Language::from_iso_code("hu").unwrap();
        assert_ne!(ui.get(hu, "ui_open_mods", &[]), "ui_open_mods");
        // load_for parses only the shown language + English.
        let mut lazy = UiStrings::load_for(hu);
        assert!(lazy.keys(hu) > 200);
        assert!(lazy.keys(Language::ENGLISH) > 200);
        let de = Language::from_iso_code("de").unwrap();
        assert_eq!(lazy.keys(de), 0, "unshown locale not parsed");
        lazy.ensure(de);
        assert!(lazy.keys(de) > 200);
    }
}
