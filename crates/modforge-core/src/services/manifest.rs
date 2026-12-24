use crate::cfg::load_mod_config;
use crate::error::{Error, Result};
use crate::localization::load_game_localizations;
use crate::model::{ModData, ModLoadLevel};
use crate::paths::{child_dirs_ci, existing_child_ci};
use crate::util::random_string;
use crate::xml::{parse, XmlNode};
use std::path::Path;

use super::icons::load_mod_icons_mode;
use super::icons::IconLoading;
use super::items::load_items_counted;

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

/// The manifest's plain text fields, one table for render,
/// patch and equality (was three copies of the field list).
const fn manifest_fields(mod_data: &ModData) -> [(&'static str, &String); 6] {
    [
        ("name", &mod_data.name),
        ("description", &mod_data.description),
        ("author", &mod_data.author),
        ("version", &mod_data.mod_version),
        ("created_on", &mod_data.created_on),
        ("modid", &mod_data.id),
    ]
}

#[must_use]
pub fn render_manifest(mod_data: &ModData) -> String {
    let mut info = XmlNode::new("info");
    for (tag, value) in manifest_fields(mod_data) {
        let mut el = XmlNode::new(tag);
        el.text.clone_from(value);
        info.children.push(el);
    }
    let mut ml = XmlNode::new("modifies_level");
    ml.text = mod_data.modifies_level.to_string();
    info.children.push(ml);
    let mut supports = XmlNode::new("supports");
    for v in &mod_data.supports_game_versions {
        let mut el = XmlNode::new("version");
        el.text.clone_from(v);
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

fn manifest_fields_equal(a: &ModData, b: &ModData) -> bool {
    manifest_fields(a) == manifest_fields(b)
        && a.modifies_level == b.modifies_level
        && a.supports_game_versions == b.supports_game_versions
}

fn find_deep_mut<'a>(node: &'a mut XmlNode, tag: &str) -> Option<&'a mut XmlNode> {
    if node.tag == tag {
        return Some(node);
    }
    node.children.iter_mut().find_map(|c| find_deep_mut(c, tag))
}

/// Set one known field in place: the existing element (where
/// ever it sits, attrs/children kept), duplicates removed, or
/// a new element appended to `<info>`.
fn patch_field(root: &mut XmlNode, info_index: usize, tag: &str, value: &str) {
    fn remove_duplicates(node: &mut XmlNode, tag: &str, kept: &mut bool) {
        node.children.retain(|c| {
            if c.tag == tag {
                if *kept {
                    return false;
                }
                *kept = true;
            }
            true
        });
        for child in &mut node.children {
            remove_duplicates(child, tag, kept);
        }
    }
    let mut kept = false;
    remove_duplicates(root, tag, &mut kept);
    if let Some(el) = find_deep_mut(root, tag) {
        value.clone_into(&mut el.text);
    } else {
        let mut el = XmlNode::new(tag);
        value.clone_into(&mut el.text);
        root.children[info_index].children.push(el);
    }
}

/// Patch known fields into the existing manifest tree,
/// preserving unknown elements/attributes and their order.
/// (Comments/formatting are not in the tree; an unedited
/// manifest is never rewritten at all, see write_manifest.)
fn patch_manifest(root: &mut XmlNode, mod_data: &ModData) {
    let info_index = if let Some(i) = root.children.iter().position(|c| c.tag == "info") {
        i
    } else {
        root.children.insert(0, XmlNode::new("info"));
        0
    };
    for (tag, value) in manifest_fields(mod_data) {
        patch_field(root, info_index, tag, value);
    }
    patch_field(
        root,
        info_index,
        "modifies_level",
        &mod_data.modifies_level.to_string(),
    );
    // Supported versions: replace version/kcd_version children
    // of <supports> in place, keep unknown children. Stray
    // <kcd_version> outside <supports> is represented too.
    fn remove_tag(node: &mut XmlNode, tag: &str) {
        node.children.retain(|c| c.tag != tag);
        for child in &mut node.children {
            remove_tag(child, tag);
        }
    }
    let supports_index = if let Some(i) = root.children.iter().position(|c| c.tag == "supports") {
        i
    } else {
        root.children.push(XmlNode::new("supports"));
        root.children.len() - 1
    };
    for (i, child) in root.children.iter_mut().enumerate() {
        if i != supports_index {
            remove_tag(child, "kcd_version");
        }
    }
    let supports = &mut root.children[supports_index];
    let insert_at = supports
        .children
        .iter()
        .position(|c| c.tag == "version" || c.tag == "kcd_version")
        .unwrap_or(supports.children.len());
    supports
        .children
        .retain(|c| c.tag != "version" && c.tag != "kcd_version");
    for (offset, version) in mod_data.supports_game_versions.iter().enumerate() {
        let mut el = XmlNode::new("version");
        el.text.clone_from(version);
        supports.children.insert(insert_at + offset, el);
    }
}

/// Lossy shapes an edited manifest save would drop/move
/// (comments, CRLF, …), as one warning string; empty when
/// the manifest is absent, unparseable (save refuses it), or
/// already matches the model (save leaves it byte-identical).
/// The manifest serializer writes a UTF-8 declaration, so a
/// UTF-8 declaration is preserved, not a lossy shape here.
#[must_use]
pub fn manifest_lossy_warnings(game_dir: &str, mod_data: &ModData) -> Vec<String> {
    let folder = mod_data.folder_in(game_dir);
    let manifest = existing_child_ci(&folder, "mod.manifest");
    let Ok(bytes) = std::fs::read(&manifest) else {
        return Vec::new();
    };
    let Some(existing) = parse_manifest(&bytes) else {
        return Vec::new();
    };
    if manifest_fields_equal(&existing, mod_data) {
        return Vec::new();
    }
    let shapes: Vec<String> = crate::xml::lossy_shapes(&bytes)
        .iter()
        .filter_map(|shape| match shape {
            crate::xml::LossyShape::DeclarationEncoding(enc)
                if enc.eq_ignore_ascii_case("utf-8") =>
            {
                None
            }
            crate::xml::LossyShape::DeclarationEncoding(enc) => Some(format!(
                "declaration encoding {enc:?} rewritten as \"UTF-8\""
            )),
            other => Some(other.describe()),
        })
        .collect();
    if shapes.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "mod.manifest edited save will drop/move: {}",
            shapes.join("; ")
        )]
    }
}

/// Write `mod.manifest`. No `Data/` is created here: a mod
/// whose content is localization-only (or whose pak entries
/// are all unrepresented, like a keybind profile + startup
/// Lua) would otherwise grow an empty `Data/` on every
/// save/export; export creates it only when a pak actually
/// lands there. An existing
/// manifest whose fields already match the model is left
/// byte-for-byte alone; otherwise known fields are patched
/// in place so unknown fields/elements survive. An existing
/// non-empty manifest that does not parse is an error, never
/// a silent overwrite. Returns the lossy-shape warnings for
/// a rewrite (see [`manifest_lossy_warnings`]) so callers
/// surface what the edited save dropped.
pub fn write_manifest(game_dir: &str, mod_data: &ModData) -> Result<Vec<String>> {
    let warnings = manifest_lossy_warnings(game_dir, mod_data);
    let folder = mod_data.folder_in(game_dir);
    let manifest = existing_child_ci(&folder, "mod.manifest");
    if let Ok(bytes) = std::fs::read(&manifest) {
        if let Some(existing) = parse_manifest(&bytes) {
            if manifest_fields_equal(&existing, mod_data) {
                return Ok(Vec::new());
            }
            let mut root = parse(&bytes).expect("parse_manifest succeeded");
            patch_manifest(&mut root, mod_data);
            let content = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}",
                root.render(0)
            );
            crate::util::write_atomic(&manifest, content.as_bytes())?;
            return Ok(warnings);
        }
        if !bytes.iter().all(u8::is_ascii_whitespace) {
            return Err(Error::msg(format!(
                "refusing to overwrite unparseable manifest {}",
                manifest.display()
            )));
        }
    }
    crate::util::write_atomic(&manifest, render_manifest(mod_data).as_bytes())?;
    Ok(Vec::new())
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

/// Load a mod's manifest fields. A missing manifest is a
/// plain folder mod (folder-name identity, no warning). A
/// manifest that exists but cannot be used — unreadable,
/// unparseable, or a blank/invalid modid — keeps the mod
/// visible under its folder name but records a
/// `load_warnings` entry naming the file and the failure:
/// silently resetting to defaults hid the corruption until
/// save/export refused to overwrite the file. Parsed fields
/// survive an invalid modid (only the id falls back, so
/// save/export/delete stay inside Mods/).
#[must_use]
pub fn load_mod_manifest(mod_path: &Path) -> ModData {
    let manifest = existing_child_ci(mod_path, "mod.manifest");
    let fallback = |warning: String| {
        let mut mod_data = create_from_path(mod_path);
        mod_data.load_warnings.push(warning);
        mod_data
    };
    let mut mod_data = if manifest.exists() {
        match std::fs::read(&manifest) {
            Err(e) => fallback(format!(
                "could not read manifest {}: {e} — showing folder-name defaults; fix the file before saving/exporting",
                manifest.display()
            )),
            Ok(bytes) => match parse_manifest(&bytes) {
                None => {
                    let empty = bytes.iter().all(u8::is_ascii_whitespace);
                    fallback(if empty {
                        format!(
                            "manifest {} is empty — showing folder-name defaults",
                            manifest.display()
                        )
                    } else {
                        format!(
                            "manifest {} does not parse as XML — showing folder-name defaults; fix the file, save/export refuse to overwrite it",
                            manifest.display()
                        )
                    })
                }
                Some(mut mod_data) => {
                // Folder name != modid is common and resolved by manifest
                // everywhere; warn only when a sibling folder named
                // exactly the modid also exists, which is the ambiguous
                // setup that used to make export/delete hit that folder.
                if crate::mods::mod_id_valid(&mod_data.id)
                    && mod_path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy() != mod_data.id)
                    && mod_path
                        .parent()
                        .is_some_and(|parent| parent.join(&mod_data.id).is_dir())
                {
                    mod_data.load_warnings.push(format!(
                        "mod folder {} declares modid {:?} but a folder named {:?} also exists — ModForge resolves by manifest to {}; rename one folder to remove the ambiguity",
                        mod_path.display(),
                        mod_data.id,
                        mod_data.id,
                        mod_path.display()
                    ));
                }
                if !crate::mods::mod_id_valid(&mod_data.id) {
                    let folder_id = create_from_path(mod_path).id;
                    mod_data.load_warnings.push(format!(
                        "manifest {} has a blank/invalid modid {:?} — using folder name {folder_id:?} as the mod id; fix the manifest before saving/exporting",
                        manifest.display(),
                        mod_data.id
                    ));
                    mod_data.id = folder_id;
                    if mod_data.name.is_empty() {
                        mod_data.name.clone_from(&mod_data.id);
                    }
                }
                    mod_data
                }
            },
        }
    } else {
        create_from_path(mod_path)
    };
    mod_data.source_folder = Some(mod_path.to_path_buf());
    // Manifest only: pools are not loaded. Callers that
    // need them go through `load_mod_metadata` /
    // `load_mod` / `ensure_content_loaded`.
    mod_data.load_level = ModLoadLevel::Metadata;
    mod_data
}

/// Fill the all-kinds content inventory from the folder
/// (loose files + pak central directories, no
/// decompression). Unreadable paks warn and count as
/// skipped: an inventory that silently missed a pak
/// would call a non-empty mod empty.
fn fill_inventory(mod_data: &mut ModData, mod_path: &Path) {
    let inventory = crate::inventory::collect_mod_inventory(mod_path);
    mod_data.content = inventory.counts;
    mod_data.skipped_pak_entries = mod_data.skipped_pak_entries.max(inventory.unreadable_paks);
    for warning in inventory.warnings {
        if !mod_data.load_warnings.contains(&warning) {
            mod_data.load_warnings.push(warning);
        }
    }
}

/// Metadata load: manifest + config + content inventory,
/// NO item/localization/icon pools. This is what the
/// mods scan loads for every installed mod; pools load
/// on demand via [`ModData::ensure_content_loaded`].
#[must_use]
pub fn load_mod_metadata(mod_path: &Path) -> ModData {
    let mut mod_data = load_mod_manifest(mod_path);
    mod_data.config = load_mod_config(mod_path);
    fill_inventory(&mut mod_data, mod_path);
    mod_data
}

#[must_use]
pub fn load_mod(mod_path: &Path) -> ModData {
    load_mod_with_icon_loading(mod_path, IconLoading::All)
}

#[must_use]
pub fn load_mod_with_icon_loading(mod_path: &Path, loading: IconLoading) -> ModData {
    let mut mod_data = load_mod_manifest(mod_path);
    mod_data.config = load_mod_config(mod_path);
    mod_data.localizations = load_game_localizations(&mod_path.to_string_lossy());
    // Case-variant Data folders (a stupid mod shipping
    // `data/x.pak` beside loose files in `Data/`) all load:
    // on case-sensitive filesystems picking one spelling
    // silently hid the other folder's paks.
    let mut data_dirs = child_dirs_ci(mod_path, "Data");
    if data_dirs.is_empty() {
        data_dirs.push(mod_path.join("Data"));
    }
    if data_dirs.len() > 1 {
        mod_data.load_warnings.push(format!(
            "case-variant Data folders merged on load: {}",
            data_dirs
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut items = Vec::new();
    let mut skipped = 0usize;
    for dir in &data_dirs {
        let (mut dir_items, dir_skipped) = load_items_counted(dir);
        items.append(&mut dir_items);
        skipped += dir_skipped;
    }
    mod_data.items = items;
    mod_data.skipped_pak_entries = skipped;
    if skipped > 0 {
        mod_data.load_warnings.push(format!(
            "{skipped} pak entr{} in mod {} could not be read and were skipped — the load is incomplete",
            if skipped == 1 { "y" } else { "ies" },
            mod_data.id
        ));
    }
    mod_data.set_icons(
        data_dirs
            .iter()
            .flat_map(|dir| load_mod_icons_mode(dir, loading))
            .collect(),
    );
    fill_inventory(&mut mod_data, mod_path);
    mod_data.load_level = ModLoadLevel::Full;
    mod_data
}

impl ModData {
    /// Load the parsed pools if this is a metadata-only
    /// mod, preserving in-memory manifest fields and
    /// config (form edits) plus any pool rows already
    /// added in memory. A mod with no source folder is
    /// in-memory authoritative: marking it `Full` is the
    /// whole job. Every pool reader/mutator (export,
    /// merge, Browser kinds, add-to-mod) goes through
    /// here so an unloaded pool can never pass for an
    /// empty one.
    pub fn ensure_content_loaded(&mut self, loading: IconLoading) {
        if !self.is_metadata() {
            return;
        }
        let Some(source) = self.source_folder.clone() else {
            self.load_level = ModLoadLevel::Full;
            return;
        };
        let mut full = load_mod_with_icon_loading(&source, loading);
        // In-memory identity/config win over disk: the
        // form may hold unsaved edits. An empty config
        // means "never loaded" (manifest-only load), not
        // "cleared" — the pool config is not editable in
        // the GUI, so disk wins then.
        full.id.clone_from(&self.id);
        full.name.clone_from(&self.name);
        full.description.clone_from(&self.description);
        full.author.clone_from(&self.author);
        full.mod_version.clone_from(&self.mod_version);
        full.created_on.clone_from(&self.created_on);
        full.modifies_level = self.modifies_level;
        full.supports_game_versions
            .clone_from(&self.supports_game_versions);
        if !self.config.is_empty() {
            full.config.clone_from(&self.config);
        }
        full.source_folder.clone_from(&self.source_folder);
        full.target_folder.clone_from(&self.target_folder);
        // Pool rows added before the load (defense in
        // depth: GUI mutators ensure first, core callers
        // might not) survive on top of the disk pools.
        for item in std::mem::take(&mut self.items) {
            full.add_item(item);
        }
        for (lang, entries) in std::mem::take(&mut self.localizations) {
            full.add_local(lang, entries);
        }
        let icons = self.take_icons();
        for icon in icons {
            if !full.icons().iter().any(|i| i.path == icon.path) {
                full.push_icon(icon);
            }
        }
        for warning in std::mem::take(&mut self.load_warnings) {
            if !full.load_warnings.contains(&warning) {
                full.load_warnings.insert(0, warning);
            }
        }
        full.skipped_pak_entries = full.skipped_pak_entries.max(self.skipped_pak_entries);
        *self = full;
    }
}
