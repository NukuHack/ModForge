//! Application services: loading game/mod data, manifest, export pipeline,
//! icons, item checks. Ported from `backend/service/*`.

use crate::catalog::{validate_item, validate_mod, Check, Issue, ItemCatalog, Severity};
use crate::cfg::{load_game_config, load_mod_config};
use crate::error::Result;
use crate::language::Language;
use crate::localization::{
    load_game_localizations, load_localizations_for, load_one_language, write_table,
};
use crate::model::{AttrValue, Attribute, Icon, ItemEntry, ItemPath, ModData, ModItem};
use crate::mods::{export_backup, starting_inventory_read, starting_inventory_write_table};
use crate::pak::{delete_recursively, map_entries_parallel, pack_folder, safe_join};
use crate::paths::{
    icons_pak, loc_export, mod_data_dir, mod_folder, mod_local_dir, mod_staging, mods_dir,
};
use crate::storm::Storm;
use crate::user_config::UserConfig;
use crate::util::{
    capital_start, mod_xml_file, os_string, random_string, stem_of, write_xml, XmlFileNaming,
    STORM_HEADER,
};
use crate::xml::{parse, XmlNode};
use indexmap::IndexMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Paks that cannot contain item tables. Scripts.pak is *not* here:
/// its table-shaped XML loads like any other pak (the entry filter
/// below keeps the thousands of dialogue/AI files out).
const IGNORED_PAKS: &[&str] = &["animations.pak", "sounds.pak", "shaders.pak"];

/// Whether unknown table element types become generic items (mod
/// data) or are skipped (base-game load) — was an `include_generic`
/// bool threaded through the loaders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenericItems {
    Include,
    Skip,
}

// ── Item loading ──────────────────────────────────────────────────────────

fn item_from_element(
    element: &XmlNode,
    entry: &'static ItemEntry,
    source_path: &ItemPath,
) -> ModItem {
    let mut attributes: Vec<Attribute> = Vec::with_capacity(
        element.attrs.len()
            + if entry.is_tree {
                element.children.len()
            } else {
                0
            },
    );
    attributes.extend(element.attrs.iter().map(|(n, v)| Attribute::create(n, v)));
    if entry.is_tree {
        attributes.extend(tree_child_attributes(element));
    }
    ModItem::with_attributes(entry, entry.id_of(element), *source_path, attributes)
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
    let mut counts: IndexMap<&str, (usize, usize)> = IndexMap::new();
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
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    let id_key = element
        .attrs
        .iter()
        .map(|(n, _)| n.as_str())
        .find(|n| n.is_ascii() && crate::util::ends_with_ignore_case(n, "id"))
        .or_else(|| element.attrs.first().map(|(n, _)| n.as_str()))
        .unwrap_or("name")
        .to_owned();
    // Keyed by interned strings: no formatted key allocation per
    // generic row, and the entry reuses the same interned copies.
    // The entry itself is leaked once per distinct kind: items hold
    // `&'static ItemEntry` and outlive the parse (and the mod), so a
    // lifetime here would infect ModItem and everything above it.
    type Key = (&'static str, &'static str, &'static str, &'static str);
    static CACHE: OnceLock<Mutex<HashMap<Key, &'static ItemEntry>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key: Key = (
        crate::model::intern(tag),
        crate::model::intern(parent),
        crate::model::intern(file_stem),
        crate::model::intern(&id_key),
    );
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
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

/// Parse one XML table document into items. Unknown table element types
/// become generic items under [`GenericItems::Include`] (mod data; base-game load
/// skips them to keep startup/memory bounded).
pub fn read_items_from_xml(bytes: &[u8], source_path: &str, sink: &mut Vec<ModItem>) {
    let mut seen: SeenItems = sink
        .iter()
        .map(|i| (i.entry.class, i.id.clone(), i.path))
        .collect();
    if let Some(root) = parse(bytes) {
        read_items_from_root(
            &root,
            &ItemPath::parse(source_path),
            sink,
            &mut seen,
            GenericItems::Include,
        );
    }
}

type SeenItems = indexmap::IndexSet<(&'static str, String, ItemPath)>;

fn push_unique(sink: &mut Vec<ModItem>, seen: &mut SeenItems, item: ModItem) {
    // HashSet dedupe: `sink.contains` per row made loading O(n^2).
    if seen.insert((item.entry.class, item.id.clone(), item.path)) {
        sink.push(item);
    }
}

fn read_items_from_root(
    root: &XmlNode,
    source_path: &ItemPath,
    sink: &mut Vec<ModItem>,
    seen: &mut SeenItems,
    generic: GenericItems,
) {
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
            // them back; keep the attributes so they round-trip.
            let mut item = item_from_element(root, entry, source_path);
            let root_id = entry.id_of(root);
            item.id = if root_id.trim_matches('+').is_empty() {
                format!("storm_{}", random_string(8))
            } else {
                root_id
            };
            // children become tree attributes so nothing is lost
            if let Some(attrs) = item.attributes_mut() {
                attrs.extend(tree_child_attributes(root));
            }
            item
        } else {
            item_from_element(root, entry, source_path)
        };
        item.path = *source_path;
        push_unique(sink, seen, item);
        return;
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
            let item = item_from_element(element, entry, source_path);
            push_unique(sink, seen, item);
        }
    }
}

/// Load items from every non-ignored `.pak` directly inside `data_dir`.
#[must_use]
pub fn load_items(data_dir: &Path) -> Vec<ModItem> {
    load_items_inner(data_dir, GenericItems::Include)
}

/// Directory entries as sorted paths (empty when unreadable).
fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

fn load_items_inner(data_dir: &Path, generic: GenericItems) -> Vec<ModItem> {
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
    // Paks in parallel too: Tables.pak dominates, but IPL/DLC paks
    // each add their own central-directory + decompress time.
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(paks.len().max(1));
    let parts: Vec<Vec<ModItem>> = if threads <= 1 || paks.len() <= 1 {
        paks.iter()
            .map(|pak| load_pak_items(pak, generic))
            .collect()
    } else {
        let next = std::sync::atomic::AtomicUsize::new(0);
        // Workers return (slot, items) through their join handles
        // instead of writing into Mutex slots; order restored after.
        let mut done: Vec<(usize, Vec<ModItem>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    scope.spawn(|| {
                        let mut mine = Vec::new();
                        loop {
                            let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(pak) = paks.get(slot) else { break };
                            mine.push((slot, load_pak_items(pak, generic)));
                        }
                        mine
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        done.sort_by_key(|(slot, _)| *slot);
        done.into_iter().map(|(_, items)| items).collect()
    };
    merge_item_parts(parts)
}

/// Merge per-pak/per-entry item lists in order, dropping exact
/// duplicates. Capacities are reserved up front: at base-game
/// scale the merge Vec/set otherwise regrow through ~73k rows.
fn merge_item_parts(parts: Vec<Vec<ModItem>>) -> Vec<ModItem> {
    let total: usize = parts.iter().map(Vec::len).sum();
    let mut items = Vec::with_capacity(total);
    let mut seen = SeenItems::with_capacity(total);
    for part in parts {
        for item in part {
            push_unique(&mut items, &mut seen, item);
        }
    }
    items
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
    static STEMS: std::sync::OnceLock<indexmap::IndexSet<String>> = std::sync::OnceLock::new();
    let stems = STEMS.get_or_init(|| {
        ItemEntry::all()
            .iter()
            .map(|entry| entry.file_name.to_ascii_lowercase())
            .collect()
    });
    stems.contains(&stem_of(name).to_ascii_lowercase())
}

/// Parse one pak's XML tables: decompress+parse fused in parallel
/// across cores, merged in entry order.
fn load_pak_items(pak: &Path, generic: GenericItems) -> Vec<ModItem> {
    let pak_name = os_string(pak.file_name());
    let parts = map_entries_parallel(
        pak,
        |n| {
            if generic == GenericItems::Include {
                crate::util::ends_with_ignore_case(n, ".xml")
            } else {
                base_game_table_entry(n)
            }
        },
        |name, data| {
            let mut items = Vec::new();
            let mut seen = SeenItems::new();
            if let Some(root) = parse(data) {
                read_items_from_root(
                    &root,
                    &ItemPath::new(Some(&pak_name), name),
                    &mut items,
                    &mut seen,
                    generic,
                );
            }
            items
        },
    );
    merge_item_parts(parts)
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

/// Staging path for an item/icon path: `_stage/<pakStem>/<dir>/<file>`.
#[must_use]
pub fn output_file(game_dir: &str, item_path: &ItemPath, mod_id: &str) -> PathBuf {
    let pak_stem = item_path.pak_stem().unwrap_or(mod_id).to_owned();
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
    let safe_stem: String = pak_stem
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let stage = mod_staging(game_dir, mod_id).join(safe_stem);
    let inner = if dir_suffix.is_empty() {
        file_name.to_owned()
    } else {
        format!("{}/{file_name}", capital_start(dir_suffix))
    };
    safe_join(&stage, &inner).unwrap_or_else(|| stage.join("apple.txt"))
}

fn item_element(item: &ModItem) -> XmlNode {
    let mut el = XmlNode::new(item.entry.xml_obj_name);
    for attr in item.attributes() {
        match &attr.value {
            AttrValue::XmlNode(node) => {
                let mut child = deindex_tree_node(node);
                child.tag = strip_index(attr.name).to_owned();
                el.children.push(child);
            }
            _ => el.attrs.push((attr.name.to_owned(), attr.serialize())),
        }
    }
    el
}

/// US-ASCII encode like the Java transformer: non-ASCII -> numeric entities.
fn to_us_ascii(xml: &str) -> std::borrow::Cow<'_, str> {
    if xml.is_ascii() {
        return std::borrow::Cow::Borrowed(xml);
    }
    let mut out = String::with_capacity(xml.len());
    for c in xml.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let _ = write!(out, "&#{};", c as u32);
        }
    }
    std::borrow::Cow::Owned(out)
}

fn write_file_handler_item(game_dir: &str, mod_data: &ModData, item: &ModItem) -> Result<()> {
    let entry = item.entry;
    // keep origin filename
    let base = output_file(game_dir, &item.path, &mod_data.id);
    let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
    let file_name = Path::new(item.path_without_prefix())
        .file_name()
        .map_or_else(
            || format!("{}.xml", entry.file_name),
            |n| n.to_string_lossy().into_owned(),
        );
    // roadmap: STORM file names stay untouched (no __modid stripping)
    let out = if entry.is_storm() {
        parent.join(&file_name)
    } else {
        parent.join(mod_xml_file(&file_name, &mod_data.id, XmlFileNaming::Base))
    };
    let body = if entry.is_storm() {
        item.storm()
            .map_or_else(|| Storm::default().serialize(), Storm::serialize)
    } else {
        item_element(item).render(0)
    };
    let doc = format!("{STORM_HEADER}\n{}", to_us_ascii(&body));
    write_xml(&doc, &out)
}

/// Staging file a table row is written to.
fn table_output_file(game_dir: &str, mod_data: &ModData, item: &ModItem) -> PathBuf {
    let base = output_file(game_dir, &item.path, &mod_data.id);
    let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
    parent.join(mod_xml_file(
        item.entry.file_name,
        &mod_data.id,
        XmlFileNaming::ModSuffixed,
    ))
}

/// Write all rows sharing one staging file in a single read/merge/write.
/// Per-item writing re-read, re-parsed, re-sorted and re-wrote the whole
/// file for every row — O(n^2) on a mod with thousands of rows in one
/// table.
fn write_table_file(out: &Path, items: &[&ModItem]) -> Result<()> {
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
            if let Some(entry) = ItemEntry::by_xml_obj_name(&child.tag) {
                if group.tag == entry.parent_name {
                    index
                        .entry((entry.parent_name, entry.xml_obj_name))
                        .or_default()
                        .insert(entry.id_of(child), (gi, ci));
                }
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
    write_xml(&to_us_ascii(&root.render(0)), out)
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

pub fn write_mod_items(mod_data: &ModData, game_dir: &str) -> Result<()> {
    let mut items: Vec<&ModItem> = mod_data.items.iter().collect();
    items.sort_by(|a, b| (&a.path, &a.id).cmp(&(&b.path, &b.id)));
    // group table rows by staging file (IndexMap: deterministic order)
    let mut by_file: IndexMap<PathBuf, Vec<&ModItem>> = IndexMap::new();
    for item in items {
        if item.entry.is_file_handler() {
            write_file_handler_item(game_dir, mod_data, item)?;
        } else {
            by_file
                .entry(table_output_file(game_dir, mod_data, item))
                .or_default()
                .push(item);
        }
    }
    for (out, rows) in &by_file {
        write_table_file(out, rows)?;
    }
    Ok(())
}

// ── Full pak scan (`--scan-paks`) ─────────────────────────────────────────
//
// Load *every* pak under a Data/ tree (recursive — Data has folders),
// including the ones normal item loading ignores (scripts, animations,
// sounds, …), plus loose files, and report per pak what parsed and
// what did not. Obvious binary payloads (textures, images, .tbl,
// audio, meshes, …) are skipped without decompressing them but still
// counted as not parsed; everything else is really fed to a parser:
// XML/.ent through the XML parser (counting extracted items), JSON
// through serde_json, and any other text (Lua, cfg, …) through the
// text decoder with a binary sniff for unknown extensions.

/// What a parsed entry turned out to be (was a magic `&'static str`
/// kind string). Ordered for the report's `BTreeMap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanKind {
    Xml,
    Ent,
    Json,
    Lua,
    Cfg,
    Text,
}

impl ScanKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ScanKind::Xml => "xml",
            ScanKind::Ent => "ent",
            ScanKind::Json => "json",
            ScanKind::Lua => "lua",
            ScanKind::Cfg => "cfg",
            ScanKind::Text => "text",
        }
    }
}

impl std::fmt::Display for ScanKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a scan entry did not parse (was a magic reason string the
/// CLI matched with `starts_with("skipped")`). The common verdicts
/// are unit variants: a full-game scan records ~546k failures,
/// most of them `SkippedBinary`, and none of them allocates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanFailureReason {
    SkippedBinary,
    XmlParseFailed,
    NotValidText,
    BinaryContent,
    /// Detail-carrying failures (JSON error, unreadable entry/pak).
    Message(String),
}

impl ScanFailureReason {
    #[must_use]
    pub const fn is_skipped(&self) -> bool {
        matches!(self, ScanFailureReason::SkippedBinary)
    }
}

impl std::fmt::Display for ScanFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanFailureReason::SkippedBinary => f.write_str("skipped (binary/image/table)"),
            ScanFailureReason::XmlParseFailed => f.write_str("XML parse failed"),
            ScanFailureReason::NotValidText => f.write_str("not valid text"),
            ScanFailureReason::BinaryContent => f.write_str("binary content"),
            ScanFailureReason::Message(message) => f.write_str(message),
        }
    }
}

/// One file the scan could not parse (or deliberately skipped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PakScanFailure {
    pub name: String,
    pub reason: ScanFailureReason,
}

/// Per-pak (or loose-files) scan outcome.
#[derive(Debug, Clone, Default)]
pub struct PakScanReport {
    pub source: String,
    pub parsed: usize,
    /// Items extracted from parsed XML tables/documents.
    pub items: usize,
    pub by_kind: std::collections::BTreeMap<ScanKind, usize>,
    pub failed: Vec<PakScanFailure>,
}

impl PakScanReport {
    #[must_use]
    pub const fn total(&self) -> usize {
        self.parsed + self.failed.len()
    }
    fn fail(&mut self, name: &str, reason: ScanFailureReason) {
        self.failed.push(PakScanFailure {
            name: name.to_owned(),
            reason,
        });
    }
    fn record(
        &mut self,
        name: &str,
        result: std::result::Result<(ScanKind, usize), ScanFailureReason>,
    ) {
        match result {
            Ok((kind, items)) => {
                self.parsed += 1;
                self.items += items;
                *self.by_kind.entry(kind).or_default() += 1;
            }
            Err(reason) => self.fail(name, reason),
        }
    }
}

/// Totals across a whole scan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PakScanTotals {
    pub sources: usize,
    pub parsed: usize,
    pub items: usize,
    pub failed: usize,
}

const BINARY_EXTENSIONS: &[&str] = &[
    // textures / images
    "dds", "png", "jpg", "jpeg", "tga", "bmp", "webp", "gif", "ico", "tif", "tiff", "psd",
    // binary tables / data
    "tbl", "bin", "dat", "cache", "bak", // audio / video
    "ogg", "mp3", "wav", "bk2", "mp4", "webm", "usm", "fsb", "bank",
    // meshes / animation / engine binary
    "cgf", "cgfm", "cga", "cax", "chr", "skin", "anm", "caf", "dba", "mesh", "img", "swf", "gfx",
    // executables / libraries / fonts
    "exe", "dll", "so", "dylib", "ttf", "otf", "woff", "woff2",
    // level / nav / AI binary (confirmed binary content in full scan)
    "nav", "hdr", "vox", "idx", "sqcb", "tmm", "ocm", "ctc", "bai", "fubar",
    // archives inside archives
    "pak", "zip", "rar", "7z",
];

/// Extension after the last dot, `None` when there is none (was an
/// empty-string sentinel).
fn extension_of(name: &str) -> Option<&str> {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.rfind('.').filter(|&i| i > 0).map(|i| &file[i + 1..])
}

/// Obvious binary payload: skipped without decompression, still
/// counted as not parsed. Split-DDS parts (`.1`, `.2`, …, `.a`)
/// count too.
fn is_obvious_binary(name: &str) -> bool {
    let Some(ext) = extension_of(name) else {
        return false;
    };
    ext.eq_ignore_ascii_case("a")
        // split-DDS parts: .1 .2 … and alpha parts .1a .2a …
        || (!ext.is_empty()
            && ext
                .strip_suffix(['a', 'A'])
                .unwrap_or(ext)
                .bytes()
                .all(|b| b.is_ascii_digit())
            && ext.bytes().next().is_some_and(|b| b.is_ascii_digit()))
        || BINARY_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
}

fn decode_text(data: &[u8]) -> Option<String> {
    // NULs mean it was never text, whatever the extension claimed.
    crate::xml::decode_bytes(data).filter(|t| !t.contains('\0'))
}

/// Game JSON allows trailing commas (all three Animations/*.json
/// use them); strip commas directly before `]`/`}` outside strings,
/// then parse strictly.
fn parse_json_lenient(data: &[u8]) -> std::result::Result<serde_json::Value, serde_json::Error> {
    match serde_json::from_slice(data) {
        Ok(value) => Ok(value),
        Err(first) => {
            let Some(text) = decode_text(data) else {
                return Err(first);
            };
            let mut cleaned = String::with_capacity(text.len());
            let mut chars = text.chars();
            let mut in_string = false;
            let mut escaped = false;
            while let Some(c) = chars.next() {
                if in_string {
                    cleaned.push(c);
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        in_string = false;
                    }
                    continue;
                }
                match c {
                    '"' => {
                        in_string = true;
                        cleaned.push(c);
                    }
                    ',' => {
                        // look ahead past whitespace for ] or }
                        let mut lookahead = chars.clone();
                        let next = lookahead.find(|c| !c.is_whitespace());
                        if !matches!(next, Some(']' | '}')) {
                            cleaned.push(c);
                        }
                    }
                    _ => cleaned.push(c),
                }
            }
            serde_json::from_str(&cleaned)
        }
    }
}

/// Try to parse one entry. Ok((kind, items extracted)) or Err(reason).
fn classify_entry(
    name: &str,
    data: &[u8],
) -> std::result::Result<(ScanKind, usize), ScanFailureReason> {
    let raw_ext = extension_of(name).unwrap_or("");
    let ext = if raw_ext.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(raw_ext.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(raw_ext)
    };
    match ext.as_ref() {
        // .mtl material files are XML too (5k+ of them in the game)
        "xml" | "ent" | "manifest" | "ui" | "mtl" => {
            let root = parse(data).ok_or(ScanFailureReason::XmlParseFailed)?;
            let mut items = Vec::new();
            let mut seen = SeenItems::new();
            read_items_from_root(
                &root,
                &ItemPath::new(None, name),
                &mut items,
                &mut seen,
                GenericItems::Include,
            );
            Ok((
                if ext == "ent" {
                    ScanKind::Ent
                } else {
                    ScanKind::Xml
                },
                items.len(),
            ))
        }
        "json" => parse_json_lenient(data)
            .map(|_| (ScanKind::Json, 0))
            .map_err(|e| ScanFailureReason::Message(format!("JSON parse failed: {e}"))),
        "lua" => decode_text(data)
            .map(|_| (ScanKind::Lua, 0))
            .ok_or(ScanFailureReason::NotValidText),
        "cfg" | "ini" => decode_text(data)
            .map(|text| {
                let _ = crate::cfg::CfgDocument::parse(&text);
                (ScanKind::Cfg, 0)
            })
            .ok_or(ScanFailureReason::NotValidText),
        // .dtd is a DTD, not an XML document; it is plain text
        "txt" | "md" | "csv" | "tsv" | "html" | "htm" | "css" | "js" | "properties" | "log"
        | "dtd" => decode_text(data)
            .map(|_| (ScanKind::Text, 0))
            .ok_or(ScanFailureReason::NotValidText),
        _ => {
            // Unknown or no extension: really try. Sniff the content.
            let Some(text) = decode_text(data) else {
                return Err(ScanFailureReason::BinaryContent);
            };
            let trimmed = text.trim_start_matches('\u{feff}').trim_start();
            if trimmed.starts_with('<') {
                return parse(data)
                    .map(|_| (ScanKind::Xml, 0))
                    .ok_or(ScanFailureReason::XmlParseFailed);
            }
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                return parse_json_lenient(data)
                    .map(|_| (ScanKind::Json, 0))
                    .map_err(|e| ScanFailureReason::Message(format!("JSON parse failed: {e}")));
            }
            Ok((ScanKind::Text, 0))
        }
    }
}

fn scan_entries(
    source: String,
    names: &[String],
    mut read: impl FnMut(&str) -> std::result::Result<Vec<u8>, String>,
) -> PakScanReport {
    let mut report = PakScanReport {
        source,
        ..PakScanReport::default()
    };
    for name in names {
        if is_obvious_binary(name) {
            report.fail(name, ScanFailureReason::SkippedBinary);
            continue;
        }
        match read(name) {
            Ok(data) => report.record(name, classify_entry(name, &data)),
            Err(reason) => {
                report.fail(
                    name,
                    ScanFailureReason::Message(format!("could not read entry: {reason}")),
                );
            }
        }
    }
    report
}

fn scan_one_pak(pak: &Path, root: &Path) -> PakScanReport {
    let source = pak
        .strip_prefix(root)
        .unwrap_or(pak)
        .to_string_lossy()
        .replace('\\', "/");
    // Stream entry by entry: decompress only parse candidates
    // (binary payloads are counted from their names alone, so
    // sounds/textures paks stay cheap), classify each candidate
    // before the next is read, and never hold a whole pak's
    // candidates in RAM. Duplicate entry names each get their own
    // verdict instead of overwriting one another in a map.
    let mut report = PakScanReport {
        source,
        ..PakScanReport::default()
    };
    let opened = crate::pak::read_entries_each(
        pak,
        |name| !is_obvious_binary(name),
        |name, data| match data {
            None => report.fail(name, ScanFailureReason::SkippedBinary),
            Some(Err(e)) => report.fail(
                name,
                ScanFailureReason::Message(format!("could not read entry: {e}")),
            ),
            Some(Ok(data)) => report.record(name, classify_entry(name, &data)),
        },
    );
    if let Err(e) = opened {
        // The pak never opened (or blew the entry cap): every file
        // in it counts as not parsed, named when the index reads.
        let reason = ScanFailureReason::Message(format!("could not open pak: {e}"));
        let failed = match crate::pak::entry_names(pak) {
            Ok(names) if !names.is_empty() => names
                .into_iter()
                .map(|name| PakScanFailure {
                    name,
                    reason: reason.clone(),
                })
                .collect(),
            _ => vec![PakScanFailure {
                name: "(whole pak)".to_owned(),
                reason,
            }],
        };
        return PakScanReport {
            source: report.source,
            failed,
            ..PakScanReport::default()
        };
    }
    report
}

/// Scan every `.pak` under `root` recursively, plus loose files,
/// calling `on_report` after each pak so callers can print progress
/// as it goes. Returns totals.
pub fn scan_all_paks(root: &Path, on_report: &mut dyn FnMut(&PakScanReport)) -> PakScanTotals {
    // A single .pak file scans just itself (re-checking one pak from
    // a full report without rescanning the whole Data/ tree).
    if root.is_file() {
        let parent = root.parent().unwrap_or(root);
        let report = scan_one_pak(root, parent);
        let totals = PakScanTotals {
            sources: 1,
            parsed: report.parsed,
            items: report.items,
            failed: report.failed.len(),
        };
        on_report(&report);
        return totals;
    }
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    let (paks, loose): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|p| {
        extension_of(&p.to_string_lossy()).is_some_and(|ext| ext.eq_ignore_ascii_case("pak"))
    });
    let mut totals = PakScanTotals::default();
    let mut emit = |report: PakScanReport, totals: &mut PakScanTotals| {
        totals.sources += 1;
        totals.parsed += report.parsed;
        totals.items += report.items;
        totals.failed += report.failed.len();
        on_report(&report);
    };
    for pak in &paks {
        let report = scan_one_pak(pak, root);
        emit(report, &mut totals);
    }
    if !loose.is_empty() {
        let names: Vec<String> = loose
            .iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        let by_name: std::collections::HashMap<&str, &PathBuf> =
            names.iter().map(String::as_str).zip(loose.iter()).collect();
        let report = scan_entries("(loose files)".to_owned(), &names, |name| {
            by_name
                .get(name)
                .ok_or_else(|| "missing loose file".to_owned())
                .and_then(|path| std::fs::read(path).map_err(|e| e.to_string()))
        });
        emit(report, &mut totals);
    }
    totals
}

// ── Icons ─────────────────────────────────────────────────────────────────

/// Icon shown for placeholder icon ids (`0` / `replaceme`).
pub const FALLBACK_ICON_ID: &str = "crime_investigation_icon";

/// How many icons to read out of a pak (was a `load_all: bool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconLoading {
    /// Every UI texture (opt-in via the settings toggle).
    All,
    /// Only the fallback icon; the rest stay on disk.
    FallbackOnly,
}

impl IconLoading {
    #[must_use]
    pub const fn from_bool(load_all: bool) -> IconLoading {
        if load_all {
            IconLoading::All
        } else {
            IconLoading::FallbackOnly
        }
    }
}

#[must_use]
pub fn index_icons_from_pak(pak_path: &Path) -> Vec<Icon> {
    index_icons_from_pak_mode(pak_path, IconLoading::All)
}

#[must_use]
pub fn index_icons_from_pak_mode(pak_path: &Path, loading: IconLoading) -> Vec<Icon> {
    let pak_name = os_string(pak_path.file_name());
    map_entries_parallel(
        pak_path,
        |n| {
            crate::util::ends_with_ignore_case(n, ".dds")
                && n.get(.."libs/ui/textures".len())
                    .is_some_and(|p| p.eq_ignore_ascii_case("libs/ui/textures"))
                && (loading == IconLoading::All
                    || stem_of(n).eq_ignore_ascii_case(FALLBACK_ICON_ID))
        },
        |name, data| Icon {
            path: ItemPath::new(Some(&pak_name), name),
            data: data.to_vec(),
        },
    )
    .into_iter()
    .filter(|e| !stem_of(e.path.inner()).is_empty())
    .collect()
}

#[must_use]
pub fn load_mod_icons_mode(data_dir: &Path, loading: IconLoading) -> Vec<Icon> {
    sorted_dir_entries(data_dir)
        .into_iter()
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("pak"))
        })
        .flat_map(|pak| index_icons_from_pak_mode(&pak, loading))
        .collect()
}

/// Decode an icon by id alone, so list rows never need to clone the
/// whole item just to show its icon.
#[must_use]
pub fn icon_rgba_by_id(
    raw: &str,
    mod_data: &ModData,
    game: &ModData,
) -> Option<crate::tex::codec::Rgba> {
    // Placeholder ids (buffs carry them) fall back to the
    // crime-investigation bunny — deliberate, nukuhack likes it.
    let key: std::borrow::Cow<'_, str> = if raw == "0" || raw.eq_ignore_ascii_case("replaceme") {
        FALLBACK_ICON_ID.into()
    } else {
        raw.to_lowercase().into()
    };
    let icon = mod_data.get_icon(&key).or_else(|| game.get_icon(&key))?;
    crate::tex::codec::decode_dds(&icon.data).ok()
}

fn write_mod_icons(mod_data: &ModData, game_dir: &str) -> Result<()> {
    for icon in &mod_data.icons {
        let out = output_file(game_dir, &icon.path, &mod_data.id);
        // Atomic (tmp+rename): a crash must not leave a truncated
        // icon staged for packing. Creates the parent itself.
        crate::util::write_atomic(&out, &icon.data)?;
    }
    Ok(())
}

// ── Manifest ──────────────────────────────────────────────────────────────

#[must_use]
pub fn parse_manifest(bytes: &[u8]) -> Option<ModData> {
    let root = parse(bytes)?;
    let text_of = |tag: &str| {
        root.find_deep(tag)
            .map(|n| n.text.trim().to_owned())
            .unwrap_or_default()
    };
    let mut mod_data = ModData::new(
        &text_of("modid"),
        &text_of("name"),
        &text_of("description"),
        &text_of("author"),
        &text_of("version"),
        &text_of("created_on"),
    );
    mod_data.modifies_level = text_of("modifies_level").eq_ignore_ascii_case("true");
    let mut versions = Vec::new();
    root.find_all_deep("kcd_version", &mut versions);
    if versions.is_empty() {
        // Warhorse spec: <supports><version>1.2*</version></supports>
        if let Some(supports) = root.find_deep("supports") {
            versions = supports
                .children
                .iter()
                .filter(|n| n.tag == "version")
                .collect();
        }
    }
    mod_data.supports_game_versions = versions.iter().map(|n| n.text.trim().to_owned()).collect();
    Some(mod_data)
}

#[must_use]
pub fn render_manifest(mod_data: &ModData) -> String {
    let mut info = XmlNode::new("info");
    for (tag, value) in [
        ("name", &mod_data.name),
        ("description", &mod_data.description),
        ("author", &mod_data.author),
        ("version", &mod_data.mod_version),
        ("created_on", &mod_data.created_on),
        ("modid", &mod_data.id),
    ] {
        let mut el = XmlNode::new(tag);
        el.text = value.clone();
        info.children.push(el);
    }
    let mut ml = XmlNode::new("modifies_level");
    ml.text = mod_data.modifies_level.to_string();
    info.children.push(ml);
    let mut supports = XmlNode::new("supports");
    for v in &mod_data.supports_game_versions {
        let mut el = XmlNode::new("version");
        el.text = v.clone();
        supports.children.push(el);
    }
    let mut root = XmlNode::new("kcd_mod");
    root.attrs.push((
        "xmlns:xsd".into(),
        "http://www.w3.org/2001/XMLSchema".into(),
    ));
    root.attrs.push((
        "xmlns:xsi".into(),
        "http://www.w3.org/2001/XMLSchema-instance".into(),
    ));
    root.children.push(info);
    root.children.push(supports);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}",
        root.render(0)
    )
}

/// Write `mod.manifest` (and create Data/). Unchanged content is
/// left alone. (Was a bool success code; the io error is kept now.)
pub fn write_manifest(game_dir: &str, mod_data: &ModData) -> Result<()> {
    let folder = mod_folder(game_dir, &mod_data.id);
    std::fs::create_dir_all(folder.join("Data"))?;
    let manifest = folder.join("mod.manifest");
    let content = render_manifest(mod_data);
    if let Ok(existing) = std::fs::read_to_string(&manifest) {
        let normalize = |s: &str| {
            let mut out = String::new();
            let mut chars = s.chars().peekable();
            while let Some(c) = chars.next() {
                out.push(c);
                if c == '>' {
                    while chars.peek().is_some_and(|n| n.is_whitespace()) {
                        chars.next();
                    }
                    if chars.peek() == Some(&'<') {
                        out.push('\n');
                    }
                }
            }
            out
        };
        if normalize(&existing) == normalize(&content) {
            return Ok(());
        }
    }
    crate::util::write_atomic(&manifest, content.as_bytes())
}

fn create_from_path(mod_path: &Path) -> ModData {
    let (id, name) = mod_path.file_name().map_or_else(
        || (format!("mod_{}", random_string(8)), String::new()),
        |n| {
            let name = n.to_string_lossy().into_owned();
            (name.clone(), name)
        },
    );
    ModData::new(&id, &name, "", "", "", "")
}

/// None when a manifest exists but its modid is blank.
#[must_use]
pub fn load_mod_manifest(mod_path: &Path) -> Option<ModData> {
    let manifest = mod_path.join("mod.manifest");
    if !manifest.exists() {
        return Some(create_from_path(mod_path));
    }
    // invalid/hostile id (e.g. ../): fall back to folder name
    // so save/export/delete stay inside Mods/
    Some(
        std::fs::read(&manifest)
            .ok()
            .and_then(|b| parse_manifest(&b))
            .filter(|m| crate::mods::mod_id_valid(&m.id))
            .unwrap_or_else(|| create_from_path(mod_path)),
    )
}

#[must_use]
pub fn load_mod(mod_path: &Path) -> Option<ModData> {
    load_mod_with_icon_loading(mod_path, IconLoading::All)
}

#[must_use]
pub fn load_mod_with_icon_loading(mod_path: &Path, loading: IconLoading) -> Option<ModData> {
    let mut mod_data = load_mod_manifest(mod_path)?;
    mod_data.config = load_mod_config(mod_path);
    mod_data.localizations = load_game_localizations(&mod_path.to_string_lossy());
    mod_data.items = load_items(&mod_path.join("Data"));
    mod_data.icons = load_mod_icons_mode(&mod_path.join("Data"), loading);
    Some(mod_data)
}

// ── Export ────────────────────────────────────────────────────────────────

/// Result of a successful export. A failed rollback backup does
/// not fail the export, but it is reported here so the GUI can
/// warn instead of letting the user believe a rollback copy
/// exists when it may not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub backup_warning: Option<String>,
}

pub fn export_mod(mod_data: &ModData, game_dir: &str, config_dir: &Path) -> Result<ExportOutcome> {
    if !crate::mods::mod_id_valid(&mod_data.id) {
        return Err(crate::error::Error::msg(format!(
            "invalid mod id: {}",
            mod_data.id
        )));
    }
    let folder = mod_folder(game_dir, &mod_data.id);
    // fresh staging: leftovers from a crashed/older export must not be
    // re-packed (deleted items would resurrect)
    // Staging cleanup is best-effort: leftovers are re-staged over
    // below and the stage dir is deleted again after packing.
    let _ = delete_recursively(&mod_staging(game_dir, &mod_data.id));
    // A failed rollback backup must not block the export itself,
    // but it must not be silent either.
    let backup_warning = export_backup(&folder, &config_dir.join("Backups"), &mod_data.id, 5)
        .err()
        .map(|e| format!("rollback backup failed (export continued): {e}"));
    write_mod_items(mod_data, game_dir)?;
    let flagged = starting_inventory_read(&folder);
    starting_inventory_write_table(
        &mod_staging(game_dir, &mod_data.id).join(&mod_data.id),
        &mod_data.id,
        &flagged,
    )?;
    write_mod_icons(mod_data, game_dir)?;
    write_mod_localization(mod_data, game_dir)?;
    let mut exported = create_mod_paks(mod_data, game_dir)?;
    exported.extend(pack_localization(mod_data, game_dir)?);
    exported.extend(pack_voiceovers(mod_data, game_dir)?);
    exported.extend(pack_loose_data(mod_data, game_dir)?);
    prune_stale_exported_paks(mod_data, game_dir, config_dir, &exported)?;
    Ok(ExportOutcome { backup_warning })
}

/// Paks `ModForge` itself exported last time but not this time are stale
/// (their content was removed from the mod) and would keep loading in
/// game. Only previously-recorded paks are pruned, never user-placed ones.
fn prune_stale_exported_paks(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    exported: &[PathBuf],
) -> Result<()> {
    let record = config_dir
        .join("exported-paks")
        .join(format!("{}.txt", mod_data.id));
    let previous: Vec<String> = std::fs::read_to_string(&record)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    let folder = mod_folder(game_dir, &mod_data.id);
    let current: Vec<String> = exported
        .iter()
        .filter_map(|p| {
            p.strip_prefix(&folder)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    for rel in &previous {
        if current.contains(rel) {
            continue;
        }
        // The record is just a text file: a crafted one (shared or
        // restored config, hand edit) must not turn pruning into
        // arbitrary file deletion. Only a validated .pak inside
        // this mod's folder is ever removed; anything else in the
        // record is ignored, not acted on.
        let Some(target) = stale_export_target(&folder, rel) else {
            continue;
        };
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Atomic + surfaced: a silently lost record means stale paks
    // are never pruned again, so the user must hear about it.
    crate::util::write_atomic(&record, current.join("\n").as_bytes())
}

/// Resolve one previous-export record line to a deletable path, or
/// `None` when it is not exactly what export itself records: a
/// relative `.pak` path inside `folder`. Absolute paths, drive
/// letters, `..`, non-pak files, directories, and paths escaping
/// through a symlinked directory are all rejected.
fn stale_export_target(folder: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim();
    if rel.is_empty()
        || rel.starts_with(['/', '\\'])
        || rel.as_bytes().get(1) == Some(&b':')
        || !crate::util::ends_with_ignore_case(rel, ".pak")
    {
        return None;
    }
    let target = safe_join(folder, rel)?;
    if let Ok(meta) = target.symlink_metadata() {
        if meta.is_dir() {
            return None;
        }
        // Lexical containment is not enough if a directory inside
        // the mod folder is a symlink pointing out of it.
        let folder_real = folder.canonicalize().ok()?;
        let parent_real = target.parent()?.canonicalize().ok()?;
        if !parent_real.starts_with(&folder_real) {
            return None;
        }
    }
    Some(target)
}

fn write_mod_localization(mod_data: &ModData, game_dir: &str) -> Result<()> {
    for (lang, entries) in mod_data.localizations.iter().filter(|(_, e)| !e.is_empty()) {
        let path = loc_export(game_dir, *lang, &mod_data.id);
        write_table(entries, &path)?;
        // game >= 1.3 inner name: <language>_xml__<modid>.xml
        // (legacy text__<modid>.xml kept for older versions)
        if let Some(dir) = path.parent() {
            let current = dir.join(format!(
                "{}_xml__{}.xml",
                lang.pak_stem().to_lowercase(),
                mod_data.id
            ));
            write_table(entries, &current)?;
        }
    }
    Ok(())
}

fn create_mod_paks(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let mut exported = Vec::new();
    if mod_data.items.is_empty() && mod_data.icons.is_empty() {
        // Java skipped packing entirely with no items (icon-only mods never
        // packed); packing staged icons too is the fix.
        return Ok(exported);
    }
    let stage_root = mod_staging(game_dir, &mod_data.id);
    let stage_dirs: Vec<PathBuf> = sorted_dir_entries(&stage_root)
        .into_iter()
        .filter(|p| p.is_dir())
        .collect();
    for stage_dir in stage_dirs {
        let stem = os_string(stage_dir.file_name());
        let dest = mod_data_dir(game_dir, &mod_data.id).join(format!("{stem}.pak"));
        pack_folder(&stage_dir, &dest, |_| true)?;
        exported.push(dest);
    }
    // Best-effort staging cleanup; a leftover stage dir is cleared
    // at the start of the next export.
    let _ = delete_recursively(&stage_root);
    Ok(exported)
}

/// Pack `folder` to `dest` and record `dest` as exported.
fn pack_recorded(
    folder: &Path,
    dest: PathBuf,
    filter: impl Fn(&str) -> bool,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    pack_folder(folder, &dest, filter)?;
    exported.push(dest);
    Ok(())
}

/// Any file under `dir` (recursive) matching `pred`.
fn any_file(dir: &Path, pred: impl Fn(&Path) -> bool) -> bool {
    let mut files = Vec::new();
    crate::pak::collect_files(dir, &mut files);
    files.iter().any(|f| pred(f))
}

fn pack_localization(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let mut exported = Vec::new();
    if mod_data.localizations.is_empty() {
        return Ok(exported);
    }
    // only languages this mod actually has entries for; other
    // Localization/<Lang>_xml folders may be the user's own sources
    for lang in mod_data
        .localizations
        .iter()
        .filter(|(_, e)| !e.is_empty())
        .map(|(l, _)| *l)
    {
        let folder = mod_local_dir(game_dir, &mod_data.id).join(format!("{}_xml", lang.pak_stem()));
        if folder.is_dir() {
            let dest = PathBuf::from(format!("{}.pak", folder.display()));
            pack_recorded(&folder, dest, |_| true, &mut exported)?;
            // Best-effort: the loose source folder is re-staged on
            // the next export either way.
            let _ = delete_recursively(&folder);
        }
    }
    Ok(exported)
}

/// Official-tool parity: voiceover `.ogg` files pack into
/// `Localization/<Language>.pak` (text goes to `<Language>_xml.pak`).
/// Sources: `Localization/<Language>/Dialog/**.ogg`, or a bare
/// `Localization/Dialog/**.ogg` which packs as English.
fn pack_voiceovers(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let local = mod_local_dir(game_dir, &mod_data.id);
    let mut exported = Vec::new();
    let mut sources: Vec<(Language, PathBuf)> = Vec::new();
    if local.join("Dialog").is_dir() {
        sources.push((Language::ENGLISH, local.join("Dialog")));
    }
    if let Ok(rd) = std::fs::read_dir(&local) {
        for entry in rd.filter_map(std::result::Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(lang) = Language::valid()
                .find(|l| l.name() == name || l.pak_stem() == name || l.display_name() == name)
            {
                let dialog = path.join("Dialog");
                if dialog.is_dir() {
                    sources.push((lang, dialog));
                }
            }
        }
    }
    for (lang, dialog) in sources {
        if !any_file(&dialog, |f| {
            f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
        }) {
            continue;
        }
        let dest = local.join(format!("{}.pak", lang.pak_stem()));
        let parent = dialog.parent().unwrap_or(&local).to_path_buf();
        pack_recorded(
            &parent,
            dest,
            |rel| {
                rel.get(.."dialog/".len())
                    .is_some_and(|p| p.eq_ignore_ascii_case("dialog/"))
                    && crate::util::ends_with_ignore_case(rel, ".ogg")
            },
            &mut exported,
        )?;
    }
    Ok(exported)
}

/// Official-tool parity: loose non-table files under the mod's `Data/`
/// pack into `Data/data.pak` (tables excluded, existing paks/staging
/// left alone).
fn pack_loose_data(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let data = mod_data_dir(game_dir, &mod_data.id);
    if !data.is_dir() {
        return Ok(Vec::new());
    }
    let loose = |rel: &str| {
        let starts_ci = |prefix: &str| {
            rel.get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        };
        !starts_ci("_stage/")
            && !crate::util::ends_with_ignore_case(rel, ".pak")
            && !starts_ci("libs/tables/")
    };
    let has_loose = any_file(&data, |f| {
        f.strip_prefix(&data)
            .is_ok_and(|r| loose(&r.to_string_lossy().replace('\\', "/")))
    });
    if !has_loose {
        return Ok(Vec::new());
    }
    let mut exported = Vec::new();
    pack_recorded(&data, data.join("data.pak"), loose, &mut exported)?;
    Ok(exported)
}

/// Official-tool parity ("Create mod tables"): diff modified full tables
/// against reference (base-game) rows; return only new/changed rows.
#[must_use]
pub fn diff_table_rows(modified: &[ModItem], reference: &[ModItem]) -> Vec<ModItem> {
    let fingerprint = |item: &ModItem| -> Vec<(&'static str, String)> {
        let mut attrs: Vec<(&'static str, String)> = item
            .attributes()
            .iter()
            .map(|a| (a.name, a.serialize()))
            .collect();
        attrs.sort();
        attrs
    };
    // Index references only; fingerprinting all ~73k base rows to
    // diff a handful of modified ones serialized every attribute.
    let reference_map: IndexMap<(&'static str, &str), &ModItem> = reference
        .iter()
        .map(|i| ((i.entry.class, i.id.as_str()), i))
        .collect();
    modified
        .iter()
        .filter(|item| {
            reference_map
                .get(&(item.entry.class, item.id.as_str()))
                .is_none_or(|reference| fingerprint(reference) != fingerprint(item))
        })
        .cloned()
        .collect()
}

/// Load modified full tables from a folder: loose XML anywhere below it
/// (official editor workflow) and/or `.pak` files in it.
#[must_use]
pub fn load_modified_tables(folder: &Path) -> Vec<ModItem> {
    let mut items = Vec::new();
    let mut files = Vec::new();
    crate::pak::collect_files(folder, &mut files);
    files.sort();
    let mut pak_dirs = std::collections::HashSet::new();
    for file in files {
        let ext = os_string(file.extension()).to_lowercase();
        match ext.as_str() {
            "xml" => {
                if let Ok(bytes) = std::fs::read(&file) {
                    let rel = file
                        .strip_prefix(folder)
                        .unwrap_or(&file)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let inner = if rel.to_lowercase().starts_with("libs/") {
                        rel
                    } else {
                        format!("Libs/Tables/{rel}")
                    };
                    read_items_from_xml(&bytes, &format!("Tables.pak:{inner}"), &mut items);
                }
            }
            "pak" => {
                if let Some(parent) = file.parent() {
                    if pak_dirs.insert(parent.to_path_buf()) {
                        items.extend(load_items(parent));
                    }
                }
            }
            _ => {}
        }
    }
    items
}

// ── Item checks ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Finding {
    /// `None` = mod-level finding (was an empty-string sentinel).
    pub item_id: Option<String>,
    pub issue: Issue,
}

#[must_use]
pub fn check_mod_items(mod_data: &ModData, game_dir: &str) -> Vec<Finding> {
    let catalog = ItemCatalog::load(Path::new(game_dir));
    let catalog = match &catalog {
        Ok(c) => Some(c),
        Err(e) => {
            return vec![Finding {
                item_id: None,
                issue: Issue {
                    severity: Severity::Warning,
                    check: Check::GameData,
                    message: e.to_string(),
                    attribute: None,
                },
            }];
        }
    };
    let mut findings = Vec::new();
    let mut checked: Vec<(&str, IndexMap<String, String>)> = Vec::new();
    for item in &mod_data.items {
        let tag = item.entry.xml_obj_name;
        if catalog.and_then(|c| c.schema(tag)).is_none() {
            continue;
        }
        let mut attrs: IndexMap<String, String> = item
            .attributes()
            .iter()
            .filter(|a| !matches!(a.value, AttrValue::XmlNode(_)))
            .map(|a| (a.name.to_owned(), a.serialize()))
            .collect();
        if !item.entry.id_key.contains('+') {
            attrs
                .entry(item.entry.id_key.to_owned())
                .or_insert_with(|| item.id.clone());
        }
        for issue in validate_item(tag, &attrs, catalog) {
            findings.push(Finding {
                item_id: Some(item.id.clone()),
                issue,
            });
        }
        checked.push((tag, attrs));
    }
    for issue in validate_mod(&checked) {
        findings.push(Finding {
            item_id: None,
            issue,
        });
    }
    findings
}

// ── Forge state ───────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct Forge {
    pub config_dir: PathBuf,
    pub user_config: UserConfig,
    pub game: ModData,
    pub mods: Vec<ModData>,
    pub ui: crate::localization::UiStrings,
}

impl Forge {
    #[must_use]
    pub fn new(config_dir: PathBuf) -> Forge {
        // Best-effort: config load falls back to defaults and the
        // first save surfaces any real error.
        let _ = std::fs::create_dir_all(&config_dir);
        let user_config = UserConfig::load(&UserConfig::path_in(&config_dir));
        Forge {
            config_dir,
            user_config,
            game: ModData::game(),
            mods: Vec::new(),
            ui: crate::localization::UiStrings::load(),
        }
    }

    /// Load game data (if configured + auto-load) and scan mods.
    pub fn init(&mut self) {
        if self.user_config.auto_load_game_data {
            self.load_game_data();
        }
        self.scan_mods();
    }

    pub fn reload(&mut self) {
        // Best-effort flush before reload; Settings save is the
        // user-visible path and reports its own errors.
        let _ = self.save_user_config();
        self.load_game_data();
        self.scan_mods();
    }

    pub fn load_game_data(&mut self) {
        let game_dir = self.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        self.game.config = load_game_config(&game_dir);
        // Startup: configured language + English fallback only; the
        // Lang page loads other languages on demand.
        self.game.localizations =
            load_localizations_for(&game_dir, [self.user_config.language, Language::ENGLISH]);
        self.game.items = load_items_inner(&Path::new(&game_dir).join("Data"), GenericItems::Skip);
        // Java passed the pak file to a directory scanner, so base icons
        // never loaded; index IPL_GameData.pak directly.
        self.game.icons = index_icons_from_pak_mode(
            &icons_pak(&game_dir),
            IconLoading::from_bool(self.user_config.load_all_icons),
        );
    }

    /// Load one game language on demand (Lang page).
    pub fn ensure_game_language(&mut self, lang: Language) {
        if self.game.localizations.contains_key(&lang) {
            return;
        }
        let game_dir = self.user_config.game_dir.clone();
        if let Some(map) = load_one_language(&game_dir, lang) {
            self.game.localizations.insert(lang, map);
        }
    }

    pub fn scan_mods(&mut self) {
        self.mods.clear();
        let game_dir = self.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        let mods_folder = mods_dir(&game_dir);
        // Best-effort: a missing Mods folder just scans as empty.
        let _ = std::fs::create_dir_all(&mods_folder);
        let dirs: Vec<PathBuf> = sorted_dir_entries(&mods_folder)
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        for dir in dirs {
            if let Some(mod_data) = load_mod_with_icon_loading(
                &dir,
                IconLoading::from_bool(self.user_config.load_all_icons),
            ) {
                if !self.mods.iter().any(|m| m.id == mod_data.id) {
                    self.mods.push(mod_data);
                }
            }
        }
    }

    pub fn save_user_config(&self) -> Result<()> {
        self.user_config
            .save(&UserConfig::path_in(&self.config_dir))
    }

    #[must_use]
    pub fn text(&self, key: &str, args: &[&str]) -> String {
        self.ui.get(self.user_config.language, key, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pak::read_entries;

    fn my_mod() -> ModData {
        ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01")
    }

    /// (temp root, created game dir inside it)
    fn game_fixture(name: &str) -> (PathBuf, PathBuf) {
        let dir = crate::util::temp_dir(name);
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        (dir, game)
    }

    #[test]
    fn read_items_table_and_storm() {
        let xml = r#"<database><perks version="1">
          <perk perk_id="p1" perk_ui_name="xx_p1" buff_params="strength+5"/>
          <perk perk_id="p2"/>
        </perks><ItemClasses version="8">
          <MiscItem Id="aaaaaaaa-1111-2222-3333-444444444444" Name="apple" Price="10"/>
        </ItemClasses></database>"#;
        let mut items = Vec::new();
        read_items_from_xml(
            xml.as_bytes(),
            "Tables.pak:Libs/Tables/perk.xml",
            &mut items,
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].entry.class, "Perk");
        assert_eq!(
            items[0].attr_string("buff_params").as_deref(),
            Some("strength+5.0")
        );

        let storm = r#"<storm><rules><rule name="r"><selectors><a/></selectors><operations><b/></operations></rule></rules></storm>"#;
        let mut items = Vec::new();
        read_items_from_xml(storm.as_bytes(), "x.pak:storm.xml", &mut items);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].storm().unwrap().rules.len(), 1);
    }

    #[test]
    fn scan_all_paks_recursive_reports_parsed_and_failed() {
        let dir = crate::util::temp_dir("scanpaks");
        let data = dir.join("Data");
        std::fs::create_dir_all(data.join("sub")).unwrap();
        // pak in a subfolder (recursive), mixed content
        crate::pak::write_pak(
            &data.join("sub/mixed.pak"),
            &[
                (
                    "Libs/Tables/perk.xml".to_owned(),
                    br#"<database><perks><perk perk_id="p1" perk_name="P"/></perks></database>"#
                        .to_vec(),
                ),
                ("Scripts/main.lua".to_owned(), b"print('hi')".to_vec()),
                ("broken.xml".to_owned(), b"<database><unclosed>".to_vec()),
                ("tex/icon.dds".to_owned(), vec![0u8; 16]),
                ("tex/icon.dds.1".to_owned(), vec![0u8; 16]),
                ("tables/items.tbl".to_owned(), vec![0u8; 16]),
                ("notes".to_owned(), b"plain text, no extension".to_vec()),
                ("blob".to_owned(), vec![0u8, 1, 2, 3]),
                (
                    "mat/rock.mtl".to_owned(),
                    br#"<Material Name="rock"/>"#.to_vec(),
                ),
                ("anim/idle.dba".to_owned(), vec![0u8; 16]),
                ("tex/icon.dds.1a".to_owned(), vec![0u8; 16]),
                (
                    "Animations/presets.json".to_owned(),
                    br#"{"a": [1, 2,], "b": "x,]",}"#.to_vec(),
                ),
                (
                    "Libs/FlowNodes/CameraShake.node".to_owned(),
                    br#"<Node name="CameraShake"/>"#.to_vec(),
                ),
            ],
        )
        .unwrap();
        // loose files next to the paks
        std::fs::write(data.join("user.cfg"), "sys_MaxFPS=60\n").unwrap();
        std::fs::write(data.join("pic.png"), [0u8; 8]).unwrap();

        let mut reports = Vec::new();
        let totals = scan_all_paks(&data, &mut |report| reports.push(report.clone()));
        assert_eq!(reports.len(), 2);
        let pak = &reports[0];
        assert_eq!(pak.source, "sub/mixed.pak");
        assert_eq!(pak.parsed, 6, "{pak:?}"); // xml + lua + mtl + json + node + extensionless
        assert_eq!(pak.items, 1);
        assert_eq!(pak.failed.len(), 7, "{pak:?}");
        let failed_names: Vec<&str> = pak.failed.iter().map(|f| f.name.as_str()).collect();
        assert!(failed_names.contains(&"broken.xml"));
        assert!(failed_names.contains(&"tex/icon.dds"));
        assert!(failed_names.contains(&"tex/icon.dds.1"));
        assert!(failed_names.contains(&"tables/items.tbl"));
        assert!(failed_names.contains(&"blob"));
        let loose = &reports[1];
        assert_eq!(loose.source, "(loose files)");
        assert_eq!(loose.parsed, 1);
        assert_eq!(loose.failed.len(), 1);
        assert_eq!(totals.sources, 2);
        assert_eq!(totals.parsed, 7);
        assert_eq!(totals.failed, 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storm_filename_untouched_on_write() {
        let (dir, game) = game_fixture("stormname");
        let mut m = my_mod();
        let entry = ItemEntry::by_class("Storm").unwrap();
        let mut item = ModItem::new(entry, "s1", "x.pak:Libs/Storm/my__custom_storm.xml");
        item.body = crate::model::ItemBody::Storm(Storm::default());
        m.items.push(item);
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        let staged = game.join("Mods/my_mod/Data/_stage/x/Libs/Storm/my__custom_storm.xml");
        assert!(staged.exists(), "{}", staged.display());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_table_rows_round_trip() {
        // rpg/skill.xml is a typed table now; rows keep child
        // elements and write back merged.
        let xml = r#"<database><skills version="1">
          <skill skill_id="alchemy" name="Alchemy"><perk_ref id="p1"/></skill>
          <skill skill_id="combat" name="Combat"/>
        </skills></database>"#;
        let mut items = Vec::new();
        read_items_from_xml(
            xml.as_bytes(),
            "Tables.pak:Libs/Tables/rpg/skill.xml",
            &mut items,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].entry.class, "Skill");
        assert_eq!(items[0].id, "alchemy");
        assert_eq!(items[0].entry.parent_name, "skills");
        assert!(items[0].attributes().iter().any(|a| a.name == "perk_ref"));
        let (dir, game) = game_fixture("generic");
        let mut m = my_mod();
        m.items = items;
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        let staged = game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/skill__my_mod.xml");
        let text = std::fs::read_to_string(&staged).unwrap();
        assert!(text.contains("skill_id=\"alchemy\""), "{text}");
        assert!(text.contains("<perk_ref"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn composite_key_join_rows_load_and_merge() {
        // location2perk identity is (location_id, perk_id): rows
        // sharing one half must not dedupe or overwrite each other.
        let xml = r#"<database><location2perks version="1">
          <location2perk location_id="1" perk_id="10"/>
          <location2perk location_id="1" perk_id="11"/>
          <location2perk location_id="2" perk_id="10"/>
        </location2perks></database>"#;
        let mut items = Vec::new();
        read_items_from_xml(
            xml.as_bytes(),
            "Tables.pak:Libs/Tables/rpg/location2perk.xml",
            &mut items,
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "1+10");
        assert_eq!(items[1].id, "1+11");
        let (dir, game) = game_fixture("composite");
        let mut m = my_mod();
        m.items = items;
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        // writing again replaces by composite key, not appends
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        let staged =
            game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/location2perk__my_mod.xml");
        let text = std::fs::read_to_string(&staged).unwrap();
        assert_eq!(text.matches("<location2perk ").count(), 3, "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_round_trip() {
        let mut m = ModData::new("my_mod", "My <Mod>", "desc", "me", "1.0", "2026-01-01");
        m.supports_game_versions = vec!["1.0".into(), "1.1".into()];
        m.modifies_level = true;
        let xml = render_manifest(&m);
        let back = parse_manifest(xml.as_bytes()).unwrap();
        assert_eq!(back.id, "my_mod");
        assert_eq!(back.name, "My <Mod>");
        assert!(back.modifies_level);
        assert_eq!(back.supports_game_versions, ["1.0", "1.1"]);
    }

    #[test]
    fn output_paths() {
        let p = output_file(
            "/game",
            &ItemPath::parse("Weapons.pak:libs/tables/item.xml"),
            "my_mod",
        );
        assert!(
            p.ends_with("Mods/my_mod/Data/_stage/Weapons/Libs/tables/item.xml"),
            "{}",
            p.display()
        );
        let p = output_file("/game", &ItemPath::parse(""), "my_mod");
        assert!(p.ends_with("_stage/my_mod/apple.txt"), "{}", p.display());
    }

    #[test]
    fn output_file_cannot_escape_stage() {
        let p = output_file(
            "/game",
            &ItemPath::parse("x.pak:Libs/UI/Textures/../../../../pwn.dds"),
            "my_mod",
        );
        assert!(p.ends_with("_stage/x/apple.txt"), "{}", p.display());
        let p = output_file("/game", &ItemPath::parse("x.pak:/etc/passwd"), "my_mod");
        assert!(p.to_string_lossy().contains("_stage"), "{}", p.display());
    }

    #[test]
    fn export_end_to_end() {
        let (dir, game) = game_fixture("export");
        let config = dir.join("config");
        std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
        let mut m = my_mod();
        let entry = ItemEntry::by_class("MiscItem").unwrap();
        let mut item = ModItem::new(
            entry,
            "aaaaaaaa-1111-2222-3333-444444444444",
            "Tables.pak:Libs/Tables/item/item.xml",
        );
        item.attributes_mut().unwrap().push(Attribute::string(
            "Id",
            "aaaaaaaa-1111-2222-3333-444444444444",
        ));
        item.attributes_mut()
            .unwrap()
            .push(Attribute::string("Name", "my_apple"));
        m.items.push(item);
        let mut lang = IndexMap::new();
        lang.insert("xx_my_apple".to_owned(), "My Apple".to_owned());
        m.localizations.insert(Language::ENGLISH, lang);
        write_manifest(game.to_str().unwrap(), &m).unwrap();
        export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        let pak = game.join("Mods/my_mod/Data/Tables.pak");
        assert!(pak.exists(), "pak missing");
        let entries = read_entries(&pak).unwrap();
        assert!(
            entries
                .iter()
                .any(|e| e.name == "Libs/Tables/item/item__my_mod.xml"),
            "{:?}",
            entries.iter().map(|e| &e.name).collect::<Vec<_>>()
        );
        let loc_pak = game.join("Mods/my_mod/Localization/English_xml.pak");
        assert!(loc_pak.exists());
        // reload the mod from disk
        let loaded = load_mod(&game.join("Mods/my_mod")).unwrap();
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(
            loaded.localizations[&Language::ENGLISH]["xx_my_apple"],
            "My Apple"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_backup_failure_warns_but_exports() {
        let (dir, game) = game_fixture("export-backup-fail");
        let config = dir.join("config");
        std::fs::create_dir_all(game.join("Mods/my_mod/Data")).unwrap();
        // An existing pak makes export_backup want to copy; a file
        // where the Backups dir should be makes that copy fail.
        std::fs::write(game.join("Mods/my_mod/Data/old.pak"), b"old").unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("Backups"), b"not a dir").unwrap();
        let m = my_mod();
        let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        let warning = outcome.backup_warning.expect("backup failure reported");
        assert!(warning.contains("rollback backup failed"), "{warning}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crafted_export_record_cannot_delete_outside_mod() {
        let (dir, game) = game_fixture("prune");
        let config = dir.join("config");
        let folder = game.join("Mods/my_mod");
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::create_dir_all(config.join("exported-paks")).unwrap();
        // Legit stale pak (must be pruned) + current pak (kept).
        std::fs::write(folder.join("Data/stale.pak"), "stale").unwrap();
        std::fs::write(folder.join("Data/keep.pak"), "keep").unwrap();
        std::fs::write(folder.join("Data/notes.txt"), "notes").unwrap();
        // Victims outside the mod folder.
        let victim = game.join("Mods/victim.pak");
        std::fs::write(&victim, "victim").unwrap();
        let victim2 = dir.join("victim2.pak");
        std::fs::write(&victim2, "victim2").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&dir, folder.join("Data/link")).unwrap();
        let record = [
            "Data/stale.pak".to_owned(),
            "Data/keep.pak".to_owned(),
            "Data/notes.txt".to_owned(),
            "../victim.pak".to_owned(),
            "..\\victim.pak".to_owned(),
            "../../victim2.pak".to_owned(),
            victim.to_string_lossy().into_owned(),
            "C:\\victim.pak".to_owned(),
            "/etc/passwd.pak".to_owned(),
            "Data/link/victim2.pak".to_owned(),
            "".to_owned(),
        ]
        .join("\n");
        std::fs::write(config.join("exported-paks/my_mod.txt"), record).unwrap();
        let m = my_mod();
        let exported = vec![folder.join("Data/keep.pak")];
        prune_stale_exported_paks(&m, game.to_str().unwrap(), &config, &exported).unwrap();
        assert!(!folder.join("Data/stale.pak").exists(), "stale pak pruned");
        assert!(folder.join("Data/keep.pak").exists(), "current pak kept");
        assert!(folder.join("Data/notes.txt").exists(), "non-pak kept");
        assert!(victim.exists(), ".. escape must not delete");
        assert!(victim2.exists(), "absolute/symlink escape must not delete");
        // Record rewritten atomically to exactly the current set.
        let written = std::fs::read_to_string(config.join("exported-paks/my_mod.txt")).unwrap();
        assert_eq!(written, "Data/keep.pak");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
