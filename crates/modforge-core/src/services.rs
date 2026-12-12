//! Application services: loading game/mod data, manifest, export pipeline,
//! icons, item checks. Ported from `backend/service/*`.

use crate::catalog::{validate_item, validate_mod, Issue, ItemCatalog, Severity};
use crate::cfg::{load_game_config, load_mod_config};
use crate::error::Result;
use crate::language::Language;
use crate::localization::{load_game_localizations, write_table, LangMap};
use crate::model::{AttrValue, Attribute, Icon, ItemEntry, ModData, ModItem};
use crate::mods::{export_backup, starting_inventory_read, starting_inventory_write_table};
use crate::pak::{delete_recursively, pack_folder, read_entries};
use crate::paths::*;
use crate::storm::Storm;
use crate::user_config::UserConfig;
use crate::util::{
    capital_start, escape_xml, mod_xml_file, random_string, stem_of, write_xml, STORM_HEADER,
    XML_HEADER,
};
use crate::xml::{parse, XmlNode};
use indexmap::IndexMap;
use std::path::{Path, PathBuf};

const IGNORED_PAKS: &[&str] = &[
    "scripts.pak",
    "animations.pak",
    "heads.pak",
    "sounds.pak",
    "shaders.pak",
];

// ── Item loading ──────────────────────────────────────────────────────────

fn item_from_element(element: &XmlNode, entry: ItemEntry, source_path: &str) -> ModItem {
    let mut item = ModItem::new(
        entry,
        element.attr(entry.id_key).unwrap_or("").to_string(),
        source_path.to_string(),
    );
    item.attributes = element
        .attrs
        .iter()
        .map(|(n, v)| Attribute::create(n, v))
        .collect();
    if entry.is_tree {
        item.attributes.extend(tree_child_attributes(element));
    }
    item
}

fn tree_child_attributes(element: &XmlNode) -> Vec<Attribute> {
    let mut counts: IndexMap<String, usize> = IndexMap::new();
    for child in &element.children {
        *counts.entry(child.tag.clone()).or_default() += 1;
    }
    let mut seen: IndexMap<String, usize> = IndexMap::new();
    element
        .children
        .iter()
        .map(|child| {
            let idx = {
                let e = seen.entry(child.tag.clone()).or_default();
                let i = *e;
                *e += 1;
                i
            };
            let name = if counts[&child.tag] == 1 {
                child.tag.clone()
            } else {
                format!("{}[{idx}]", child.tag)
            };
            Attribute::new(name, AttrValue::XmlNode(index_tree_node(child)))
        })
        .collect()
}

/// Apply `[i]` suffixes to duplicate sibling tags, recursively.
fn index_tree_node(node: &XmlNode) -> XmlNode {
    let mut counts: IndexMap<String, usize> = IndexMap::new();
    for child in &node.children {
        *counts.entry(child.tag.clone()).or_default() += 1;
    }
    let mut seen: IndexMap<String, usize> = IndexMap::new();
    let children = node
        .children
        .iter()
        .map(|child| {
            let mut indexed = index_tree_node(child);
            if counts[&child.tag] > 1 {
                let e = seen.entry(child.tag.clone()).or_default();
                indexed.tag = format!("{}[{}]", child.tag, *e);
                *e += 1;
            }
            indexed
        })
        .collect();
    XmlNode {
        tag: node.tag.clone(),
        attrs: node.attrs.clone(),
        children,
        text: node.text.clone(),
    }
}

fn strip_index(tag: &str) -> &str {
    match tag.find('[') {
        Some(i) => &tag[..i],
        None => tag,
    }
}

fn deindex_tree_node(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: strip_index(&node.tag).to_string(),
        attrs: node.attrs.clone(),
        children: node.children.iter().map(deindex_tree_node).collect(),
        text: node.text.clone(),
    }
}

/// Parse one XML table document into items.
pub fn read_items_from_xml(bytes: &[u8], source_path: &str, sink: &mut Vec<ModItem>) {
    let Some(root) = parse(bytes) else { return };
    if let Some(entry) = ItemEntry::by_xml_obj_name(&root.tag) {
        // whole file is one item
        let mut item = if entry.class == "Storm" {
            let mut item = ModItem::new(entry, format!("storm_{}", random_string(8)), source_path);
            item.storm = Some(Storm::from_root(&root));
            item
        } else if entry.is_file_handler() {
            // weapon classes: Java dropped attributes and could not write
            // them back; keep the attributes so they round-trip.
            let mut item = item_from_element(&root, entry, source_path);
            item.id = root
                .attr(entry.id_key)
                .map(str::to_string)
                .unwrap_or_else(|| format!("storm_{}", random_string(8)));
            // children become tree attributes so nothing is lost
            item.attributes.extend(tree_child_attributes(&root));
            item
        } else {
            item_from_element(&root, entry, source_path)
        };
        item.path = source_path.to_string();
        if !sink.contains(&item) {
            sink.push(item);
        }
        return;
    }
    for table in &root.children {
        for element in &table.children {
            let Some(entry) = ItemEntry::by_xml_obj_name(&element.tag) else {
                continue;
            };
            let item = item_from_element(element, entry, source_path);
            if !sink.contains(&item) {
                sink.push(item);
            }
        }
    }
}

/// Load items from every non-ignored `.pak` directly inside `data_dir`.
pub fn load_items(data_dir: &Path) -> Vec<ModItem> {
    let mut items = Vec::new();
    let Ok(rd) = std::fs::read_dir(data_dir) else {
        return items;
    };
    let mut paks: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            p.is_file() && name.ends_with(".pak") && !IGNORED_PAKS.contains(&name.as_str())
        })
        .collect();
    paks.sort();
    for pak in paks {
        let pak_name = pak
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(entries) = read_entries(&pak) else {
            continue;
        };
        for entry in entries {
            if entry.name.to_lowercase().ends_with(".xml") {
                read_items_from_xml(
                    &entry.data,
                    &format!("{pak_name}:{}", entry.name),
                    &mut items,
                );
            }
        }
    }
    items
}

/// Deep-copy an item into another mod (path filename becomes base form).
pub fn deep_copy_item(src: &ModItem, target_mod: &ModData) -> ModItem {
    let (prefix, inner) = match src.path.find(':') {
        Some(i) if i + 1 < src.path.len() => (&src.path[..=i], &src.path[i + 1..]),
        _ => ("", src.path.as_str()),
    };
    let (parent, name) = match inner.rfind('/') {
        Some(i) => (Some(&inner[..i]), &inner[i + 1..]),
        None => (None, inner),
    };
    let xml_file = mod_xml_file(name, &target_mod.id, true);
    let new_path = match parent {
        Some(p) => format!("{prefix}{p}/{xml_file}"),
        None => format!("{prefix}{xml_file}"),
    };
    let mut copy = src.clone();
    copy.path = new_path;
    copy
}

// ── Item writing / export staging ─────────────────────────────────────────

/// Staging path for an item/icon path: `_stage/<pakStem>/<dir>/<file>`.
pub fn output_file(game_dir: &str, item_path: &str, mod_id: &str) -> PathBuf {
    let (pak_stem, inner) = match item_path.find(':') {
        Some(i) if i > 0 => {
            let pak = &item_path[..i];
            let stem = match pak.rfind('.') {
                Some(d) if d > 0 => &pak[..d],
                _ => pak,
            };
            (stem.to_string(), &item_path[i + 1..])
        }
        _ => (mod_id.to_string(), item_path),
    };
    let (dir_suffix, file_name) = match inner.rfind('/') {
        Some(i) => (&inner[..i], &inner[i + 1..]),
        None => ("", inner),
    };
    let file_name = if file_name.trim().is_empty() {
        "apple.txt"
    } else {
        file_name
    };
    let stage = mod_staging(game_dir, mod_id).join(pak_stem);
    if dir_suffix.is_empty() {
        stage.join(file_name)
    } else {
        stage.join(capital_start(dir_suffix)).join(file_name)
    }
}

fn item_element(item: &ModItem) -> XmlNode {
    let mut el = XmlNode::new(item.entry.xml_obj_name);
    for attr in &item.attributes {
        match &attr.value {
            AttrValue::XmlNode(node) => {
                let mut child = deindex_tree_node(node);
                child.tag = strip_index(&attr.name).to_string();
                el.children.push(child);
            }
            _ => el.attrs.push((attr.name.clone(), attr.serialize())),
        }
    }
    el
}

/// US-ASCII encode like the Java transformer: non-ASCII -> numeric entities.
fn to_us_ascii(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    for c in xml.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            out.push_str(&format!("&#{};", c as u32));
        }
    }
    out
}

fn write_item(game_dir: &str, mod_data: &ModData, item: &ModItem) -> Result<()> {
    let entry = item.entry;
    if entry.is_file_handler() {
        // keep origin filename
        let base = output_file(game_dir, &item.path, &mod_data.id);
        let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
        let file_name = Path::new(item.path_without_prefix())
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{}.xml", entry.file_name));
        let out = parent.join(mod_xml_file(&file_name, &mod_data.id, true));
        let body = if entry.class == "Storm" {
            item.storm.clone().unwrap_or_default().serialize()
        } else {
            item_element(item).render(0)
        };
        let doc = format!("{STORM_HEADER}\n{}", to_us_ascii(&body));
        return write_xml(&doc, &out);
    }
    let base = output_file(game_dir, &item.path, &mod_data.id);
    let parent = base.parent().map(Path::to_path_buf).unwrap_or_default();
    let out = parent.join(mod_xml_file(entry.file_name, &mod_data.id, false));
    // merge into existing staging file: replace same tag+id, else append
    let mut root = if out.exists() {
        std::fs::read(&out)
            .ok()
            .and_then(|b| parse(&b))
            .unwrap_or_else(|| new_database(entry))
    } else {
        new_database(entry)
    };
    let group = match root
        .children
        .iter_mut()
        .find(|c| c.tag == entry.parent_name)
    {
        Some(g) => g,
        None => {
            let mut g = XmlNode::new(entry.parent_name);
            g.set_attr("version", entry.version());
            root.children.push(g);
            root.children.last_mut().unwrap()
        }
    };
    let new_el = item_element(item);
    let id_val = new_el.attr(entry.id_key).unwrap_or("").to_string();
    let mut replaced = false;
    if !id_val.trim().is_empty() {
        for existing in group.children.iter_mut() {
            if existing.tag == new_el.tag && existing.attr(entry.id_key) == Some(id_val.as_str()) {
                *existing = new_el.clone();
                replaced = true;
                break;
            }
        }
    }
    if !replaced {
        group.children.push(new_el);
    }
    // deterministic element order (Java: HashSet order)
    group.children.sort_by(|a, b| {
        let ka = (
            a.tag.clone(),
            a.attr(entry.id_key).unwrap_or("").to_string(),
        );
        let kb = (
            b.tag.clone(),
            b.attr(entry.id_key).unwrap_or("").to_string(),
        );
        ka.cmp(&kb)
    });
    write_xml(&to_us_ascii(&root.render(0)), &out)
}

fn new_database(entry: ItemEntry) -> XmlNode {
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

pub fn write_mod_items(mod_data: &ModData, game_dir: &str) {
    let mut items: Vec<&ModItem> = mod_data.items.iter().collect();
    items.sort_by(|a, b| (&a.path, &a.id).cmp(&(&b.path, &b.id)));
    for item in items {
        let _ = write_item(game_dir, mod_data, item);
    }
}

// ── Icons ─────────────────────────────────────────────────────────────────

pub fn index_icons_from_pak(pak_path: &Path) -> Vec<Icon> {
    let pak_name = pak_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(entries) = read_entries(pak_path) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter(|e| e.name.ends_with(".dds") && e.name.starts_with("Libs/UI/Textures"))
        .filter(|e| !stem_of(&e.name).is_empty())
        .map(|e| Icon {
            path: format!("{pak_name}:{}", e.name),
            data: e.data,
        })
        .collect()
}

pub fn load_mod_icons(data_dir: &Path) -> Vec<Icon> {
    let mut icons = Vec::new();
    if let Ok(rd) = std::fs::read_dir(data_dir) {
        let mut paks: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("pak"))
            })
            .collect();
        paks.sort();
        for pak in paks {
            icons.extend(index_icons_from_pak(&pak));
        }
    }
    icons
}

/// Resolve an item's icon to RGBA pixels (mod first, then base game).
pub fn item_icon_rgba(
    item: &ModItem,
    mod_data: &ModData,
    game: &ModData,
) -> Option<modforge_tex::codec::Rgba> {
    let raw = item.attr_string("icon_id")?;
    let key = if raw == "0" || raw == "replaceme" {
        "crime_investigation_icon".to_string()
    } else {
        raw.to_lowercase()
    };
    let icon = mod_data.get_icon(&key).or_else(|| game.get_icon(&key))?;
    modforge_tex::codec::decode_dds(&icon.data).ok()
}

pub fn has_icon(icon_id: &str, mod_data: &ModData, game: &ModData) -> bool {
    if icon_id.trim().is_empty() {
        return false;
    }
    let key = icon_id.to_lowercase();
    // Java only checked the mod (and returned false for the game itself).
    mod_data.get_icon(&key).is_some() || game.get_icon(&key).is_some()
}

fn write_mod_icons(mod_data: &ModData, game_dir: &str) {
    for icon in &mod_data.icons {
        let out = output_file(game_dir, &icon.path, &mod_data.id);
        if let Some(parent) = out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&out, &icon.data);
    }
}

// ── Manifest ──────────────────────────────────────────────────────────────

pub fn parse_manifest(bytes: &[u8]) -> Option<ModData> {
    let root = parse(bytes)?;
    let text_of = |tag: &str| {
        root.find_deep(tag)
            .map(|n| n.text.trim().to_string())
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
    mod_data.supports_game_versions = versions.iter().map(|n| n.text.trim().to_string()).collect();
    Some(mod_data)
}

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
        let mut el = XmlNode::new("kcd_version");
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

/// Write `mod.manifest` (and create Data/). Unchanged content is left alone.
pub fn write_manifest(game_dir: &str, mod_data: &ModData) -> bool {
    let folder = mod_folder(game_dir, &mod_data.id);
    if std::fs::create_dir_all(folder.join("Data")).is_err() {
        return false;
    }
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
            return true;
        }
    }
    std::fs::write(&manifest, content).is_ok()
}

fn create_from_path(mod_path: &Path) -> ModData {
    match mod_path.file_name() {
        Some(name) => {
            let name = name.to_string_lossy().into_owned();
            ModData::new(&name, &name, "", "", "", "")
        }
        None => ModData::new(&format!("mod_{}", random_string(8)), "", "", "", "", ""),
    }
}

/// None when a manifest exists but its modid is blank.
pub fn load_mod_manifest(mod_path: &Path) -> Option<ModData> {
    let manifest = mod_path.join("mod.manifest");
    if !manifest.exists() {
        return Some(create_from_path(mod_path));
    }
    match std::fs::read(&manifest)
        .ok()
        .and_then(|b| parse_manifest(&b))
    {
        Some(mod_data) => {
            if mod_data.id.trim().is_empty() {
                None
            } else {
                Some(mod_data)
            }
        }
        None => Some(create_from_path(mod_path)),
    }
}

pub fn load_mod(mod_path: &Path) -> Option<ModData> {
    let mut mod_data = load_mod_manifest(mod_path)?;
    mod_data.config = load_mod_config(mod_path);
    mod_data.localizations = load_game_localizations(&mod_path.to_string_lossy());
    mod_data.items = load_items(&mod_path.join("Data"));
    mod_data.icons = load_mod_icons(&mod_path.join("Data"));
    Some(mod_data)
}

// ── Export ────────────────────────────────────────────────────────────────

pub fn export_mod(mod_data: &ModData, game_dir: &str, config_dir: &Path) {
    let folder = mod_folder(game_dir, &mod_data.id);
    let _ = export_backup(&folder, &config_dir.join("Backups"), &mod_data.id, 5);
    write_mod_items(mod_data, game_dir);
    let flagged = starting_inventory_read(&folder);
    let _ = starting_inventory_write_table(
        &mod_staging(game_dir, &mod_data.id).join(&mod_data.id),
        &mod_data.id,
        &flagged,
    );
    write_mod_icons(mod_data, game_dir);
    write_mod_localization(mod_data, game_dir);
    create_mod_paks(mod_data, game_dir);
    pack_localization(mod_data, game_dir);
}

fn write_mod_localization(mod_data: &ModData, game_dir: &str) {
    for (lang, entries) in &mod_data.localizations {
        if entries.is_empty() {
            continue;
        }
        let path = loc_export(game_dir, *lang, &mod_data.id);
        let _ = write_table(entries, &path);
    }
}

fn create_mod_paks(mod_data: &ModData, game_dir: &str) {
    if mod_data.items.is_empty() && mod_data.icons.is_empty() {
        // Java skipped packing entirely with no items (icon-only mods never
        // packed); packing staged icons too is the fix.
        return;
    }
    let stage_root = mod_staging(game_dir, &mod_data.id);
    let Ok(rd) = std::fs::read_dir(&stage_root) else {
        return;
    };
    let mut stage_dirs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    stage_dirs.sort();
    for stage_dir in stage_dirs {
        let stem = stage_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dest = mod_data_dir(game_dir, &mod_data.id).join(format!("{stem}.pak"));
        let _ = pack_folder(&stage_dir, &dest, |_| true);
    }
    let _ = delete_recursively(&stage_root);
}

fn pack_localization(mod_data: &ModData, game_dir: &str) {
    if mod_data.localizations.is_empty() {
        return;
    }
    for lang in Language::valid() {
        let folder = mod_local_dir(game_dir, &mod_data.id).join(format!("{}_xml", lang.name()));
        if folder.is_dir() {
            let dest = PathBuf::from(format!("{}.pak", folder.display()));
            if pack_folder(&folder, &dest, |_| true).is_ok() {
                let _ = delete_recursively(&folder);
            }
        }
    }
}

// ── Item checks ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Finding {
    pub item_id: String,
    pub issue: Issue,
}

pub fn check_mod_items(mod_data: &ModData, game_dir: &str) -> Vec<Finding> {
    let catalog = ItemCatalog::load(Path::new(game_dir));
    let catalog = match &catalog {
        Ok(c) => Some(c),
        Err(e) => {
            return vec![Finding {
                item_id: String::new(),
                issue: Issue {
                    severity: Severity::Warning,
                    check: "Game data".into(),
                    message: e.to_string(),
                    attribute: None,
                },
            }];
        }
    };
    let mut findings = Vec::new();
    let mut checked: Vec<(String, IndexMap<String, String>)> = Vec::new();
    for item in &mod_data.items {
        let tag = item.entry.xml_obj_name;
        if catalog.and_then(|c| c.schema(tag)).is_none() {
            continue;
        }
        let mut attrs: IndexMap<String, String> = IndexMap::new();
        for attr in &item.attributes {
            if !matches!(attr.value, AttrValue::XmlNode(_)) {
                attrs.insert(attr.name.clone(), attr.serialize());
            }
        }
        attrs
            .entry(item.entry.id_key.to_string())
            .or_insert_with(|| item.id.clone());
        for issue in validate_item(tag, &attrs, catalog) {
            findings.push(Finding {
                item_id: item.id.clone(),
                issue,
            });
        }
        checked.push((tag.to_string(), attrs));
    }
    for issue in validate_mod(&checked) {
        findings.push(Finding {
            item_id: String::new(),
            issue,
        });
    }
    findings
}

// ── Forge state ───────────────────────────────────────────────────────────

pub struct Forge {
    pub config_dir: PathBuf,
    pub user_config: UserConfig,
    pub game: ModData,
    pub mods: Vec<ModData>,
    pub ui: crate::localization::UiStrings,
}

impl Forge {
    pub fn new(config_dir: PathBuf) -> Forge {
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
        self.save_user_config();
        self.load_game_data();
        self.scan_mods();
    }

    pub fn load_game_data(&mut self) {
        let game_dir = self.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        self.game.config = load_game_config(&game_dir);
        self.game.localizations = load_game_localizations(&game_dir);
        self.game.items = load_items(&Path::new(&game_dir).join("Data"));
        // Java passed the pak file to a directory scanner, so base icons
        // never loaded; index IPL_GameData.pak directly.
        self.game.icons = index_icons_from_pak(&icons_pak(&game_dir));
    }

    pub fn scan_mods(&mut self) {
        self.mods.clear();
        let game_dir = self.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        let mods_folder = mods_dir(&game_dir);
        let _ = std::fs::create_dir_all(&mods_folder);
        let Ok(rd) = std::fs::read_dir(&mods_folder) else {
            return;
        };
        let mut dirs: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            if let Some(mod_data) = load_mod(&dir) {
                if !self.mods.iter().any(|m| m.id == mod_data.id) {
                    self.mods.push(mod_data);
                }
            }
        }
    }

    pub fn save_user_config(&self) -> bool {
        self.user_config
            .save(&UserConfig::path_in(&self.config_dir))
    }

    pub fn text(&self, key: &str, args: &[&str]) -> String {
        self.ui.get(self.user_config.language, key, args)
    }

    pub fn resolve_local(
        &self,
        mod_index: Option<usize>,
        lang: Language,
        key: &str,
    ) -> Option<String> {
        let mod_map: Option<&LangMap> = mod_index
            .and_then(|i| self.mods.get(i))
            .map(|m| &m.localizations);
        crate::localization::resolve(key, lang, mod_map, &self.game.localizations)
            .map(str::to_string)
    }
}

pub fn escape_attr(s: &str) -> String {
    escape_xml(s)
}

pub const XML_DECL: &str = XML_HEADER;

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(items[0].storm.as_ref().unwrap().rules.len(), 1);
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
        let p = output_file("/game", "Weapons.pak:libs/tables/item.xml", "my_mod");
        assert!(
            p.ends_with("Mods/my_mod/Data/_stage/Weapons/Libs/tables/item.xml"),
            "{}",
            p.display()
        );
        let p = output_file("/game", "", "my_mod");
        assert!(p.ends_with("_stage/my_mod/apple.txt"), "{}", p.display());
    }

    #[test]
    fn export_end_to_end() {
        let dir = std::env::temp_dir().join(format!("modforge-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let game = dir.join("game");
        let config = dir.join("config");
        std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
        let mut m = ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01");
        let entry = ItemEntry::by_class("MiscItem").unwrap();
        let mut item = ModItem::new(
            entry,
            "aaaaaaaa-1111-2222-3333-444444444444",
            "Tables.pak:Libs/Tables/item/item.xml",
        );
        item.attributes.push(Attribute::string(
            "Id",
            "aaaaaaaa-1111-2222-3333-444444444444",
        ));
        item.attributes.push(Attribute::string("Name", "my_apple"));
        m.items.push(item);
        let mut lang = IndexMap::new();
        lang.insert("xx_my_apple".to_string(), "My Apple".to_string());
        m.localizations.insert(Language::ENGLISH, lang);
        assert!(write_manifest(game.to_str().unwrap(), &m));
        export_mod(&m, game.to_str().unwrap(), &config);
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
}
