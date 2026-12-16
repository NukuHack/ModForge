use crate::error::Result;
use crate::model::{AttrValue, Attribute, ItemEntry, ItemPath, ModData, ModItem};
use crate::pak::{map_entries_parallel, safe_join};
use crate::paths::mod_staging;
use crate::storm::Storm;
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
pub(super) enum GenericItems {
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

pub(super) type SeenItems = indexmap::IndexSet<(&'static str, String, ItemPath)>;

fn push_unique(sink: &mut Vec<ModItem>, seen: &mut SeenItems, item: ModItem) {
    // HashSet dedupe: `sink.contains` per row made loading O(n^2).
    if seen.insert((item.entry.class, item.id.clone(), item.path)) {
        sink.push(item);
    }
}

pub(super) fn read_items_from_root(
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
pub(super) fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

pub(super) fn load_items_inner(data_dir: &Path, generic: GenericItems) -> Vec<ModItem> {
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
