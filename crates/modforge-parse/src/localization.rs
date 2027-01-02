//! Localization tables: `<Table><Row><Cell>key</Cell><Cell/><Cell>text</Cell>`
//! (or the legacy two-cell `key`, `text` rows) for both game paks and the bundled UI translations.

use crate::language::Language;
use crate::paths::child_dirs_ci;
use crate::util::{escape_xml_into, write_xml, FastSet};
use crate::xml::parse;
use crate::xml::trivia::TypedTrivia;
use crate::xml::XmlNode;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::path::Path;

pub type LangMap = BTreeMap<Language, IndexMap<String, String>>;

#[must_use]
pub fn parse_table(bytes: &[u8]) -> IndexMap<String, String> {
    let Some(root) = parse(bytes) else {
        return IndexMap::new();
    };
    let mut out = IndexMap::with_capacity(root.children.len());
    // Consume the DOM: cell text moves into the map
    // instead of cloning every value (tens of thousands
    // of rows per language).
    for row in root
        .children
        .into_iter()
        .filter(|r| r.tag.eq_ignore_ascii_case("Row"))
    {
        // Key is the first Cell, value the third; legacy
        // two-cell rows (`key`, `value`) take the second.
        let mut cells = row
            .children
            .into_iter()
            .filter(|c| c.tag.eq_ignore_ascii_case("Cell"));
        let (Some(mut key_cell), Some(mut second)) = (cells.next(), cells.next()) else {
            continue;
        };
        let mut value_cell = cells.next().unwrap_or_else(|| std::mem::take(&mut second));
        let key = key_cell.text.trim();
        if !key.is_empty() {
            // empty values are kept: a mod may blank a game string
            let key = if key.len() == key_cell.text.len() {
                std::mem::take(&mut key_cell.text)
            } else {
                key.to_owned()
            };
            out.insert(key, std::mem::take(&mut value_cell.text));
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
pub fn table_file_rank(name: &str) -> u8 {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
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
        let parsed = parse_table(data);
        map.reserve(parsed.len());
        for (key, value) in parsed {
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
    // Keys only: values are never materialized into a map.
    // A key repeated within one file is not a duplicate
    // here (parse_table dedupes it into one entry), so
    // each file's keys dedupe before the cross-file check.
    let mut seen: FastSet<String> = FastSet::default();
    for data in entries {
        let Some(root) = parse(data) else {
            continue;
        };
        let mut file_keys: FastSet<&str> = FastSet::default();
        for row in root
            .children
            .iter()
            .filter(|r| r.tag.eq_ignore_ascii_case("Row"))
        {
            let mut cells = row
                .children
                .iter()
                .filter(|c| c.tag.eq_ignore_ascii_case("Cell"));
            let (Some(key_cell), Some(_second)) = (cells.next(), cells.next()) else {
                continue;
            };
            let key = key_cell.text.trim();
            if key.is_empty() || !file_keys.insert(key) {
                continue;
            }
            if !seen.insert(key.to_owned()) {
                return true;
            }
        }
    }
    false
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
    // Key escaped once into a reused scratch, emitted twice.
    // Exact historical bytes: a string with no `&<>"'` is
    // emitted raw (literal newline/tab included); one with
    // any of them goes through escape_xml_into, which also
    // entity-escapes `\n\r\t`. Do not "fix" either side.
    let mut key_scratch = String::new();
    for (key, value) in sorted {
        key_scratch.clear();
        escape_table_text(&mut key_scratch, key);
        out.push_str("  <Row>\n    <Cell>");
        out.push_str(&key_scratch);
        out.push_str("</Cell>\n    <Cell>");
        out.push_str(&key_scratch);
        out.push_str("</Cell>\n    <Cell>");
        escape_table_text(&mut out, value);
        out.push_str("</Cell>\n  </Row>\n");
    }
    out.push_str("</Table>");
    out
}

/// `render_table`'s historical escaping (see there).
fn escape_table_text(out: &mut String, text: &str) {
    if text.contains(['&', '<', '>', '"', '\'']) {
        escape_xml_into(out, text);
    } else {
        out.push_str(text);
    }
}

/// Entries as editable table XML, in entry order (the
/// Lang editor's text mode; `render_table` sorts for
/// export, an editor buffer must not reorder under the
/// user's cursor).
#[must_use]
pub fn render_table_entries<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let entries: Vec<(&str, &str)> = entries.into_iter().collect();
    let mut out = String::with_capacity(
        entries
            .iter()
            .map(|(k, v)| k.len() * 2 + v.len() + 64)
            .sum::<usize>()
            + 16,
    );
    out.push_str("<Table>\n");
    // Key escaped once into a reused scratch, emitted twice.
    // Full escape_xml_into semantics here (unlike
    // render_table): `\n\r\t` become character references.
    let mut key_scratch = String::new();
    for (key, value) in entries {
        key_scratch.clear();
        escape_xml_into(&mut key_scratch, key);
        out.push_str("  <Row>\n    <Cell>");
        out.push_str(&key_scratch);
        out.push_str("</Cell>\n    <Cell>");
        out.push_str(&key_scratch);
        out.push_str("</Cell>\n    <Cell>");
        escape_xml_into(&mut out, value);
        out.push_str("</Cell>\n  </Row>\n");
    }
    out.push_str("</Table>\n");
    out
}

/// Text-editor parse of table XML back into ordered
/// entries: detailed errors, wrong root/row shape named,
/// duplicate or empty keys rejected (export dedupes by
/// key, so a duplicate typed here would silently lose
/// one value), lossy shapes as warnings.
pub type TableEntriesParse =
    Result<(Vec<(String, String)>, Vec<String>), crate::xml::XmlParseError>;

pub fn parse_table_entries_detailed(text: &str) -> TableEntriesParse {
    let (root, shapes) = crate::xml::parse_str_detailed_lossy(text)?;
    if !root.tag.eq_ignore_ascii_case("Table") {
        return Err(crate::xml::XmlParseError::at_root(
            text,
            format!("expected root element <Table>, found <{}>", root.tag),
        ));
    }
    // Layout whitespace between Row/Cell elements is not
    // a loss here: cell values keep their exact text.
    let warnings: Vec<String> = shapes
        .iter()
        .filter(|shape| {
            !matches!(
                shape,
                crate::xml::LossyShape::Bom
                    | crate::xml::LossyShape::Crlf
                    | crate::xml::LossyShape::TextWhitespace(_)
            )
        })
        .map(crate::xml::LossyShape::describe)
        .collect();
    let mut entries: Vec<(String, String)> = Vec::with_capacity(root.children.len());
    // O(n) duplicate check; the error still names the
    // first duplicate in file order.
    let mut seen: FastSet<String> = FastSet::default();
    seen.reserve(root.children.len());
    for mut row in root.children {
        if !row.tag.eq_ignore_ascii_case("Row") {
            return Err(crate::xml::XmlParseError::at_root(
                text,
                format!("expected <Row> inside <Table>, found <{}>", row.tag),
            ));
        }
        // Iterator cells, no per-row Vec: count + first/last.
        let child_count = row.children.len();
        let mut cell_count = 0usize;
        let mut key = String::new();
        let mut value = String::new();
        for cell in row
            .children
            .iter_mut()
            .filter(|c| c.tag.eq_ignore_ascii_case("Cell"))
        {
            if cell_count == 0 {
                cell.text.trim().clone_into(&mut key);
            }
            value = std::mem::take(&mut cell.text);
            cell_count += 1;
        }
        if !matches!(cell_count, 2 | 3) || child_count != cell_count {
            return Err(crate::xml::XmlParseError::at_root(
                text,
                "each <Row> needs three <Cell> elements (key, key, value) or the legacy two (key, value)"
                    .to_owned(),
            ));
        }
        if key.is_empty() {
            return Err(crate::xml::XmlParseError::at_root(
                text,
                "localization key must not be empty".to_owned(),
            ));
        }
        if !seen.insert(key.clone()) {
            return Err(crate::xml::XmlParseError::at_root(
                text,
                format!("duplicate localization key `{key}`"),
            ));
        }
        entries.push((key, value));
    }
    Ok((entries, warnings))
}

pub fn write_table(entries: &IndexMap<String, String>, path: &Path) -> crate::error::Result<()> {
    write_xml(&render_table(entries), path)
}

/// Stage-4 edited save through a single-source backing:
/// only edited rows are rewritten in the source document
/// — comments, row order, the unused second cell, extra
/// cells, row/table attributes, non-row children and
/// encoding survive; added keys append, deleted rows are
/// removed (their comments stay, per the trivia tree's
/// attachment rules), duplicate rows for one key all take
/// the edited value. `None` = the backing does not
/// account for `entries` (blank/whitespace-padded keys,
/// non-`<Table>` root, sync/verify failure): the caller
/// writes the canonical sorted table and the stage-1
/// lossy warnings apply — never a silent drop.
#[must_use]
pub fn render_table_trivia(
    trivia: &TypedTrivia,
    entries: &IndexMap<String, String>,
) -> Option<Vec<u8>> {
    if entries
        .keys()
        .any(|key| key.trim() != key || key.is_empty())
    {
        return None;
    }
    let baseline = trivia.projection()?;
    if !baseline.tag.eq_ignore_ascii_case("Table") {
        return None;
    }
    // Last authored value per key (the one the merged
    // map carries unedited): when the model value still
    // equals it, every row for the key stays verbatim,
    // duplicate rows included — rewriting them all to
    // the last value would change an unedited document.
    let mut last_authored: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for row in &baseline.children {
        if !row.tag.eq_ignore_ascii_case("Row") {
            continue;
        }
        let cells: Vec<&XmlNode> = row
            .children
            .iter()
            .filter(|c| c.tag.eq_ignore_ascii_case("Cell"))
            .collect();
        if cells.len() < 2 {
            continue;
        }
        let key = cells[0].text.trim();
        if key.is_empty() {
            continue;
        }
        let value = if cells.len() >= 3 { cells[2] } else { cells[1] };
        last_authored.insert(key.to_owned(), value.text.trim().to_owned());
    }
    let mut current = baseline;
    // Tag casing for appended rows follows the first
    // authored row; canonical otherwise.
    let mut row_tag = "Row".to_owned();
    let mut cell_tag = "Cell".to_owned();
    let mut seen: FastSet<&str> = FastSet::default();
    current.children.retain_mut(|row| {
        if !row.tag.eq_ignore_ascii_case("Row") {
            return true; // non-row content, verbatim
        }
        row_tag.clone_from(&row.tag);
        // Cell ordinal -> child index (non-Cell children
        // of a row are carried verbatim).
        let cells: Vec<usize> = row
            .children
            .iter()
            .enumerate()
            .filter(|(_, c)| c.tag.eq_ignore_ascii_case("Cell"))
            .map(|(i, _)| i)
            .collect();
        if let Some(&first) = cells.first() {
            cell_tag.clone_from(&row.children[first].tag);
        }
        if cells.len() < 2 {
            return true; // unused shape, verbatim
        }
        let key = row.children[cells[0]].text.trim().to_owned();
        if key.is_empty() {
            return true; // unused shape, verbatim
        }
        let Some((model_key, value)) = entries.get_key_value(&key) else {
            return false; // deleted key: row goes, comment stays
        };
        seen.insert(model_key.as_str());
        if last_authored.get(&key).map(String::as_str) != Some(value.trim()) {
            let value_idx = if cells.len() >= 3 { cells[2] } else { cells[1] };
            row.children[value_idx].text.clone_from(value);
        }
        true
    });
    for (key, value) in entries {
        if !seen.contains(key.as_str()) {
            let mut row = XmlNode::new(&row_tag);
            for text in [key, key, value] {
                let mut cell = XmlNode::new(&cell_tag);
                cell.text.clone_from(text);
                row.children.push(cell);
            }
            current.children.push(row);
        }
    }
    let want: BTreeMap<&str, &str> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    trivia
        .render_exact(&current, |text| {
            parse_table(text.as_bytes())
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<BTreeMap<_, _>>()
                == want
        })
        .map(|(_, bytes)| bytes)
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

/// Language a `<identity>_xml[.pak]` name belongs to, any
/// spelling: canonical stem, lowercase, or an alias
/// (`chinese_simplified_xml.pak`, `Magyar_xml/`) — identity
/// is the language, not the authored casing.
fn lang_xml_identity(name: &str, pak: bool) -> Option<Language> {
    let stem = if pak {
        name.get(..name.len().checked_sub(4)?).filter(|_| {
            name.get(name.len() - 4..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(".pak"))
        })?
    } else {
        name
    };
    let base = stem.get(..stem.len().checked_sub(4)?).filter(|_| {
        stem.get(stem.len() - 4..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("_xml"))
    })?;
    Language::from_any(base)
}

/// Every `<Language>_xml.pak` under `dir`, any casing or
/// alias spelling of folder or file name
/// (`localization/english_xml.pak`,
/// `Localization/ENGLISH_XML.PAK`,
/// `chinese_simplified_xml.pak` — all valid input, the
/// language identity is canonical regardless), canonical
/// spelling first. Case-variant duplicates on a
/// case-sensitive filesystem all load and merge; picking
/// one spelling would silently drop the other's keys.
#[must_use]
pub fn loc_paks(dir: &Path, lang: Language) -> Vec<std::path::PathBuf> {
    let want = format!("{}_xml.pak", lang.pak_stem());
    let mut paks = loc_entries(dir, lang, true);
    // Canonical spelling first, then path order.
    paks.sort_by(|a, b| {
        let rank = |p: &std::path::PathBuf| {
            usize::from(p.file_name().is_none_or(|n| n.to_string_lossy() != want))
        };
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });
    paks
}

/// Loose `<Language>_xml/` source folders under `dir`, any
/// casing or alias spelling (the official-tool source
/// shape validate already reads keys from).
#[must_use]
pub fn loc_loose_folders(dir: &Path, lang: Language) -> Vec<std::path::PathBuf> {
    let mut folders = loc_entries(dir, lang, false);
    folders.sort();
    folders
}

/// Shared discovery: `<Language>_xml.pak` files (`pak`) or
/// `<Language>_xml/` folders under every case-variant
/// `Localization/` root, unsorted (callers own the order).
fn loc_entries(dir: &Path, lang: Language, pak: bool) -> Vec<std::path::PathBuf> {
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    for root in child_dirs_ci(dir, "Localization") {
        if let Ok(rd) = std::fs::read_dir(&root) {
            out.extend(rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| {
                (if pak { p.is_file() } else { p.is_dir() })
                    && p.file_name()
                        .is_some_and(|n| lang_xml_identity(&n.to_string_lossy(), pak) == Some(lang))
            }));
        }
    }
    out
}

/// One language's table from `<dir>/Localization/`:
/// `<Language>_xml.pak` entries plus loose
/// `<Language>_xml/*.xml`, every casing merged (loose
/// first — it is the editable source; canonical pak
/// spelling before case variants). Keys dedupe by the
/// usual table priority. `None` when nothing readable
/// defines a key.
#[must_use]
pub fn load_one_language(game_dir: &str, lang: Language) -> Option<IndexMap<String, String>> {
    load_one_language_impl(game_dir, lang, false).map(|(map, _)| map)
}

/// [`load_one_language`] plus the stage-4 trivia backing
/// when exactly one source table contributes every key
/// (the mod-load path; game languages load without a
/// backing — tens of thousands of rows each, and the
/// game table is never rewritten). Keys merged from
/// several files have no single source document to
/// patch: no backing, canonical generated table, and
/// the stage-1 lossy warnings say so.
#[must_use]
pub fn load_one_language_with_trivia(
    game_dir: &str,
    lang: Language,
) -> Option<(IndexMap<String, String>, Option<TypedTrivia>)> {
    load_one_language_impl(game_dir, lang, true)
}

/// Every language of a mod folder, with single-source
/// trivia backings where they exist (see
/// [`load_one_language_with_trivia`]).
#[must_use]
pub fn load_localizations_with_trivia(dir: &str) -> (LangMap, BTreeMap<Language, TypedTrivia>) {
    let mut maps = LangMap::new();
    let mut backings = BTreeMap::new();
    if dir.trim().is_empty() {
        return (maps, backings);
    }
    for lang in Language::valid() {
        if let Some((map, trivia)) = load_one_language_with_trivia(dir, lang) {
            maps.insert(lang, map);
            if let Some(trivia) = trivia {
                backings.insert(lang, trivia);
            }
        }
    }
    (maps, backings)
}

fn load_one_language_impl(
    game_dir: &str,
    lang: Language,
    with_trivia: bool,
) -> Option<(IndexMap<String, String>, Option<TypedTrivia>)> {
    let dir = Path::new(game_dir);
    let mut owned: Vec<(String, Vec<u8>)> = Vec::new();
    for folder in loc_loose_folders(dir, lang) {
        let mut files = Vec::new();
        crate::pak::collect_files(&folder, &mut files);
        files.sort();
        for file in files {
            if !crate::util::ends_with_ignore_case(&file.to_string_lossy(), ".xml") {
                continue;
            }
            if let (Ok(rel), Ok(data)) = (file.strip_prefix(&folder), std::fs::read(&file)) {
                owned.push((crate::util::slash_path(rel), data));
            }
        }
    }
    for pak in loc_paks(dir, lang) {
        if let Ok(entries) = crate::pak::read_entries(&pak) {
            owned.extend(entries.into_iter().map(|e| (e.name, e.data)));
        }
    }
    // Parse each source once (the merge and the
    // single-source backing check share the maps), in
    // merge_table_entries' priority order.
    let mut parsed: Vec<(&str, &[u8], IndexMap<String, String>)> = owned
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice(), parse_table(data)))
        .collect();
    parsed.sort_by_cached_key(|(name, _, _)| (table_file_rank(name), *name));
    let mut map = IndexMap::new();
    for (_, _, table) in &parsed {
        map.reserve(table.len());
        for (key, value) in table {
            map.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    if map.is_empty() {
        return None;
    }
    let trivia = with_trivia
        .then(|| {
            let mut contributors = parsed.iter().filter(|(_, _, table)| !table.is_empty());
            let (_, data, table) = contributors.next()?;
            if contributors.next().is_some() || *table != map {
                return None;
            }
            let trivia = TypedTrivia::parse_bytes_exact(data)?;
            // The projection must account for the model: a
            // <Table> root whose rows re-render to the same
            // map (forgiving-loader-only shapes refuse here
            // and fall back canonical with warnings).
            render_table_trivia(&trivia, &map).map(|_| trivia)
        })
        .flatten();
    Some((map, trivia))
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

    /// Configured language (non-blank) -> English -> the
    /// key itself: the one lookup `get`/`get_ref` share.
    fn raw<'a>(&'a self, lang: Language, key: &'a str) -> &'a str {
        self.map
            .get(&lang)
            .and_then(|m| m.get(key))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.map.get(&Language::ENGLISH).and_then(|m| m.get(key)))
            .map_or(key, String::as_str)
    }

    /// Configured language -> English -> raw key. `{0}`/`{1}` substitution
    /// like Java `MessageFormat` (without its whitespace collapsing).
    #[must_use]
    pub fn get(&self, lang: Language, key: &str, args: &[&str]) -> String {
        if key.trim().is_empty() {
            return args.join(" ");
        }
        let raw = self.raw(lang, key);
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
    #[must_use]
    pub fn get_ref<'a>(&'a self, lang: Language, key: &'a str) -> std::borrow::Cow<'a, str> {
        if key.trim().is_empty() {
            return std::borrow::Cow::Borrowed("");
        }
        let raw = self.raw(lang, key);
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
mod tests;
