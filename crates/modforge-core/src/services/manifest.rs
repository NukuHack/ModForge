use crate::cfg::load_mod_config;
use crate::error::Result;
use crate::localization::load_game_localizations;
use crate::model::ModData;
use crate::paths::mod_folder;
use crate::util::random_string;
use crate::xml::{parse, XmlNode};
use std::path::Path;

use super::icons::load_mod_icons_mode;
use super::icons::IconLoading;
use super::items::load_items;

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
