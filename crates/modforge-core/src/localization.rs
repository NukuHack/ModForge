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
    let mut out = IndexMap::new();
    let Some(root) = parse(bytes) else { return out };
    for row in &root.children {
        if row.tag != "Row" {
            continue;
        }
        let cells: Vec<&crate::xml::XmlNode> =
            row.children.iter().filter(|c| c.tag == "Cell").collect();
        if cells.len() < 3 {
            continue;
        }
        let key = cells[0].text.trim();
        if key.is_empty() {
            continue;
        }
        // empty values are kept: a mod may blank a game string
        out.insert(key.to_owned(), cells[2].text.clone());
    }
    out
}

#[must_use]
pub fn render_table(entries: &IndexMap<String, String>) -> String {
    let mut sorted: Vec<(&String, &String)> = entries
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = String::from("<Table>\n");
    for (key, value) in sorted {
        let _ =
            write!(out,
            "  <Row>\n    <Cell>{}</Cell>\n    <Cell>{}</Cell>\n    <Cell>{}</Cell>\n  </Row>\n",
            escape_xml(key),
            escape_xml(key),
            escape_xml(value)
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
    let mut out = LangMap::new();
    if game_dir.trim().is_empty() {
        return out;
    }
    for lang in langs {
        if let Some(map) = load_one_language(game_dir, lang) {
            out.insert(lang, map);
        }
    }
    out
}

/// One language's table from `<dir>/Localization/<Language>_xml.pak`.
#[must_use]
pub fn load_one_language(game_dir: &str, lang: Language) -> Option<IndexMap<String, String>> {
    let pak = loc_import(game_dir, lang);
    let entries = crate::pak::read_entries(&pak).ok()?;
    let mut map = IndexMap::new();
    let mut sorted = entries;
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    for entry in sorted {
        map.extend(parse_table(&entry.data));
    }
    (!map.is_empty()).then_some(map)
}

/// Resolve a localization key: mod first, then base game.
pub fn resolve<'a>(
    key: &str,
    lang: Language,
    mod_map: Option<&'a LangMap>,
    game_map: &'a LangMap,
) -> Option<&'a str> {
    let key = key.trim();
    if let Some(map) = mod_map.and_then(|m| m.get(&lang)) {
        if let Some(v) = map.get(key) {
            return Some(v);
        }
    }
    if let Some(v) = game_map.get(&lang).and_then(|m| m.get(key)) {
        return Some(v);
    }
    // English fallback
    if lang != Language::ENGLISH {
        if let Some(map) = mod_map.and_then(|m| m.get(&Language::ENGLISH)) {
            if let Some(v) = map.get(key) {
                return Some(v);
            }
        }
        return game_map
            .get(&Language::ENGLISH)
            .and_then(|m| m.get(key))
            .map(String::as_str);
    }
    None
}

// ── Bundled UI translations ───────────────────────────────────────────────

fn ui_sources() -> Vec<(Language, &'static str)> {
    Language::valid()
        .filter_map(|lang| {
            let text = match lang.name() {
                "Chinese (Simplified)" => {
                    include_str!("../../../assets/localization/Chinese_Simplified.xml")
                }
                "Chinese (Traditional)" => {
                    include_str!("../../../assets/localization/Chinese_Traditional.xml")
                }
                "Czech" => include_str!("../../../assets/localization/Czech.xml"),
                "English" => include_str!("../../../assets/localization/English.xml"),
                "French" => include_str!("../../../assets/localization/French.xml"),
                "German" => include_str!("../../../assets/localization/German.xml"),
                "Hungarian" => include_str!("../../../assets/localization/Hungarian.xml"),
                "Italian" => include_str!("../../../assets/localization/Italian.xml"),
                "Japanese" => include_str!("../../../assets/localization/Japanese.xml"),
                "Korean" => include_str!("../../../assets/localization/Korean.xml"),
                "Polish" => include_str!("../../../assets/localization/Polish.xml"),
                "Portuguese" => include_str!("../../../assets/localization/Portuguese.xml"),
                "Russian" => include_str!("../../../assets/localization/Russian.xml"),
                "Slovak" => include_str!("../../../assets/localization/Slovak.xml"),
                "Spanish" => include_str!("../../../assets/localization/Spanish.xml"),
                "Turkish" => include_str!("../../../assets/localization/Turkish.xml"),
                "Ukrainian" => include_str!("../../../assets/localization/Ukrainian.xml"),
                _ => return None,
            };
            Some((lang, text))
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct UiStrings {
    map: LangMap,
}

impl UiStrings {
    #[must_use]
    pub fn load() -> UiStrings {
        let mut map = LangMap::new();
        for (lang, text) in ui_sources() {
            map.insert(lang, parse_table(text.as_bytes()));
        }
        UiStrings { map }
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
        let mut out = raw.replace("''", "'");
        for (i, arg) in args.iter().enumerate() {
            out = out.replace(&format!("{{{i}}}"), arg);
        }
        out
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
    }
}
