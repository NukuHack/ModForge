use crate::error::Result;
use crate::model::{AttrValue, Attribute, ItemEntry, ItemPath, ModData, ModItem, TableTrivia};
use crate::pak::{map_entries_parallel_budget, safe_join};
use crate::paths::existing_child_ci;
use crate::storm::Storm;
use crate::util::{
    mod_xml_file, os_string, random_string, stem_of, write_xml, XmlFileNaming, STORM_HEADER,
};
use crate::xml::trivia::TypedTrivia;
use crate::xml::{clean_node, parse, XmlNode};
use indexmap::IndexMap;
use std::path::{Path, PathBuf};

/// Paks that cannot contain item tables. Scripts.pak is *not* here:
/// its table-shaped XML loads like any other pak (the entry filter
/// below keeps the thousands of dialogue/AI files out).
const IGNORED_PAKS: &[&str] = &["animations.pak", "sounds.pak", "shaders.pak"];

/// Whether unknown table element types become generic items (mod
/// data) or are skipped (base-game load) — was an `include_generic`
/// bool threaded through the loaders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GenericItems {
    Include,
    Skip,
}

// ── Item loading ──────────────────────────────────────────────────────────

fn item_from_element(
    element: &XmlNode,
    entry: &'static ItemEntry,
    source_path: &ItemPath,
    preserve_children: bool,
) -> ModItem {
    // Tree rows always keep children; flat rows keep them too
    // on the mod load (preserve_children), so an unknown child
    // of a known row is not lost on export. The base-game
    // load skips them (read-only reference data, and the
    // streaming parser does not collect them).
    let keep_children = entry.is_tree || preserve_children;
    let mut attributes: Vec<Attribute> = Vec::with_capacity(
        element.attrs.len()
            + if keep_children {
                element.children.len()
            } else {
                0
            },
    );
    attributes.extend(element.attrs.iter().map(|(n, v)| Attribute::create(n, v)));
    if keep_children {
        attributes.extend(tree_child_attributes(element));
    }
    ModItem::with_attributes(entry, entry.id_of(element), *source_path, attributes)
}

/// One item as editable XML text: the single row element
/// (file-handler items: the whole document root), or the
/// STORM document for storm items. The path prefix is not
/// part of the row XML and stays owned by the form field.
#[must_use]
pub fn item_to_xml_text(item: &ModItem) -> String {
    if let Some(storm) = item.storm() {
        return storm.serialize();
    }
    let mut text = item_element(item).render(0);
    text.push('\n');
    text
}

/// Successful text-mode parse: the item plus lossy-shape
/// warnings to show before the user switches back/saves
/// (comments, mixed text, root text — never silent).
#[derive(Debug)]
pub struct ItemTextParse {
    pub item: ModItem,
    pub warnings: Vec<String>,
}

/// Why text-mode XML cannot become this item. The message
/// is display-ready (line/column included for parse
/// failures); the editor keeps the text intact on error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemTextError(pub String);

impl std::fmt::Display for ItemTextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ItemTextError {}

/// Successful multi-row parse (merge manual editor):
/// every row the text held, plus lossy-shape warnings.
#[derive(Debug)]
pub struct ItemsTextParse {
    pub items: Vec<ModItem>,
    pub warnings: Vec<String>,
}

/// Parse text-mode XML back into an item of `template`'s
/// kind, keeping its entry and path (prefix included).
/// The id comes from the XML id attribute(s) — editing it
/// in text renames the row. Root tag must stay the entry's
/// `xml_obj_name`: export renders that name regardless, so
/// a renamed root would silently vanish.
pub fn item_from_xml_text(
    text: &str,
    template: &ModItem,
) -> std::result::Result<ItemTextParse, ItemTextError> {
    let parsed = items_from_xml_text(text, template)?;
    if parsed.items.len() != 1 {
        return Err(ItemTextError(format!(
            "expected one <{}> row, found {} rows",
            template.entry.xml_obj_name,
            parsed.items.len()
        )));
    }
    let item = parsed
        .items
        .into_iter()
        .next()
        .expect("one item checked above");
    Ok(ItemTextParse {
        item,
        warnings: parsed.warnings,
    })
}

/// Parse manual merged-result text into rows of
/// `template`'s kind. Accepted shapes, all meaning "these
/// rows ship": one row element, a fragment of sibling
/// rows (no single root — mod a's row plus mod b's row),
/// the table group (`<perks>…</perks>`), or a whole
/// `<database>` document holding that group. Every row
/// must carry the entry's tag and id attribute(s); the
/// error names the offending row instead of a bare reject.
pub fn items_from_xml_text(
    text: &str,
    template: &ModItem,
) -> std::result::Result<ItemsTextParse, ItemTextError> {
    let mut warnings = crate::xml::text_edit_warnings(text);
    if template.is_storm() {
        let root =
            crate::xml::parse_str_detailed(text).map_err(|e| ItemTextError(e.to_string()))?;
        if let Some(warning) = crate::xml::root_text_warning(&root) {
            warnings.push(warning);
        }
        if !root.tag.eq_ignore_ascii_case("storm") {
            return Err(ItemTextError(
                crate::xml::XmlParseError::at_root(
                    text,
                    format!("expected root element <storm>, found <{}>", root.tag),
                )
                .to_string(),
            ));
        }
        let mut item = template.clone();
        let mut storm = Storm::from_root(&root);
        storm.attach_trivia_str(text);
        if storm.preserves_trivia() {
            warnings.clear();
        }
        item.body = crate::model::ItemBody::Storm(storm);
        return Ok(ItemsTextParse {
            items: vec![item],
            warnings,
        });
    }
    let entry = template.entry;
    let rows: Vec<XmlNode> = match crate::xml::parse_str_detailed(text) {
        Ok(root) => {
            if let Some(warning) = crate::xml::root_text_warning(&root) {
                warnings.push(warning);
            }
            if root.tag == entry.xml_obj_name {
                vec![root]
            } else if root.tag == entry.parent_name {
                root.children
            } else if root.tag.eq_ignore_ascii_case("database") {
                let groups: Vec<&XmlNode> = root
                    .children
                    .iter()
                    .filter(|c| c.tag == entry.parent_name)
                    .collect();
                if groups.is_empty() {
                    return Err(ItemTextError(format!(
                        "no <{}> group in the <database> document: expected <{}> rows",
                        entry.parent_name, entry.xml_obj_name
                    )));
                }
                groups.iter().flat_map(|g| g.children.clone()).collect()
            } else {
                return Err(ItemTextError(
                    crate::xml::XmlParseError::at_root(
                        text,
                        format!(
                            "expected <{}> row(s), a <{}> group, or <database>, found <{}>",
                            entry.xml_obj_name, entry.parent_name, root.tag
                        ),
                    )
                    .to_string(),
                ));
            }
        }
        // Not one document: a sibling-row fragment, or a
        // genuine typo — parse_fragment tells them apart.
        Err(single) => crate::xml::parse_fragment(text).map_err(|fragment| {
            ItemTextError(format!(
                "not a <{}> row, <{}> group, or sibling-row fragment: {fragment} (as one document: {single})",
                entry.xml_obj_name, entry.parent_name
            ))
        })?,
    };
    if rows.is_empty() {
        return Err(ItemTextError(format!(
            "no <{}> rows in the manual text",
            entry.xml_obj_name
        )));
    }
    let mut items = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        items.push(row_from_element(text, row, i + 1, template)?);
    }
    Ok(ItemsTextParse { items, warnings })
}

/// One validated row element -> item (tag + id checked,
/// id recomputed from the typed attributes so item.id
/// and the XML id cannot desync).
fn row_from_element(
    text: &str,
    row: &XmlNode,
    position: usize,
    template: &ModItem,
) -> std::result::Result<ModItem, ItemTextError> {
    let entry = template.entry;
    if row.tag != entry.xml_obj_name {
        return Err(ItemTextError(format!(
            "row {position}: expected <{}>, found <{}>",
            entry.xml_obj_name, row.tag
        )));
    }
    for key in entry.id_keys() {
        match row.attr(key) {
            None => {
                return Err(ItemTextError(
                    crate::xml::XmlParseError::at_root(
                        text,
                        format!(
                            "row {position}: missing id attribute `{key}` on <{}>",
                            row.tag
                        ),
                    )
                    .to_string(),
                ));
            }
            Some(value) if value.trim().is_empty() => {
                return Err(ItemTextError(
                    crate::xml::XmlParseError::at_root(
                        text,
                        format!("row {position}: id attribute `{key}` must not be empty"),
                    )
                    .to_string(),
                ));
            }
            Some(_) => {}
        }
    }
    // Trim layout whitespace from text nodes like the
    // streaming load does, or every indented child would
    // read as changed (same_content) after a mode switch.
    let row = clean_node(row);
    // preserve_children: unknown children of a flat row are
    // data the user just typed — carry them like the mod
    // load does, never drop them at the mode switch.
    let mut item = item_from_element(&row, entry, &template.path, true);
    item.id = entry
        .id_keys()
        .map(|key| {
            item.find_attr_exact(key)
                .map_or_else(String::new, Attribute::serialize)
        })
        .collect::<Vec<_>>()
        .join("+");
    Ok(item)
}

/// Child names with `[i]` suffixes on duplicate sibling tags.
fn indexed_child_names(children: &[XmlNode]) -> Vec<String> {
    // Small sibling lists (the common case) count linearly instead
    // of building a hash map; wide lists use one map holding
    // (total, seen-so-far) instead of two.
    if children.len() <= 8 {
        let mut seen: Vec<(&str, usize)> = Vec::new();
        return children
            .iter()
            .map(|child| {
                let total = children.iter().filter(|c| c.tag == child.tag).count();
                if total == 1 {
                    child.tag.clone()
                } else {
                    let idx = if let Some(idx) = seen.iter().position(|(t, _)| *t == child.tag) {
                        idx
                    } else {
                        seen.push((child.tag.as_str(), 0));
                        seen.len() - 1
                    };
                    let name = format!("{}[{}]", child.tag, seen[idx].1);
                    seen[idx].1 += 1;
                    name
                }
            })
            .collect();
    }
    let mut counts: crate::util::FastIndexMap<&str, (usize, usize)> =
        crate::util::FastIndexMap::default();
    for child in children {
        counts.entry(child.tag.as_str()).or_default().0 += 1;
    }
    children
        .iter()
        .map(|child| {
            let (total, seen) = counts.entry(child.tag.as_str()).or_default();
            if *total == 1 {
                child.tag.clone()
            } else {
                let name = format!("{}[{}]", child.tag, *seen);
                *seen += 1;
                name
            }
        })
        .collect()
}

fn tree_child_attributes(element: &XmlNode) -> Vec<Attribute> {
    element
        .children
        .iter()
        .zip(indexed_child_names(&element.children))
        .map(|(child, name)| Attribute {
            name: crate::model::intern(&name),
            value: AttrValue::XmlNode(index_tree_node(child, name)),
        })
        .collect()
}

/// Apply `[i]` suffixes to duplicate sibling tags, recursively.
fn index_tree_node(node: &XmlNode, tag: String) -> XmlNode {
    XmlNode {
        tag,
        attrs: node.attrs.clone(),
        children: node
            .children
            .iter()
            .zip(indexed_child_names(&node.children))
            .map(|(child, name)| index_tree_node(child, name))
            .collect(),
        text: node.text.clone(),
    }
}

fn strip_index(tag: &str) -> &str {
    tag.split('[').next().unwrap_or(tag)
}

fn deindex_tree_node(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: strip_index(&node.tag).to_owned(),
        attrs: node.attrs.clone(),
        children: node.children.iter().map(deindex_tree_node).collect(),
        text: node.text.clone(),
    }
}

/// Generic entry for a table element type `ModForge` has no dedicated model
/// for (roadmap "tables not yet covered"): attributes + child tree are
/// preserved, so the row is viewable/editable and round-trips on export.
/// Strings are leaked once per distinct (tag, parent, file, id key).
fn generic_entry(
    tag: &str,
    parent: &str,
    file_stem: &str,
    element: &XmlNode,
) -> &'static ItemEntry {
    use crate::util::FastMap;
    use std::sync::{Mutex, OnceLock};
    // A guid attribute is the row identity when present:
    // combat action tables key rows by mn_fragment_guid
    // (unique per row), while their first *id attribute
    // (action_type_id) is shared by dozens of distinct rows
    // and would collapse them into one item.
    let id_key = element
        .attrs
        .iter()
        .map(|(n, _)| n.as_str())
        .find(|n| {
            n.is_ascii()
                && (n.eq_ignore_ascii_case("guid")
                    || crate::util::ends_with_ignore_case(n, "_guid"))
        })
        .or_else(|| {
            element
                .attrs
                .iter()
                .map(|(n, _)| n.as_str())
                .find(|n| n.is_ascii() && crate::util::ends_with_ignore_case(n, "id"))
        })
        .or_else(|| element.attrs.first().map(|(n, _)| n.as_str()))
        .unwrap_or("name")
        .to_owned();
    // Keyed by interned strings: no formatted key allocation per
    // generic row, and the entry reuses the same interned copies.
    // The entry itself is leaked once per distinct kind: items hold
    // `&'static ItemEntry` and outlive the parse (and the mod), so a
    // lifetime here would infect ModItem and everything above it.
    type Key = (&'static str, &'static str, &'static str, &'static str);
    static CACHE: OnceLock<Mutex<FastMap<Key, &'static ItemEntry>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(FastMap::default()));
    let key: Key = (
        crate::model::intern(tag),
        crate::model::intern(parent),
        crate::model::intern(file_stem),
        crate::model::intern(&id_key),
    );
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(e) = cache.get(&key) {
        return e;
    }
    let entry: &'static ItemEntry = Box::leak(Box::new(ItemEntry {
        class: key.0,
        id_key: key.3,
        file_name: key.2,
        xml_obj_name: key.0,
        parent_name: key.1,
        table_version: "1",
        show_in_display: true,
        is_tree: true,
    }));
    cache.insert(key, entry);
    entry
}

/// Counted warning for dropped empty-id template rows:
/// one wording for load, merge and export, so the drop is
/// never silent and never spams per row.
#[must_use]
pub fn template_rows_warning(count: usize) -> Option<String> {
    (count > 0).then(|| {
        format!(
            "{count} empty-id template row{} ignored (official-tool placeholders with no identity; not merged or exported)",
            if count == 1 { "" } else { "s" }
        )
    })
}

/// Parse one XML table document into items. Unknown table element types
/// become generic items under [`GenericItems::Include`] (mod data; base-game load
/// skips them to keep startup/memory bounded). Returns how
/// many empty-id template placeholder rows were dropped
/// (see [`ModItem::has_empty_identity`]) so callers can
/// warn counted instead of dropping silently.
pub fn read_items_from_xml(bytes: &[u8], source_path: &str, sink: &mut Vec<ModItem>) -> usize {
    if let Some(root) = parse(bytes) {
        // No dedupe: duplicate class+id rows in a mod table
        // are data (export keeps them in _dup paks), not
        // noise to drop on load. Empty-id template rows are
        // the exception: placeholders, never data.
        return read_items_from_root(
            &root,
            &ItemPath::parse(source_path),
            sink,
            GenericItems::Include,
        );
    }
    0
}

/// Drop exact duplicates (class, id, path), first occurrence
/// wins, order preserved. Borrowed keys + FxHash: the old
/// per-file and per-merge `IndexSet<(_, String, _)>` cloned
/// every id twice and hashed with SipHash.
pub(super) fn dedupe_items(items: Vec<ModItem>) -> Vec<ModItem> {
    let mut seen: crate::util::FastSet<(&str, &str, ItemPath)> =
        crate::util::FastSet::with_capacity_and_hasher(items.len(), Default::default());
    let mut keep = vec![false; items.len()];
    for (i, item) in items.iter().enumerate() {
        keep[i] = seen.insert((item.entry.class, item.id.as_str(), item.path));
    }
    items
        .into_iter()
        .zip(keep)
        .filter_map(|(item, keep)| keep.then_some(item))
        .collect()
}

/// Item count for scan classification: exactly
/// `read_items_from_root(.., GenericItems::Include)`
/// followed by `dedupe_items`, counted from identities
/// alone — building every `ModItem` (attributes, tree
/// children) just to count was the scan hot path on
/// table files. Whole-file storm/file-handler roots
/// count one (their identity is synthesized, never
/// empty); empty-identity template rows count zero.
pub(super) fn count_items_in_root(root: &XmlNode, source_path: &ItemPath) -> usize {
    if let Some(entry) = ItemEntry::by_xml_obj_name(&root.tag) {
        if entry.is_storm() || entry.is_file_handler() {
            return 1;
        }
        return usize::from(!crate::model::empty_identity_id(&entry.id_of(root)));
    }
    if root.tag != "database"
        && !crate::util::contains_ignore_case(source_path.inner(), "libs/tables/")
        && !crate::util::contains_ignore_case(source_path.inner(), "libs/storm/")
    {
        return 0;
    }
    let file_stem = source_path
        .inner()
        .rsplit('/')
        .next()
        .unwrap_or_else(|| source_path.inner())
        .trim_end_matches(".xml")
        .split("__")
        .next()
        .unwrap_or("table")
        .to_owned();
    let mut seen: crate::util::FastSet<(&str, String)> = crate::util::FastSet::default();
    for table in &root.children {
        for element in &table.children {
            let entry = match ItemEntry::by_xml_obj_name(&element.tag) {
                Some(e) => e,
                None => generic_entry(&element.tag, &table.tag, &file_stem, element),
            };
            let id = entry.id_of(element);
            if entry.is_file_handler() || !crate::model::empty_identity_id(&id) {
                seen.insert((entry.class, id));
            }
        }
    }
    seen.len()
}

/// Returns the empty-id template rows dropped.
pub(super) fn read_items_from_root(
    root: &XmlNode,
    source_path: &ItemPath,
    sink: &mut Vec<ModItem>,
    generic: GenericItems,
) -> usize {
    let mut templates = 0usize;
    if let Some(entry) = ItemEntry::by_xml_obj_name(&root.tag) {
        // whole file is one item
        let mut item = if entry.is_storm() {
            ModItem::new_storm(
                entry,
                format!("storm_{}", random_string(8)),
                *source_path,
                Storm::from_root(root),
            )
        } else if entry.is_file_handler() {
            // weapon classes: Java dropped attributes and could not write
            // them back; keep attributes and children (tree
            // attributes) so they round-trip.
            let mut item = item_from_element(root, entry, source_path, true);
            let root_id = entry.id_of(root);
            item.id = if root_id.trim_matches('+').is_empty() {
                format!("storm_{}", random_string(8))
            } else {
                root_id
            };
            item
        } else {
            item_from_element(root, entry, source_path, generic == GenericItems::Include)
        };
        item.path = *source_path;
        if item.has_empty_identity() {
            return 1;
        }
        sink.push(item);
        return 0;
    }
    // Only table-shaped documents become rows on the mod
    // load: a `database` root, or XML under Libs/Tables /
    // Libs/Storm. Everything else — actionmap profiles
    // (Libs/Config), UI layouts, Skald/prefab documents —
    // is a file the game loads by exact path and root, not
    // a table: treating its elements as generic rows made
    // export regenerate it as a `database` patch file under
    // a `__<mod>` name (splitting duplicate-looking ids
    // into `_dup` paks), so e.g. a keybind profile vanished
    // from the path its Lua loads it from. Such files stay
    // unrepresented and export carries them verbatim.
    // The base-game load (Skip) keeps registered rows
    // wherever they live; generic rows are already skipped
    // there.
    if generic == GenericItems::Include
        && root.tag != "database"
        && !crate::util::contains_ignore_case(source_path.inner(), "libs/tables/")
        && !crate::util::contains_ignore_case(source_path.inner(), "libs/storm/")
    {
        return 0;
    }
    let file_stem = source_path
        .inner()
        .rsplit('/')
        .next()
        .unwrap_or_else(|| source_path.inner())
        .trim_end_matches(".xml")
        .split("__")
        .next()
        .unwrap_or("table")
        .to_owned();
    for table in &root.children {
        for element in &table.children {
            let entry = match ItemEntry::by_xml_obj_name(&element.tag) {
                Some(e) => e,
                None if generic == GenericItems::Include => {
                    generic_entry(&element.tag, &table.tag, &file_stem, element)
                }
                None => continue,
            };
            let item = item_from_element(
                element,
                entry,
                source_path,
                generic == GenericItems::Include,
            );
            if item.has_empty_identity() {
                templates += 1;
            } else {
                sink.push(item);
            }
        }
    }
    templates
}

/// Streaming base-game table parse: quick-xml events straight
/// to items, no `XmlNode` tree for the document (each tag and
/// attribute name was allocated, then thrown away after
/// interning). Only for the base-game load (`GenericItems::Skip`
/// under libs/tables|libs/storm); editors/Files/mod load keep
/// the tree parser. `None` = fall back to the tree parser
/// (root is itself an item, UTF-16, malformed, too deep) —
/// output must be identical either way (equivalence test).
fn read_table_items_streaming(bytes: &[u8], source_path: &ItemPath) -> Option<Vec<ModItem>> {
    use quick_xml::events::Event;
    let text = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => std::str::from_utf8(rest).ok()?,
        None if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) => {
            return None;
        }
        None => std::str::from_utf8(bytes).ok()?,
    };
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut root_seen = false;
    // Current row being collected: (entry, attrs, tree stack).
    // Tree rows build their subtree; flat rows skip theirs.
    let mut row: Option<(&'static ItemEntry, String, Vec<Attribute>, Vec<XmlNode>)> = None;
    let mut row_depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth > 256 {
                    return None;
                }
                if !root_seen {
                    root_seen = true;
                    if ItemEntry::by_xml_obj_name(e.name().as_ref()).is_some() {
                        return None; // whole file is one item: tree path
                    }
                    continue;
                }
                if let Some((_, _, _, stack)) = &mut row {
                    if !stack.is_empty() {
                        stack.push(stream_node(&e)?);
                    }
                    continue;
                }
                if depth == 3 {
                    row = start_row(&e)?;
                    row_depth = depth;
                }
            }
            Ok(Event::Empty(e)) => {
                if !root_seen {
                    root_seen = true;
                    if ItemEntry::by_xml_obj_name(e.name().as_ref()).is_some() {
                        return None;
                    }
                    continue;
                }
                if let Some((_, _, _, stack)) = &mut row {
                    if !stack.is_empty() {
                        let node = stream_node(&e)?;
                        stack.last_mut()?.children.push(node);
                    }
                    continue;
                }
                if depth == 2
                    && let Some((entry, id, attrs, _)) = start_row(&e)?
                    && !crate::model::empty_identity_id(&id)
                {
                    items.push(ModItem::with_attributes(entry, id, *source_path, attrs));
                }
            }
            Ok(Event::End(_)) => {
                if depth == 0 {
                    return None;
                }
                if let Some((entry, id, attrs, stack)) = &mut row
                    && depth >= row_depth
                {
                    if stack.len() > 1 {
                        let node = stack.pop()?;
                        stack.last_mut()?.children.push(node);
                        depth -= 1;
                        continue;
                    }
                    // Row closes: tree rows get child attributes.
                    let mut attrs = std::mem::take(attrs);
                    if entry.is_tree {
                        let root = stack.pop()?;
                        attrs.extend(tree_child_attributes(&root));
                    }
                    let entry = *entry;
                    let id = std::mem::take(id);
                    row = None;
                    if !crate::model::empty_identity_id(&id) {
                        items.push(ModItem::with_attributes(entry, id, *source_path, attrs));
                    }
                }
                depth -= 1;
            }
            Ok(Event::Text(e)) => {
                if let Some((_, _, _, stack)) = &mut row
                    && let Some(top) = stack.last_mut()
                {
                    top.text
                        .push_str(&e.xml_content(quick_xml::XmlVersion::Implicit1_0));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some((_, _, _, stack)) = &mut row
                    && let Some(top) = stack.last_mut()
                {
                    let name: &str = &e;
                    const ENTITIES: &[(&str, char)] = &[
                        ("lt", '<'),
                        ("gt", '>'),
                        ("amp", '&'),
                        ("quot", '"'),
                        ("apos", '\''),
                        ("nbsp", ' '),
                    ];
                    if let Some(ch) = ENTITIES
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, ch)| *ch)
                        .or_else(|| e.resolve_char_ref().ok().flatten())
                    {
                        top.text.push(ch);
                    } else {
                        use std::fmt::Write as _;
                        let _ = write!(top.text, "&{name};");
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if let Some((_, _, _, stack)) = &mut row
                    && let Some(top) = stack.last_mut()
                {
                    top.text.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    (depth == 0 && root_seen).then_some(items)
}

fn stream_node(e: &quick_xml::events::BytesStart) -> Option<XmlNode> {
    let mut node = XmlNode::new(e.name().as_ref().to_owned());
    for attr in e.attributes() {
        let attr = attr.ok()?;
        node.attrs.push((
            attr.key.as_ref().to_owned(),
            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()?
                .into_owned(),
        ));
    }
    Some(node)
}

/// Begin a row element; `None` outer = malformed (fall back),
/// inner `None` = unregistered row, skipped like the tree path
/// under `GenericItems::Skip`.
#[allow(
    clippy::type_complexity,
    reason = "row state tuple, local to streaming parser"
)]
fn start_row(
    e: &quick_xml::events::BytesStart,
) -> Option<Option<(&'static ItemEntry, String, Vec<Attribute>, Vec<XmlNode>)>> {
    let Some(entry) = ItemEntry::by_xml_obj_name(e.name().as_ref()) else {
        return Some(None);
    };
    let mut attrs = Vec::new();
    let mut raw: Vec<(&'static str, String)> = Vec::new();
    for attr in e.attributes() {
        let attr = attr.ok()?;
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()?;
        if entry.id_keys().any(|k| k == attr.key.as_ref()) {
            raw.push((
                crate::model::intern(attr.key.as_ref()),
                value.clone().into_owned(),
            ));
        }
        // Attribute::create interns the borrowed name: no
        // per-row name allocation survives.
        attrs.push(Attribute::create(attr.key.as_ref(), &value));
    }
    // Raw id text, exactly like ItemEntry::id_of on the tree
    // path (typed conversion must not rewrite "007" to "7").
    let id = entry
        .id_keys()
        .map(|key| {
            raw.iter()
                .find(|(n, _)| *n == key)
                .map_or("", |(_, v)| v.as_str())
        })
        .collect::<Vec<_>>()
        .join("+");
    let stack = if entry.is_tree {
        vec![stream_node(e)?]
    } else {
        Vec::new()
    };
    Some(Some((entry, id, attrs, stack)))
}

/// Load items from every non-ignored `.pak` directly inside `data_dir`.
#[must_use]
pub fn load_items(data_dir: &Path) -> Vec<ModItem> {
    load_items_counted(data_dir).0
}

/// [`load_items`] plus how many pak entries were skipped
/// unreadable/oversized — an incomplete mod load must be
/// visible before export prunes the previously-good pak —
/// and how many empty-id template rows were dropped.
#[must_use]
pub fn load_items_counted(data_dir: &Path) -> (Vec<ModItem>, usize, usize) {
    let (items, skipped, templates, _) = load_items_inner(data_dir, GenericItems::Include);
    (items, skipped, templates)
}

/// [`load_items_counted`] plus the per-source-file table
/// trivia backings (round-trip stage 4) for the mod
/// load; other callers' pools are read-only or merged,
/// where a backing would not survive honestly.
pub(super) fn load_items_counted_with_trivia(
    data_dir: &Path,
) -> (Vec<ModItem>, usize, usize, Vec<TableTrivia>) {
    load_items_inner(data_dir, GenericItems::Include)
}

/// Directory entries as sorted paths (empty when unreadable).
pub(super) fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

pub(super) fn load_items_inner(
    data_dir: &Path,
    generic: GenericItems,
) -> (Vec<ModItem>, usize, usize, Vec<TableTrivia>) {
    let paks: Vec<PathBuf> = sorted_dir_entries(data_dir)
        .into_iter()
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy());
            p.is_file()
                && name.as_deref().is_some_and(|name| {
                    crate::util::ends_with_ignore_case(name, ".pak")
                        && !IGNORED_PAKS
                            .iter()
                            .any(|ignored| name.eq_ignore_ascii_case(ignored))
                })
        })
        .collect();
    // Biggest pak first (slot index keeps merge order
    // deterministic): Tables.pak dominates, starting it last
    // left cores idle at the tail. Work order is by size,
    // result order stays the sorted-name order.
    let mut order: Vec<usize> = (0..paks.len()).collect();
    // Cached key: sort_by_key re-runs the key fn per comparison,
    // i.e. a metadata syscall per comparison, not per pak.
    order.sort_by_cached_key(|&i| {
        std::cmp::Reverse(std::fs::metadata(&paks[i]).map_or(0, |m| m.len()))
    });
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    // Outer x inner thread budget: two pak workers, each with
    // cores/2 entry workers. Literal cores/outer with outer =
    // cores would give the dominant pak one thread; two outer
    // keeps the biggest paks (started first) fed.
    let outer = cores.min(2).min(paks.len().max(1));
    let inner_budget = (cores / outer.max(1)).max(1);
    // Panic policy Resume: a parser panic is a bug to
    // surface, as the hand-rolled pool did via join_worker.
    let parts: Vec<(Vec<ModItem>, usize, usize, Vec<TableTrivia>)> = crate::util::parallel_slots(
        &order,
        outer,
        crate::util::PanicPolicy::Resume,
        |pak_index| {
            let budget = if outer <= 1 { cores } else { inner_budget };
            load_pak_items(&paks[pak_index], generic, budget)
        },
    )
    .into_iter()
    .map(|part| part.expect("Resume policy: no slot is dropped"))
    .collect();
    let skipped = parts.iter().map(|(_, n, _, _)| n).sum();
    let templates = parts.iter().map(|(_, _, n, _)| n).sum();
    let mut backings = Vec::new();
    let mut item_parts = Vec::with_capacity(parts.len());
    for (items, _, _, trivia) in parts {
        item_parts.push(items);
        backings.extend(trivia);
    }
    (
        merge_item_parts(item_parts, generic == GenericItems::Skip),
        skipped,
        templates,
        backings,
    )
}

/// Merge per-pak/per-entry item lists in order, dropping exact
/// duplicates. Capacities are reserved up front: at base-game
/// scale the merge Vec/set otherwise regrow through ~73k rows.
fn merge_item_parts(parts: Vec<Vec<ModItem>>, dedupe: bool) -> Vec<ModItem> {
    let total: usize = parts.iter().map(Vec::len).sum();
    let mut items = Vec::with_capacity(total);
    for part in parts {
        items.extend(part);
    }
    // Base-game load dedupes; mod load keeps duplicate rows.
    if dedupe {
        dedupe_items(items)
    } else {
        items
    }
}

/// Base-game entry filter: only XML that can hold registered table
/// rows. Decompressing+parsing every XML in every pak (UI layouts,
/// materials, dialogue, AI) and discarding the generic rows was most
/// of the minute-long startup. Mods keep the unfiltered load.
fn base_game_table_entry(name: &str) -> bool {
    if !crate::util::ends_with_ignore_case(name, ".xml") {
        return false;
    }
    if crate::util::contains_ignore_case(name, "libs/tables/")
        || crate::util::contains_ignore_case(name, "libs/storm/")
    {
        return true;
    }
    // Registered file stems, lowercased once: the old code
    // lowercased the whole entry path and linearly scanned all
    // 185 registry entries for every XML name in every pak.
    static STEMS: std::sync::OnceLock<crate::util::FastSet<String>> = std::sync::OnceLock::new();
    let stems = STEMS.get_or_init(|| {
        ItemEntry::all()
            .iter()
            .map(|entry| entry.file_name.to_ascii_lowercase())
            .collect()
    });
    // Case-insensitive lookup without allocating a lowercased
    // stem per entry name: stems are short ASCII, scan the set
    // only on the (rare) mixed-case path.
    let stem = stem_of(name);
    if stem.bytes().all(|b| !b.is_ascii_uppercase()) {
        stems.contains(stem)
    } else {
        stems.iter().any(|s| s.eq_ignore_ascii_case(stem))
    }
}

/// Items from one pak only (pak merge's per-pak source
/// pool), plus skipped unreadable/oversized entries and
/// dropped empty-id template rows.
#[must_use]
pub fn load_pak_items_counted(pak: &Path) -> (Vec<ModItem>, usize, usize) {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let (items, skipped, templates, _) = load_pak_items(pak, GenericItems::Include, cores);
    (items, skipped, templates)
}

/// Trivia backing for one table-shaped source file, when
/// the strict tree accepts it and its projection is
/// exactly the semantic root the rows came from (the
/// stage-4 gate; forgiving-loader-only shapes get no
/// backing and keep the canonical writer + warnings).
fn table_trivia_for(
    data: &[u8],
    root: &XmlNode,
    source: &ItemPath,
    items: &[ModItem],
) -> Option<TableTrivia> {
    if items.is_empty() {
        return None;
    }
    let table_shaped = root.tag == "database"
        || crate::util::contains_ignore_case(source.inner(), "libs/tables/")
        || crate::util::contains_ignore_case(source.inner(), "libs/storm/");
    // A lone registered row root stages wrapped in a
    // group; only database/group documents and whole-file
    // handlers patch in place.
    let whole_file = ItemEntry::by_xml_obj_name(&root.tag)
        .is_some_and(|entry| entry.is_file_handler() && !entry.is_storm());
    if !table_shaped && !whole_file {
        return None;
    }
    if ItemEntry::by_xml_obj_name(&root.tag)
        .is_some_and(|entry| !entry.is_file_handler() || entry.is_storm())
    {
        return None;
    }
    let trivia = TypedTrivia::parse_bytes_exact(data)?;
    let clean = clean_node(root);
    trivia
        .doc()
        .root()
        .is_some_and(|doc_root| doc_root.projection_eq(&clean))
        .then_some(TableTrivia {
            source: *source,
            trivia,
        })
}

/// Parse one pak's XML tables: decompress+parse fused in parallel
/// across cores, merged in entry order.
fn load_pak_items(
    pak: &Path,
    generic: GenericItems,
    budget: usize,
) -> (Vec<ModItem>, usize, usize, Vec<TableTrivia>) {
    let pak_name = os_string(pak.file_name());
    let (parts, skipped) = map_entries_parallel_budget(
        pak,
        |n| {
            if generic == GenericItems::Include {
                crate::util::ends_with_ignore_case(n, ".xml")
            } else {
                base_game_table_entry(n)
            }
        },
        |name, data| {
            let source = ItemPath::new(Some(&pak_name), name);
            // Base-game table files stream; everything else
            // (mod load, file-handler roots) uses the tree.
            if generic == GenericItems::Skip
                && (crate::util::contains_ignore_case(name, "libs/tables/")
                    || crate::util::contains_ignore_case(name, "libs/storm/"))
                && let Some(items) = read_table_items_streaming(data, &source)
            {
                // Streaming drops template rows uncounted:
                // base-game load, no warning surface.
                return (items, 0, None);
            }
            let mut items = Vec::new();
            let mut backing = None;
            let templates = match parse(data) {
                Some(root) => {
                    let templates = read_items_from_root(&root, &source, &mut items, generic);
                    if generic == GenericItems::Include {
                        // STORM documents carry their own
                        // backing; table files get a
                        // per-file exact backing.
                        for item in &mut items {
                            if let Some(storm) = item.storm_mut() {
                                storm.attach_trivia_bytes(data);
                            }
                        }
                        backing = table_trivia_for(data, &root, &source, &items);
                    }
                    templates
                }
                None => 0,
            };
            (items, templates, backing)
        },
        budget,
    );
    let templates = parts.iter().map(|(_, n, _)| n).sum();
    let mut backings = Vec::new();
    let mut item_parts = Vec::with_capacity(parts.len());
    for (items, _, backing) in parts {
        item_parts.push(items);
        backings.extend(backing);
    }
    (
        merge_item_parts(item_parts, generic == GenericItems::Skip),
        skipped,
        templates,
        backings,
    )
}

/// Deep-copy an item into another mod (path filename becomes base form).
#[must_use]
pub fn deep_copy_item(src: &ModItem, target_mod: &ModData) -> ModItem {
    let inner = src.path.inner();
    let (parent, name) = inner
        .rfind('/')
        .map_or((None, inner), |i| (Some(&inner[..i]), &inner[i + 1..]));
    let xml_file = mod_xml_file(name, &target_mod.id, XmlFileNaming::Base);
    let new_inner = match parent {
        Some(p) => format!("{p}/{xml_file}"),
        None => xml_file,
    };
    let mut copy = src.clone();
    copy.path = src.path.with_inner(&new_inner);
    copy
}

// ── Item writing / export staging ─────────────────────────────────────────

/// Export pak stem for an item/icon: vanilla origin paks keep
/// their name (conflicts stay readable); anything else — a
/// source mod's pak carried through a merge — consolidates
/// into `<modid>.pak` instead of recreating every source pak.
#[must_use]
pub fn export_stem(item_path: &ItemPath, mod_id: &str) -> String {
    match item_path.pak_stem() {
        // Vanilla origin paks keep their name, in canonical
        // casing (`tables.pak` exports as `Tables.pak`).
        Some(stem) if crate::paths::canonical_pak_stem(stem).is_some() => {
            crate::paths::canonical_pak_stem(stem)
                .expect("checked is_some")
                .to_owned()
        }
        Some(stem)
            if stem == mod_id
                || stem
                    .strip_prefix(mod_id)
                    .is_some_and(|rest| rest.starts_with("_dup")) =>
        {
            stem.to_owned()
        }
        _ => mod_id.to_owned(),
    }
}

/// Stem as it lands on disk: destination pak and staging
/// folder share this name, so both sanitize the same way.
pub(super) fn sanitize_stem(stem: &str) -> String {
    stem.chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect()
}

/// Staging path for an item/icon path under a known mod
/// folder (the loaded source folder, which an edited modid
/// must not orphan): `_stage/<pakStem>/<dir>/<file>`.
#[must_use]
pub fn output_file_in(folder: &Path, item_path: &ItemPath, mod_id: &str) -> PathBuf {
    let pak_stem = export_stem(item_path, mod_id);
    let inner = item_path.inner();
    let (dir_suffix, file_name) = inner
        .rfind('/')
        .map_or(("", inner), |i| (&inner[..i], &inner[i + 1..]));
    let file_name = if file_name.trim().is_empty() {
        "apple.txt"
    } else {
        file_name
    };
    // entry names come from pak files: never let them escape _stage
    let safe_stem = sanitize_stem(&pak_stem);
    let stage = existing_child_ci(folder, "Data")
        .join("_stage")
        .join(safe_stem);
    // Canonical casing for known segments (`libs/tables` ->
    // `Libs/Tables`), not just a capital first letter.
    let inner = crate::paths::canonical_inner_path(&if dir_suffix.is_empty() {
        file_name.to_owned()
    } else {
        format!("{dir_suffix}/{file_name}")
    });
    safe_join(&stage, &inner).unwrap_or_else(|| stage.join("apple.txt"))
}

fn item_element(item: &ModItem) -> XmlNode {
    let mut el = XmlNode::new(item.entry.xml_obj_name);
    for attr in item.attributes() {
        match &attr.value {
            AttrValue::XmlNode(node) => {
                let mut child = deindex_tree_node(node);
                strip_index(attr.name).clone_into(&mut child.tag);
                el.children.push(child);
            }
            _ => el.attrs.push((attr.name.to_owned(), attr.serialize())),
        }
    }
    el
}

/// The `<old>` of a `storm__<old>.xml` file name, when the
/// shape matches exactly (other storm file names — contexts
/// files, `my__custom_storm.xml` — are not the patch shape
/// the game loads by modid).
pub fn storm_patch_suffix(file_name: &str) -> Option<&str> {
    let stem = file_name
        .get(..file_name.len().checked_sub(4)?)
        .filter(|_| crate::util::ends_with_ignore_case(file_name, ".xml"))?;
    let (base, suffix) = stem.split_once("__")?;
    (base.eq_ignore_ascii_case("storm") && !suffix.is_empty()).then_some(suffix)
}

/// Old storm suffixes being renamed away for `mod_id`: every
/// `storm__<old>.xml` item whose suffix is not the current
/// modid. The game only loads `storm__<modid>.xml` (same
/// `__<modid>` rule as patch tables/localization, game log
/// 2026-12-24), so export renames that outer file only:
/// the contexts source it points at, the `<source path>`
/// reference and rule names inside stay exactly as
/// authored (renaming inner files would only create edge
/// cases).
pub(super) fn storm_rename_olds<'a>(
    items: impl Iterator<Item = &'a ModItem>,
    mod_id: &str,
) -> Vec<String> {
    let mut olds: Vec<String> = Vec::new();
    for item in items.filter(|item| item.entry.is_storm()) {
        let file_name = item
            .path
            .inner()
            .rsplit('/')
            .next()
            .unwrap_or_else(|| item.path.inner());
        if let Some(old) = storm_patch_suffix(file_name)
            && !old.eq_ignore_ascii_case(mod_id)
            && !olds.iter().any(|o| o.eq_ignore_ascii_case(old))
        {
            olds.push(old.to_owned());
        }
    }
    olds
}

/// Staging file name for a storm item under the rename:
/// only `storm__<old>.xml` takes the modid; contexts files
/// and every other storm file keep their origin name.
fn storm_output_name(item: &ModItem, olds: &[String], mod_id: &str) -> String {
    let inner = item.path.inner().replace('\\', "/");
    let file_name = inner.rsplit('/').next().unwrap_or(&inner);
    if storm_patch_suffix(file_name)
        .is_some_and(|old| olds.iter().any(|o| o.eq_ignore_ascii_case(old)))
    {
        return format!("storm__{mod_id}.xml");
    }
    file_name.to_owned()
}

/// Merge storm documents that rename onto one staging file
/// (a merged mod holding several `storm__<source>.xml`):
/// sections union, exact duplicates kept once, so renaming
/// cannot silently drop a source's tasks/rules.
fn merge_storms(storms: &[Storm]) -> Storm {
    let mut out = storms.first().cloned().unwrap_or_default();
    for storm in &storms[1.min(storms.len())..] {
        if out.category.is_none() {
            out.category.clone_from(&storm.category);
        }
        for path in &storm.common_sources {
            if !out.common_sources.contains(path) {
                out.common_sources.push(path.clone());
            }
        }
        for (dst, src) in [
            (&mut out.custom_selectors, &storm.custom_selectors),
            (&mut out.custom_operations, &storm.custom_operations),
            (&mut out.tasks, &storm.tasks),
        ] {
            for node in src {
                if !dst.contains(node) {
                    dst.push(node.clone());
                }
            }
        }
        for rule in &storm.rules {
            if !out.rules.contains(rule) {
                out.rules.push(rule.clone());
            }
        }
        for attr in &storm.extra.attrs {
            if !out.extra.attrs.contains(attr) {
                out.extra.attrs.push(attr.clone());
            }
        }
        for (dst, src) in [
            (&mut out.extra.sections, &storm.extra.sections),
            (&mut out.extra.common, &storm.extra.common),
            (&mut out.extra.tasks, &storm.extra.tasks),
            (&mut out.extra.rules, &storm.extra.rules),
        ] {
            for node in src {
                if !dst.contains(node) {
                    dst.push(node.clone());
                }
            }
        }
    }
    out
}

fn write_file_handler_item(
    game_dir: &str,
    mod_data: &ModData,
    item: &ModItem,
    storm: Option<&Storm>,
    olds: &[String],
    remap: &std::collections::HashMap<String, String>,
) -> Result<()> {
    let entry = item.entry;
    // keep origin filename (storm patch/contexts rename aside)
    let base = output_file_in(&mod_data.folder_in(game_dir), &item.path, &mod_data.id);
    let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
    let file_name = Path::new(item.path_without_prefix())
        .file_name()
        .map_or_else(
            || format!("{}.xml", entry.file_name),
            |n| n.to_string_lossy().into_owned(),
        );
    let out = if entry.is_storm() {
        parent.join(storm_output_name(item, olds, &mod_data.id))
    } else {
        parent.join(mod_xml_file(&file_name, &mod_data.id, XmlFileNaming::Base))
    };
    let out = remap_stage_path(&out, remap);
    // Trivia-carried documents write their patched
    // original bytes (declaration/doctype/encoding as
    // authored, no canonical header or ASCII escaping
    // on top); canonical fallback keeps the header form.
    if entry.is_storm()
        && let Some(bytes) = storm.and_then(Storm::trivia_document_bytes)
    {
        return crate::util::write_atomic(&out, &bytes);
    }
    if !entry.is_storm()
        && let Some(backing) = mod_data
            .table_trivia
            .iter()
            .find(|backing| backing.source == item.path)
    {
        let current = item_element(item);
        if let Some((_, bytes)) = backing.trivia.render_exact(&current, |text| {
            crate::xml::parse_str(text)
                .is_some_and(|root| clean_node(&root) == clean_node(&current))
        }) {
            return crate::util::write_atomic(&out, &bytes);
        }
    }
    let body = if entry.is_storm() {
        storm.map_or_else(|| Storm::default().serialize(), Storm::serialize)
    } else {
        item_element(item).render(0)
    };
    let doc = format!("{STORM_HEADER}\n{}", crate::util::to_us_ascii(&body));
    write_xml(&doc, &out)
}

/// Staging file a table row is written to.
pub(super) fn table_output_file(game_dir: &str, mod_data: &ModData, item: &ModItem) -> PathBuf {
    let base = output_file_in(&mod_data.folder_in(game_dir), &item.path, &mod_data.id);
    let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
    parent.join(mod_xml_file(
        item.entry.file_name,
        &mod_data.id,
        XmlFileNaming::ModSuffixed,
    ))
}

/// Row element for export through a trivia backing:
/// attributes the typed model did not change keep their
/// authored spelling verbatim (`1.50`, ` 007 `, list
/// spacing — typed-normalized equality decides), edited
/// attributes take the model value, unchanged child
/// subtrees keep the baseline node, row text (no model
/// slot) survives.
fn patched_row_element(baseline: &XmlNode, item: &ModItem) -> XmlNode {
    let mut el = XmlNode::new(item.entry.xml_obj_name);
    el.text.clone_from(&baseline.text);
    for attr in item.attributes() {
        if let AttrValue::XmlNode(node) = &attr.value {
            let mut child = deindex_tree_node(node);
            strip_index(attr.name).clone_into(&mut child.tag);
            let verbatim = baseline
                .children
                .iter()
                .find(|candidate| candidate.tag == child.tag && *candidate == &clean_node(&child))
                .cloned();
            el.children.push(verbatim.unwrap_or(child));
        } else {
            let value = baseline
                .attr(attr.name)
                .filter(|authored| {
                    Attribute::create(attr.name, authored).serialize() == attr.serialize()
                })
                .map_or_else(|| attr.serialize(), str::to_owned);
            el.attrs.push((attr.name.to_owned(), value));
        }
    }
    el
}

/// `(class, id)` a baseline table slot loaded as: the
/// registered entry for its tag, else the generic-row
/// identity rule `generic_entry` uses (guid, then `*id`,
/// then first attribute).
fn slot_identity(child: &XmlNode) -> (String, String) {
    if let Some(entry) = ItemEntry::by_xml_obj_name(&child.tag) {
        return (entry.class.to_owned(), entry.id_of(child));
    }
    let id_key = child
        .attrs
        .iter()
        .map(|(name, _)| name.as_str())
        .find(|name| {
            name.is_ascii()
                && (name.eq_ignore_ascii_case("guid")
                    || crate::util::ends_with_ignore_case(name, "_guid"))
        })
        .or_else(|| {
            child
                .attrs
                .iter()
                .map(|(name, _)| name.as_str())
                .find(|name| name.is_ascii() && crate::util::ends_with_ignore_case(name, "id"))
        })
        .or_else(|| child.attrs.first().map(|(name, _)| name.as_str()))
        .unwrap_or("name");
    (
        child.tag.clone(),
        child.attr(id_key).unwrap_or_default().to_owned(),
    )
}

/// Whether every pool row from `source` stages to `out`
/// (duplicate-id extras split to `_dup` paks and
/// empty-id templates never stage; both are accounted,
/// not blockers). A source row staging elsewhere means
/// the file splits across outputs: no single-file
/// trivia render.
fn source_stages_single(
    mod_data: &ModData,
    game_dir: &str,
    source: ItemPath,
    out: &Path,
    rows: &[&ModItem],
) -> bool {
    mod_data
        .items
        .iter()
        .filter(|item| item.path == source && !item.entry.is_file_handler())
        .all(|item| {
            item.has_empty_identity()
                || table_output_file(game_dir, mod_data, item) == out
                    && (rows.iter().any(|row| std::ptr::eq(*row, item))
                        || rows
                            .iter()
                            .any(|row| row.entry.class == item.entry.class && row.id == item.id))
        })
}

/// Edited table file through its source trivia backing
/// (round-trip stage 4), when `rows` all came from one
/// source file that stages to this one output: root and
/// group attributes, non-row children, comments, row
/// order and verbatim ids/numbers survive; only edited
/// rows change. Deleted/template/duplicate-extra slots
/// are removed (their comments stay), added rows append
/// to their group. `None` = canonical writer.
fn trivia_table_render(
    mod_data: &ModData,
    game_dir: &str,
    out: &Path,
    rows: &[&ModItem],
) -> Option<Vec<u8>> {
    let source = rows.first()?.path;
    if rows.iter().any(|row| row.path != source) {
        return None;
    }
    let backing = mod_data
        .table_trivia
        .iter()
        .find(|backing| backing.source == source)?;
    if !source_stages_single(mod_data, game_dir, source, out, rows) {
        return None;
    }
    let baseline = backing.trivia.projection()?;
    // Match rows to baseline slots by identity
    // occurrence; leftover slots/rows of one class pair
    // in order (an id edit keeps its slot and comments).
    type Slot = (usize, usize); // (group, child); group == usize::MAX: root is the group
    let groups: Vec<&XmlNode> = if baseline.tag == "database" {
        baseline.children.iter().collect()
    } else {
        vec![&baseline]
    };
    let mut slots: Vec<(Slot, String, String)> = Vec::new();
    for (gi, group) in groups.iter().enumerate() {
        for (ci, child) in group.children.iter().enumerate() {
            let (class, id) = slot_identity(child);
            slots.push((
                (
                    if baseline.tag == "database" {
                        gi
                    } else {
                        usize::MAX
                    },
                    ci,
                ),
                class,
                id,
            ));
        }
    }
    let mut row_for_slot: Vec<Option<usize>> = vec![None; slots.len()];
    let mut slot_for_row: Vec<Option<usize>> = vec![None; rows.len()];
    for pass in 0..2 {
        for (si, (_, class, id)) in slots.iter().enumerate() {
            if row_for_slot[si].is_some() {
                continue;
            }
            let found = rows.iter().enumerate().find(|(ri, row)| {
                slot_for_row[*ri].is_none()
                    && row.entry.class == class
                    && (pass == 1 || &row.id == id)
            });
            if let Some((ri, _)) = found {
                row_for_slot[si] = Some(ri);
                slot_for_row[ri] = Some(si);
            }
        }
    }
    // A matched row authored under the wrong group
    // stages under its registry group canonically;
    // patching it in place would keep the wrong group.
    for (si, row_index) in row_for_slot.iter().enumerate() {
        if let Some(ri) = row_index {
            let (gi, _) = slots[si].0;
            let group_tag = if gi == usize::MAX {
                baseline.tag.as_str()
            } else {
                baseline.children[gi].tag.as_str()
            };
            if group_tag != rows[*ri].entry.parent_name {
                return None;
            }
        }
    }
    let mut current = baseline.clone();
    let slot_row: std::collections::HashMap<Slot, usize> = slots
        .iter()
        .zip(&row_for_slot)
        .filter_map(|((slot, _, _), row)| row.map(|ri| (*slot, ri)))
        .collect();
    let rebuild_group = |group: &mut XmlNode, gi: usize, baseline_group: &XmlNode| {
        let mut children = Vec::with_capacity(group.children.len());
        for (ci, child) in baseline_group.children.iter().enumerate() {
            if let Some(ri) = slot_row.get(&(gi, ci)) {
                children.push(patched_row_element(child, rows[*ri]));
            }
            // Unmatched slot: deleted, template or
            // duplicate-extra row; diff sync leaves its
            // comments in place.
        }
        group.children = children;
    };
    if baseline.tag == "database" {
        for (gi, group) in current.children.iter_mut().enumerate() {
            // Leaf root children are non-row content, not
            // groups: they keep verbatim. A group with
            // children has every child accounted as a
            // slot above.
            if !baseline.children[gi].children.is_empty() {
                rebuild_group(group, gi, &baseline.children[gi]);
            }
        }
    } else {
        rebuild_group(&mut current, usize::MAX, &baseline);
    }
    // Added rows append to their group (created with the
    // registry version when the file never had it).
    for (ri, row) in rows.iter().enumerate() {
        if slot_for_row[ri].is_some() {
            continue;
        }
        if baseline.tag == "database" {
            let gi = if let Some(gi) = current
                .children
                .iter()
                .position(|group| group.tag == row.entry.parent_name)
            {
                gi
            } else {
                let mut group = XmlNode::new(row.entry.parent_name);
                group.set_attr("version", row.entry.version());
                current.children.push(group);
                current.children.len() - 1
            };
            current.children[gi].children.push(item_element(row));
        } else {
            if baseline.tag != row.entry.parent_name {
                return None;
            }
            current.children.push(item_element(row));
        }
    }
    backing
        .trivia
        .render_exact(&current, |text| {
            crate::xml::parse_str(text)
                .is_some_and(|root| clean_node(&root) == clean_node(&current))
        })
        .map(|(_, bytes)| bytes)
}

/// Inner paths (lowercase) whose regenerated entry this
/// export preserves through trivia, so the lossy-shape
/// warning scan must not claim they drop: single-file
/// table staging, trivia-carried STORM and whole-file
/// handlers. Mirrors `write_mod_items` grouping.
pub(super) fn trivia_preserved_inners(
    mod_data: &ModData,
    game_dir: &str,
) -> crate::util::FastSet<String> {
    let mut preserved = crate::util::FastSet::default();
    let mut items: Vec<&ModItem> = mod_data
        .items
        .iter()
        .filter(|item| !item.has_empty_identity())
        .collect();
    items.sort_by(|a, b| (&a.path, &a.id).cmp(&(&b.path, &b.id)));
    let mut seen: std::collections::HashMap<(PathBuf, &'static str, &str), usize> =
        std::collections::HashMap::new();
    let mut by_file: IndexMap<PathBuf, Vec<&ModItem>> = IndexMap::new();
    for item in items {
        if item.entry.is_file_handler() {
            let carried = if item.entry.is_storm() {
                item.storm().is_some_and(Storm::preserves_trivia)
            } else {
                mod_data
                    .table_trivia
                    .iter()
                    .any(|backing| backing.source == item.path)
            };
            if carried {
                preserved.insert(item.path.inner().to_lowercase());
            }
            continue;
        }
        let out = table_output_file(game_dir, mod_data, item);
        let count = seen
            .entry((out.clone(), item.entry.class, item.id.as_str()))
            .or_insert(0);
        *count += 1;
        if *count == 1 {
            by_file.entry(out).or_default().push(item);
        }
    }
    for (out, rows) in &by_file {
        let source = rows[0].path;
        if rows.iter().all(|row| row.path == source)
            && mod_data
                .table_trivia
                .iter()
                .any(|backing| backing.source == source)
            && source_stages_single(mod_data, game_dir, source, out, rows)
        {
            preserved.insert(source.inner().to_lowercase());
        }
    }
    preserved
}

/// Write all rows sharing one staging file in a single read/merge/write.
/// Per-item writing re-read, re-parsed, re-sorted and re-wrote the whole
/// file for every row — O(n^2) on a mod with thousands of rows in one
/// table.
fn write_table_file(
    out: &Path,
    items: &[&ModItem],
    mod_data: &ModData,
    game_dir: &str,
) -> Result<()> {
    // Single-source staging patches into the source
    // document (stage 4); an existing staging file means
    // another phase already wrote here, so the canonical
    // merge below owns it.
    if !out.exists()
        && let Some(bytes) = trivia_table_render(mod_data, game_dir, out, items)
    {
        return crate::util::write_atomic(out, &bytes);
    }
    let first = items[0].entry;
    // merge into existing staging file: replace same tag+id, else append
    let mut root = if out.exists() {
        std::fs::read(out)
            .ok()
            .and_then(|b| parse(&b))
            .unwrap_or_else(|| new_database(first))
    } else {
        new_database(first)
    };
    // Index existing rows by (parent, tag, id) once: scanning the
    // group per item is O(n^2) on thousand-row tables (soul, role).
    // Keys borrow the registry's &'static names: only rows in the
    // group a lookup would ask for can ever match, so other groups
    // are not indexed (and no group/tag strings are cloned per row).
    type RowIndex = IndexMap<(&'static str, &'static str), IndexMap<String, (usize, usize)>>;
    let mut index = RowIndex::new();
    for (gi, group) in root.children.iter().enumerate() {
        for (ci, child) in group.children.iter().enumerate() {
            if let Some(entry) = ItemEntry::by_xml_obj_name(&child.tag)
                && group.tag == entry.parent_name
            {
                index
                    .entry((entry.parent_name, entry.xml_obj_name))
                    .or_default()
                    .insert(entry.id_of(child), (gi, ci));
            }
        }
    }
    for item in items {
        let entry = item.entry;
        if !root.children.iter().any(|c| c.tag == entry.parent_name) {
            let mut g = XmlNode::new(entry.parent_name);
            g.set_attr("version", entry.version());
            root.children.push(g);
        }
        let Some(gi) = root
            .children
            .iter()
            .position(|c| c.tag == entry.parent_name)
        else {
            continue;
        };
        let new_el = item_element(item);
        let id_val = entry.id_of(&new_el);
        let existing = if id_val.trim_matches('+').trim().is_empty() {
            None
        } else {
            index
                .get(&(entry.parent_name, entry.xml_obj_name))
                .and_then(|rows| rows.get(&id_val))
                .copied()
        };
        if let Some((egi, ci)) = existing {
            root.children[egi].children[ci] = new_el;
        } else {
            let ci = root.children[gi].children.len();
            root.children[gi].children.push(new_el);
            index
                .entry((entry.parent_name, entry.xml_obj_name))
                .or_default()
                .insert(id_val, (gi, ci));
        }
    }
    // deterministic element order (Java: HashSet order), borrowed keys
    for group in &mut root.children {
        if let Some(entry) = items
            .iter()
            .map(|i| i.entry)
            .find(|e| e.parent_name == group.tag)
        {
            // Stable sorts compose: by id, then by tag == (tag, id)
            // order without cloning every row's tag into the key.
            group.children.sort_by_cached_key(|a| entry.id_of(a));
            group.children.sort_by(|a, b| a.tag.cmp(&b.tag));
        }
    }
    write_xml(&crate::util::to_us_ascii(&root.render(0)), out)
}

fn new_database(entry: &ItemEntry) -> XmlNode {
    let mut root = XmlNode::new("database");
    root.attrs.push((
        "xmlns:xsi".into(),
        "http://www.w3.org/2001/XMLSchema-instance".into(),
    ));
    root.attrs.push(("name".into(), "barbora".into()));
    root.attrs.push((
        "xsi:noNamespaceSchemaLocation".into(),
        "../database.xsd".into(),
    ));
    let mut group = XmlNode::new(entry.parent_name);
    group.set_attr("version", entry.version());
    root.children.push(group);
    root
}

/// Duplicate-row pak stem `<modid>_dup<N>`, zero-padded to
/// the width of the largest dup number in the batch. The
/// game opens Data paks in lexicographic order (verified in
/// nukuhack's game log, 2026-12-24: `dup10`…`dup19`, `dup2`,
/// `dup20`…), so unpadded numbers past 9 scramble the order
/// the rows were meant to apply in. Under 10 stays plain
/// (`dup2`…`dup9` already sort correctly).
pub(super) fn dup_pak_stem(mod_id: &str, n: usize, max_n: usize) -> String {
    let width = max_n.to_string().len();
    format!("{mod_id}_dup{n:0width$}")
}

/// Remap for preserved `<modid>_dup<N>` stems (a merged mod
/// keeping its source dup paks verbatim): when the largest
/// dup number — preserved or newly generated (`extra_max`) —
/// passes 9, every preserved stem renames to the zero-padded
/// form, or lexicographic pak order scrambles (`dup10`
/// before `dup2`). Empty when nothing needs padding.
pub(super) fn dup_stem_remap(
    stems: impl Iterator<Item = String>,
    mod_id: &str,
    extra_max: usize,
) -> std::collections::HashMap<String, String> {
    let mut numbered: Vec<(String, usize)> = Vec::new();
    let mut max_n = extra_max;
    for stem in stems {
        let Some(n) = stem
            .strip_prefix(mod_id)
            .and_then(|rest| rest.strip_prefix("_dup"))
            .and_then(|digits| digits.parse::<usize>().ok())
        else {
            continue;
        };
        max_n = max_n.max(n);
        if !numbered.iter().any(|(s, _)| s == &stem) {
            numbered.push((stem, n));
        }
    }
    if max_n <= 9 {
        return std::collections::HashMap::new();
    }
    numbered
        .into_iter()
        .filter_map(|(stem, n)| {
            let padded = dup_pak_stem(mod_id, n, max_n);
            (padded != stem).then_some((stem, padded))
        })
        .collect()
}

/// `stem` through a [`dup_stem_remap`] (identity if absent).
pub(super) fn remapped_stem(
    stem: String,
    remap: &std::collections::HashMap<String, String>,
) -> String {
    remap.get(&stem).cloned().unwrap_or(stem)
}

/// Rewrite the `_stage/<stem>/` component of a staging path
/// through a [`dup_stem_remap`].
pub(super) fn remap_stage_path(
    path: &Path,
    remap: &std::collections::HashMap<String, String>,
) -> PathBuf {
    if remap.is_empty() {
        return path.to_path_buf();
    }
    path.components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy();
            remap
                .get(s.as_ref())
                .map_or_else(|| c.as_os_str().to_owned(), std::ffi::OsString::from)
        })
        .collect()
}

pub fn write_mod_items(mod_data: &ModData, game_dir: &str) -> Result<()> {
    // Empty-id template placeholders never stage: in
    // memory they can only come from an editor/manual path
    // (load drops them), and staging duplicates of them
    // made the `_dup` paks that shadowed real tables.
    // Export warns counted (see export discovery).
    let mut items: Vec<&ModItem> = mod_data
        .items
        .iter()
        .filter(|item| !item.has_empty_identity())
        .collect();
    items.sort_by(|a, b| (&a.path, &a.id).cmp(&(&b.path, &b.id)));
    // group table rows by staging file (IndexMap: deterministic order)
    let mut by_file: IndexMap<PathBuf, Vec<&ModItem>> = IndexMap::new();
    // Duplicate class+id rows kept from several source mods must
    // not collapse into one patch file (write_table_file replaces
    // same tag+id): extras stage into `<modid>_dup<N>` paks.
    let mut seen: std::collections::HashMap<(PathBuf, &'static str, String), usize> =
        std::collections::HashMap::new();
    // Number every row first: dup pak names zero-pad to
    // the largest number, which is only known once all
    // duplicates are counted (see dup_pak_stem).
    let mut numbered: Vec<(&ModItem, PathBuf, usize)> = Vec::new();
    let mut max_n = 0usize;
    // Storm patch files rename to storm__<modid>.xml;
    // several sources
    // renaming onto one file merge instead of overwriting.
    let olds = storm_rename_olds(mod_data.items.iter(), &mod_data.id);
    let mut storm_groups: IndexMap<PathBuf, (usize, Vec<Storm>)> = IndexMap::new();
    let mut file_handlers: Vec<&ModItem> = Vec::new();
    for item in &items {
        let item = *item;
        if item.entry.is_file_handler() {
            if item.entry.is_storm() {
                let base = output_file_in(&mod_data.folder_in(game_dir), &item.path, &mod_data.id);
                let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
                let out = parent.join(storm_output_name(item, &olds, &mod_data.id));
                // Inner XMLs (contexts file, <source path>,
                // rule names) stay exactly as authored:
                // only the outer storm__<old> name renames.
                let storm = item.storm().cloned().unwrap_or_default();
                if let Some((_, storms)) = storm_groups.get_mut(&out) {
                    storms.push(storm);
                } else {
                    storm_groups.insert(out, (file_handlers.len(), vec![storm]));
                    file_handlers.push(item);
                }
            } else {
                file_handlers.push(item);
            }
        } else {
            let out = table_output_file(game_dir, mod_data, item);
            let n = seen
                .entry((out.clone(), item.entry.class, item.id.clone()))
                .or_insert(0);
            *n += 1;
            max_n = max_n.max(*n);
            numbered.push((item, out, *n));
        }
    }
    // Preserved source dup stems (merge keeping small_perks_dup2
    // ..dup27 verbatim) pad like generated ones past 9.
    let remap = dup_stem_remap(
        items
            .iter()
            .map(|i| export_stem(&i.path, &mod_data.id))
            .chain(
                mod_data
                    .icons()
                    .iter()
                    .map(|i| export_stem(&i.path, &mod_data.id)),
            ),
        &mod_data.id,
        max_n,
    );
    let merged: std::collections::HashMap<usize, Storm> = storm_groups
        .into_values()
        .map(|(index, storms)| (index, merge_storms(&storms)))
        .collect();
    for (index, item) in file_handlers.iter().enumerate() {
        write_file_handler_item(game_dir, mod_data, item, merged.get(&index), &olds, &remap)?;
    }
    let mut dup_items: Vec<ModItem> = Vec::new();
    for (item, out, n) in numbered {
        if n > 1 {
            let mut dup = item.clone();
            dup.path.set_pak(Some(&format!(
                "{}.pak",
                dup_pak_stem(&mod_data.id, n, max_n)
            )));
            dup_items.push(dup);
        } else {
            by_file
                .entry(remap_stage_path(&out, &remap))
                .or_default()
                .push(item);
        }
    }
    for item in &dup_items {
        by_file
            .entry(table_output_file(game_dir, mod_data, item))
            .or_default()
            .push(item);
    }
    for (out, rows) in &by_file {
        write_table_file(out, rows, mod_data, game_dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod streaming_tests;

#[cfg(test)]
mod dup_stem_tests {
    use super::dup_pak_stem;

    #[test]
    fn dup_stems_pad_only_past_single_digit() {
        // Max dup number 9: plain numbers already sort.
        assert_eq!(dup_pak_stem("small_perks", 2, 9), "small_perks_dup2");
        assert_eq!(dup_pak_stem("small_perks", 9, 9), "small_perks_dup9");
        // Boundary: dup10 would sort before dup2 unpadded.
        assert_eq!(dup_pak_stem("small_perks", 2, 10), "small_perks_dup02");
        assert_eq!(dup_pak_stem("small_perks", 10, 10), "small_perks_dup10");
        // The game-log case: 27 dups pad to width 2, so
        // lexicographic pak order is the intended order.
        let stems: Vec<String> = (2..=27)
            .map(|n| dup_pak_stem("small_perks", n, 27))
            .collect();
        let mut sorted = stems.clone();
        sorted.sort();
        assert_eq!(stems, sorted);
        assert_eq!(stems[0], "small_perks_dup02");
        assert_eq!(stems[7], "small_perks_dup09");
        assert_eq!(stems[25], "small_perks_dup27");
        // Width follows the max, however large.
        assert_eq!(dup_pak_stem("m", 2, 100), "m_dup002");
    }
}
