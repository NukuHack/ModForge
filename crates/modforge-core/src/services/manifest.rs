use crate::cfg::load_mod_config;
use crate::error::{Error, Result};
use crate::localization::load_localizations_with_trivia;
use crate::model::{CarriedEntry, HeldLooseFile, Icon, ModData, ModLoadLevel};
use crate::paths::{canonical_inner_path, child_dirs_ci, existing_child_ci, is_stage_inner};
use crate::util::random_string;
use crate::xml::trivia::TypedTrivia;
use crate::xml::{clean_node, parse, XmlNode};
use std::path::{Path, PathBuf};

use super::icons::load_mod_icons_mode;
use super::icons::IconLoading;
use super::items::load_items_counted_with_trivia;

// ── Manifest ──────────────────────────────────────────────────────────────

#[must_use]
pub fn parse_manifest(bytes: &[u8]) -> Option<ModData> {
    let root = parse(bytes)?;
    // Stage-4 backing: baseline is the cleaned semantic
    // tree (the typed projection diff sync expects), so
    // layout whitespace/padding the model cannot see
    // survives untouched. Forgiving-loader-only shapes
    // refuse and save canonical + warnings.
    let trivia = TypedTrivia::parse_bytes(bytes, clean_node(&root));
    let mut mod_data = parse_manifest_root(root);
    mod_data.manifest_trivia = trivia;
    Some(mod_data)
}

/// Fields + carried tree from a parsed manifest root.
/// The tree rides along in `manifest_tree` so unknown
/// elements/attributes survive form edits, text edits
/// and export (see the field's doc).
fn parse_manifest_root(root: XmlNode) -> ModData {
    // Borrowed field text: ModData::new copies once,
    // instead of text_of allocating a String per field
    // for the constructor to copy again.
    let text_of = |tag: &str| root.find_deep(tag).map_or("", |n| n.text.trim());
    let mut mod_data = ModData::new(
        text_of("modid"),
        text_of("name"),
        text_of("description"),
        text_of("author"),
        text_of("version"),
        text_of("created_on"),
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
    mod_data.manifest_tree = Some(root);
    mod_data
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

/// The manifest text for this model: the carried tree
/// with known fields patched in (unknown elements/attrs
/// and their order preserved), or the canonical manifest
/// when no tree was ever parsed. This is also the mod
/// form's text-mode seed, so what text mode shows is
/// exactly what a save would write.
#[must_use]
pub fn render_manifest(mod_data: &ModData) -> String {
    if let Some((text, _)) = manifest_trivia_render(mod_data, None) {
        return text;
    }
    let root = match &mod_data.manifest_tree {
        Some(tree) => {
            let mut root = tree.clone();
            patch_manifest(&mut root, mod_data);
            root
        }
        None => canonical_manifest_root(mod_data),
    };
    render_manifest_root(&root)
}

/// Edited manifest through a trivia backing: the model's
/// own when it carries a tree, else the on-disk
/// manifest's (a programmatic/merged model patches the
/// disk document, comments included). `None` = no
/// backing or sync/verify refused: canonical render +
/// lossy warnings, never a silently wrong document.
fn manifest_trivia_render(
    mod_data: &ModData,
    existing: Option<&ModData>,
) -> Option<(String, Vec<u8>)> {
    // A model carrying a tree without a backing renders
    // canonical from that tree: falling back to the disk
    // backing would silently drop text-edit unknowns the
    // disk document never had.
    let (tree, trivia) = if mod_data.manifest_tree.is_some() {
        (
            mod_data.manifest_tree.as_ref()?,
            mod_data.manifest_trivia.as_ref()?,
        )
    } else {
        let existing = existing?;
        (
            existing.manifest_tree.as_ref()?,
            existing.manifest_trivia.as_ref()?,
        )
    };
    let mut patched = tree.clone();
    patch_manifest(&mut patched, mod_data);
    let current = clean_node(&patched);
    trivia.render(&current, |text| {
        crate::xml::parse_str(text).is_some_and(|root| clean_node(&root) == current)
    })
}

/// Manifest document text for a root: declaration +
/// rendered tree. One home for render and save.
fn render_manifest_root(root: &XmlNode) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}",
        root.render(0)
    )
}

/// Bare `<kcd_mod>` root with the canonical `xmlns`
/// attrs: the canonical manifest's root and the
/// unknowns reduction of a never-parsed manifest.
fn kcd_mod_root() -> XmlNode {
    let mut root = XmlNode::new("kcd_mod");
    root.attrs.push((
        "xmlns:xsd".into(),
        "http://www.w3.org/2001/XMLSchema".into(),
    ));
    root.attrs.push((
        "xmlns:xsi".into(),
        "http://www.w3.org/2001/XMLSchema-instance".into(),
    ));
    root
}

fn canonical_manifest_root(mod_data: &ModData) -> XmlNode {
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
    let mut root = kcd_mod_root();
    root.children.push(info);
    root.children.push(supports);
    root
}

fn manifest_fields_equal(a: &ModData, b: &ModData) -> bool {
    manifest_fields(a) == manifest_fields(b)
        && a.modifies_level == b.modifies_level
        && a.supports_game_versions == b.supports_game_versions
}

/// Tags the form fields represent, wherever they sit in
/// the tree (mirrors `patch_field`, which sets the first
/// deep match and removes duplicates): everything else
/// in the tree is unknown content the tree carries.
const MANIFEST_KNOWN_TAGS: [&str; 8] = [
    "name",
    "description",
    "author",
    "version",
    "created_on",
    "modid",
    "modifies_level",
    "kcd_version",
];

/// Whether two carried manifest trees hold the same
/// unknown content, ignoring the known-field elements
/// (stale copies the fields supersede). The mod form's
/// dirty check: a text edit that only adds/removes an
/// unknown element is dirty even when every form field
/// is unchanged, and reverting a known field in the
/// form after editing it in text is clean again.
///
/// Borrowed compare, no strip-clones: the reduction the
/// old shape materialized (known-field text cleared,
/// whitespace-only text cleared, plain known-field /
/// `info` / `supports` elements dropped — their presence
/// alone is not content, patching re-adds them; a known
/// element carrying unknown attrs or children stays) is
/// applied as predicates while walking both trees.
/// `None` (no tree ever parsed) compares as the
/// canonical root element with its `xmlns` attrs.
#[must_use]
pub fn manifest_unknowns_equal(a: Option<&XmlNode>, b: Option<&XmlNode>) -> bool {
    // Fast path: identical trees (the clean per-frame
    // dirty check) skip the walk.
    if a == b {
        return true;
    }
    let canonical;
    let a = if let Some(tree) = a {
        tree
    } else {
        canonical = kcd_mod_root();
        &canonical
    };
    let canonical_b;
    let b = if let Some(tree) = b {
        tree
    } else {
        canonical_b = kcd_mod_root();
        &canonical_b
    };
    fn effective_text(node: &XmlNode) -> &str {
        if MANIFEST_KNOWN_TAGS.contains(&node.tag.as_str()) || node.text.trim().is_empty() {
            ""
        } else {
            &node.text
        }
    }
    fn kept(node: &XmlNode) -> bool {
        !((MANIFEST_KNOWN_TAGS.contains(&node.tag.as_str())
            || node.tag == "info"
            || node.tag == "supports")
            && node.attrs.is_empty()
            && effective_text(node).is_empty()
            && !node.children.iter().any(kept))
    }
    fn equal(a: &XmlNode, b: &XmlNode) -> bool {
        a.tag == b.tag && a.attrs == b.attrs && effective_text(a) == effective_text(b) && {
            let mut a_children = a.children.iter().filter(|c| kept(c));
            let mut b_children = b.children.iter().filter(|c| kept(c));
            loop {
                match (a_children.next(), b_children.next()) {
                    (Some(x), Some(y)) if equal(x, y) => {}
                    (None, None) => break true,
                    _ => break false,
                }
            }
        }
    }
    equal(a, b)
}

/// Fields + unknown content: everything a manifest
/// save would write, compared without rendering.
fn manifest_content_equal(a: &ModData, b: &ModData) -> bool {
    manifest_fields_equal(a, b)
        && manifest_unknowns_equal(a.manifest_tree.as_ref(), b.manifest_tree.as_ref())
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
        // Authored padding/casing that already means the
        // field value stays verbatim (trivia save touches
        // only real edits).
        if el.text.trim() != value
            && !(tag == "modifies_level" && el.text.trim().eq_ignore_ascii_case(value))
        {
            value.clone_into(&mut el.text);
        }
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
    // Reuse authored version elements whose text still
    // matches (attrs/children on them survive); only
    // added/changed versions are rebuilt plain.
    let mut old_versions: Vec<XmlNode> = Vec::new();
    supports.children.retain(|c| {
        if c.tag == "version" || c.tag == "kcd_version" {
            old_versions.push(c.clone());
            false
        } else {
            true
        }
    });
    for (offset, version) in mod_data.supports_game_versions.iter().enumerate() {
        let el = if let Some(i) = old_versions
            .iter()
            .position(|old| old.text.trim() == version)
        {
            old_versions.remove(i)
        } else {
            let mut el = XmlNode::new("version");
            el.text.clone_from(version);
            el
        };
        supports.children.insert(insert_at + offset, el);
    }
}

/// Whether the on-disk manifest already matches the
/// model, so a save leaves it byte-identical. With a
/// carried tree the unknown content must match too (a
/// text edit that only touched unknowns still writes);
/// without one the model does not represent unknowns
/// and the disk patch preserves them, so fields alone
/// decide — a programmatic/merged mod must not rewrite
/// a manifest it never parsed.
fn manifest_matches_disk(existing: &ModData, mod_data: &ModData) -> bool {
    if mod_data.manifest_tree.is_none() {
        manifest_fields_equal(existing, mod_data)
    } else {
        manifest_content_equal(existing, mod_data)
    }
}

/// Lossy-shape descriptions for a manifest document.
/// The manifest serializer writes a UTF-8 declaration,
/// so a UTF-8 declaration is preserved, not a lossy
/// shape here (the generic describe says "us-ascii").
fn manifest_shape_warnings(
    bytes: &[u8],
    skip: impl Fn(&crate::xml::LossyShape) -> bool,
) -> Vec<String> {
    crate::xml::lossy_shapes(bytes)
        .iter()
        .filter(|shape| !skip(shape))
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
        .collect()
}

/// Lossy shapes an edited manifest save would drop/move
/// (comments, CRLF, …), as one warning string; empty when
/// the manifest is absent, unparseable (save refuses it), or
/// already matches the model (save leaves it byte-identical).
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
    if manifest_matches_disk(&existing, mod_data) {
        return Vec::new();
    }
    manifest_rewrite_warnings(&bytes, &existing, mod_data)
}

/// Semantic drops patching still causes even through a
/// trivia backing (duplicate known fields removed,
/// version elements not reused, non-bool
/// modifies_level): named, never silent.
fn manifest_semantic_warnings(root: &XmlNode, mod_data: &ModData) -> Vec<String> {
    let mut warnings = Vec::new();
    for tag in [
        "name",
        "description",
        "author",
        "created_on",
        "modid",
        "modifies_level",
    ] {
        let mut found = Vec::new();
        root.find_all_deep(tag, &mut found);
        if found.len() > 1 {
            warnings.push(format!(
                "{} <{tag}> elements: only the first is kept on save",
                found.len()
            ));
        }
    }
    let mut version_els = Vec::new();
    root.find_all_deep("kcd_version", &mut version_els);
    if let Some(supports) = root.find_deep("supports") {
        version_els.extend(supports.children.iter().filter(|c| c.tag == "version"));
    }
    let mut wanted: Vec<&str> = mod_data
        .supports_game_versions
        .iter()
        .map(String::as_str)
        .collect();
    let dropped = version_els.iter().any(|el| {
        let reused = wanted
            .iter()
            .position(|v| *v == el.text.trim())
            .map(|i| wanted.remove(i));
        reused.is_none() && (!el.attrs.is_empty() || !el.children.is_empty())
    });
    if dropped {
        warnings.push(
            "attributes/children on <version>/<kcd_version> elements are dropped on save"
                .to_owned(),
        );
    }
    if let Some(el) = root.find_deep("modifies_level") {
        let value = el.text.trim();
        if !value.eq_ignore_ascii_case("true") && !value.eq_ignore_ascii_case("false") {
            warnings.push(format!(
                "<modifies_level>{value}</modifies_level> is not true/false; it saves as false"
            ));
        }
    }
    warnings
}

/// Lossy-shape warnings for rewriting the manifest at
/// `bytes` (caller has established it does not already
/// match the model, so a save really rewrites it).
fn manifest_rewrite_warnings(bytes: &[u8], existing: &ModData, mod_data: &ModData) -> Vec<String> {
    // Through a trivia backing only the semantic drops
    // remain; canonical fallback drops the shapes too.
    let source_root = mod_data
        .manifest_tree
        .as_ref()
        .or(existing.manifest_tree.as_ref());
    let mut drops =
        source_root.map_or_else(Vec::new, |root| manifest_semantic_warnings(root, mod_data));
    if manifest_trivia_render(mod_data, Some(existing)).is_none() {
        drops.extend(manifest_shape_warnings(bytes, |_| false));
        if let Some(root) = source_root
            && has_underscore_attr(root)
        {
            drops.push("attributes starting with '_' are dropped on save".to_owned());
        }
    }
    if drops.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "mod.manifest edited save will drop/move: {}",
            drops.join("; ")
        )]
    }
}

fn has_underscore_attr(node: &XmlNode) -> bool {
    node.attrs.iter().any(|(name, _)| name.starts_with('_'))
        || node.children.iter().any(has_underscore_attr)
}

/// A manifest parsed back from text-mode XML: the model
/// (fields + carried tree, unknowns included) and the
/// lossy-shape warnings the editor shows live.
#[derive(Debug)]
pub struct ManifestTextParse {
    pub mod_data: ModData,
    pub warnings: Vec<String>,
}

/// Parse mod-form text-mode XML into the manifest model.
/// Strict like the other text editors: malformed XML is
/// an error with line/column (the caller keeps the text
/// intact and blocks switch/save), the root must stay
/// `<kcd_mod>`, and shapes the model drops/moves warn
/// instead of vanishing — duplicate known-field elements
/// (patching keeps the first), a `modifies_level` that
/// is not true/false. Comments/formatting ride the
/// trivia backing and survive the save.
/// Unknown elements/attributes are not warnings: they
/// ride in the carried tree and survive the next form
/// save/export. Field validation (blank name, invalid
/// modid/supported version) stays with the form's save
/// validation, warn-don't-block at parse time.
pub fn manifest_from_xml_text(text: &str) -> std::result::Result<ManifestTextParse, String> {
    let root = crate::xml::parse_str_detailed(text).map_err(|e| e.to_string())?;
    if root.tag != "kcd_mod" {
        return Err(crate::xml::XmlParseError::at_root(
            text,
            format!("expected root element <kcd_mod>, found <{}>", root.tag),
        )
        .to_string());
    }
    // Stage-4 backing from the buffer itself: comments,
    // formatting and root text the user typed survive
    // the switch back to the form and the save, so they
    // are not warnings when the backing carries. The
    // semantic drops patching still causes always warn.
    let trivia = TypedTrivia::parse_str(text, clean_node(&root));
    let mut mod_data = parse_manifest_root(root);
    mod_data.manifest_trivia = trivia;
    let mut warnings = Vec::new();
    if mod_data.manifest_trivia.is_none() {
        // BOM/CRLF excluded like the other text editors:
        // the buffer is LF text, pasting CRLF is not a
        // per-keystroke loss.
        warnings.extend(manifest_shape_warnings(text.as_bytes(), |shape| {
            matches!(
                shape,
                crate::xml::LossyShape::Bom | crate::xml::LossyShape::Crlf
            )
        }));
        if let Some(root) = &mod_data.manifest_tree
            && let Some(warning) = crate::xml::root_text_warning(root)
        {
            warnings.push(warning);
        }
        if let Some(root) = &mod_data.manifest_tree
            && has_underscore_attr(root)
        {
            warnings.push("attributes starting with '_' are dropped on save".to_owned());
        }
    }
    if let Some(root) = &mod_data.manifest_tree {
        warnings.extend(manifest_semantic_warnings(root, &mod_data));
    }
    Ok(ManifestTextParse { mod_data, warnings })
}

/// Write `mod.manifest`. No `Data/` is created here: a mod
/// whose content is localization-only (or whose pak entries
/// are all unrepresented, like a keybind profile + startup
/// Lua) would otherwise grow an empty `Data/` on every
/// save/export; export creates it only when a pak actually
/// lands there. An existing
/// manifest that already matches the model (fields, and
/// unknown content when the model carries a tree) is left
/// byte-for-byte alone; otherwise known fields are patched
/// into the carried tree — or the on-disk tree when the
/// model never parsed one — so unknown fields/elements
/// survive, including unknowns a text edit added, changed
/// or removed; through the trivia backing (stage 4) the
/// patch lands in the original document, so comments,
/// formatting and encoding survive too. An existing
/// non-empty manifest that does not parse is an error, never
/// a silent overwrite. Returns the lossy-shape warnings for
/// a rewrite (see [`manifest_lossy_warnings`]) so callers
/// surface what the edited save dropped.
pub fn write_manifest(game_dir: &str, mod_data: &ModData) -> Result<Vec<String>> {
    // One read + parse: the lossy warnings and the
    // match/patch decision come from the same bytes
    // (this used to call manifest_lossy_warnings, which
    // read and parsed the file, then read and parsed it
    // again here).
    let folder = mod_data.folder_in(game_dir);
    let manifest = existing_child_ci(&folder, "mod.manifest");
    if let Ok(bytes) = std::fs::read(&manifest) {
        if let Some(existing) = parse_manifest(&bytes) {
            if manifest_matches_disk(&existing, mod_data) {
                return Ok(Vec::new());
            }
            let warnings = manifest_rewrite_warnings(&bytes, &existing, mod_data);
            // Stage 4: patch into the original document
            // (model's backing, else the disk one) so
            // comments/formatting/encoding survive.
            if let Some((_, content)) = manifest_trivia_render(mod_data, Some(&existing)) {
                crate::util::write_atomic(&manifest, &content)?;
                return Ok(warnings);
            }
            // Carried tree wins (it holds text edits the
            // disk file does not); a model without one
            // patches the disk tree, preserving unknowns
            // it never represented.
            let mut root = mod_data
                .manifest_tree
                .clone()
                .or(existing.manifest_tree)
                .expect("parse_manifest carries its tree");
            patch_manifest(&mut root, mod_data);
            let content = render_manifest_root(&root);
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
    // No usable existing manifest: the model's own
    // backing still renders in its original encoding.
    let content = manifest_trivia_render(mod_data, None).map_or_else(
        || render_manifest(mod_data).into_bytes(),
        |(_, bytes)| bytes,
    );
    crate::util::write_atomic(&manifest, &content)?;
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
    mod_data.pak_bytes = inventory.pak_bytes;
    mod_data.largest_pak = inventory.largest_pak;
    mod_data.loose_bytes = inventory.loose_bytes;
    mod_data.largest_loose = inventory.largest_loose;
    mod_data.skipped_pak_entries = mod_data.skipped_pak_entries.max(inventory.unreadable_paks);
    for warning in inventory.warnings {
        if !mod_data.load_warnings.contains(&warning) {
            mod_data.load_warnings.push(warning);
        }
    }
}

/// Load `mod.cfg` into the mod, warning once per invalid
/// comment kind (`//`/`#` — the game rejects them; save
/// rewrites them as `;`). Shared by metadata and full load
/// so the warning cannot depend on load level.
fn load_config_with_warnings(mod_data: &mut ModData, mod_path: &Path) {
    mod_data.config = load_mod_config(mod_path);
    let cfg_path = existing_child_ci(mod_path, "mod.cfg");
    if let Ok(bytes) = std::fs::read(&cfg_path) {
        for warning in crate::cfg::invalid_comment_warnings(&String::from_utf8_lossy(&bytes)) {
            let warning = format!("mod.cfg: {warning}");
            if !mod_data.load_warnings.contains(&warning) {
                mod_data.load_warnings.push(warning);
            }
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
    load_config_with_warnings(&mut mod_data, mod_path);
    fill_inventory(&mut mod_data, mod_path);
    mod_data
}

/// Whether export/merge regenerate this pak entry from
/// the pools, so holding its bytes too would only waste
/// RAM. Exactly the represented shapes: table/STORM and
/// localization XML (`is_pool_represented`) — except in
/// `data`/`animations`/`sounds`/`shaders` paks, where
/// export carries table XML verbatim instead of
/// regenerating it — and icon DDS actually in the icon
/// pool (fallback-only loading leaves the rest carried).
fn pool_represents(dest: &str, origin_stem: &str, icons: &[Icon]) -> bool {
    if crate::inventory::is_pool_represented(dest)
        && !["data", "animations", "sounds", "shaders"]
            .iter()
            .any(|stem| origin_stem.eq_ignore_ascii_case(stem))
    {
        return true;
    }
    let Some(inner) = dest.strip_prefix("Data/") else {
        return false;
    };
    inner
        .get(.."libs/ui/textures".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("libs/ui/textures"))
        && crate::util::ends_with_ignore_case(inner, ".dds")
        && icons.iter().any(|icon| {
            icon.path.inner().eq_ignore_ascii_case(inner)
                && icon
                    .path
                    .pak()
                    .is_some_and(|pak| pak.eq_ignore_ascii_case(&format!("{origin_stem}.pak")))
        })
}

/// Hold every unrepresented entry of `paks` in memory.
/// Each pak is `(path, top, origin)` with top `Data` or
/// `Localization` and origin the mod-relative pak path.
/// Unreadable paks/entries count as skipped and warn —
/// never silent: a held set that quietly missed a pak
/// would lose it on delete-then-export.
pub fn collect_carried_from_paks(
    paks: &[(PathBuf, String, String)],
    icons: &[Icon],
) -> (Vec<CarriedEntry>, usize, Vec<String>) {
    let mut carried = Vec::new();
    let mut skipped = 0usize;
    let mut warnings = Vec::new();
    for (pak, top, origin) in paks {
        let stem = pak
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (entries, failures) =
            match crate::pak::read_entries_filtered_partial(pak, |_| true, |_| None) {
                Ok(pair) => pair,
                Err(e) => {
                    skipped += 1;
                    warnings.push(format!(
                        "pak {} could not be read ({e}); its entries are not held in memory",
                        pak.display()
                    ));
                    continue;
                }
            };
        for (name, detail) in failures {
            skipped += 1;
            warnings.push(format!(
                "pak entry {}:{name} could not be read ({detail}); it is not held in memory",
                pak.display()
            ));
        }
        for entry in entries {
            let inner = entry.name.replace('\\', "/");
            if inner.is_empty() || inner.ends_with('/') {
                continue;
            }
            if inner.starts_with('/') || inner.split('/').any(|c| c == ".." || c.contains(':')) {
                skipped += 1;
                warnings.push(format!(
                    "pak entry {}:{inner} has an unsafe path; it is not held in memory",
                    pak.display()
                ));
                continue;
            }
            if top == "Data" && is_stage_inner(&inner) {
                continue;
            }
            let dest = format!("{top}/{}", canonical_inner_path(&inner));
            if pool_represents(&dest, &stem, icons) {
                continue;
            }
            carried.push(CarriedEntry::new(dest, Some(origin.clone()), entry.data));
        }
    }
    (carried, skipped, warnings)
}

/// Hold every loose file of a mod folder in memory:
/// non-pak files under `Data/`/`Localization/` (case
/// variants merged, `Data/_stage` excluded) plus root
/// files except the model-generated manifest/config.
/// Paks are not held as files — their unrepresented
/// entries are [`CarriedEntry`]s. Symlinks are not
/// followed (target could live outside the mod) and
/// unreadable files warn by name: a held set that quietly
/// missed a file would lose it on delete-then-export.
/// Case-variant duplicates of one destination keep the
/// canonical-spelling copy and warn.
#[must_use]
pub fn collect_held_loose(mod_path: &Path) -> (Vec<HeldLooseFile>, Vec<String>) {
    let mut warnings = Vec::new();
    // (dest, path, canonical-spelling rank)
    let mut found: Vec<(String, PathBuf, usize)> = Vec::new();
    fn walk(
        dir: &Path,
        top: &str,
        rank: usize,
        found: &mut Vec<(String, PathBuf, usize)>,
        warnings: &mut Vec<String>,
    ) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        entries.sort();
        for path in entries {
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if meta.file_type().is_symlink() {
                warnings.push(format!(
                    "symlink {} is not held in memory (target could live outside the mod)",
                    path.display()
                ));
                continue;
            }
            if meta.is_dir() {
                if top == "Data" && name.eq_ignore_ascii_case("_stage") {
                    continue;
                }
                walk(&path, &format!("{top}/{name}"), rank, found, warnings);
            } else if meta.is_file() {
                if crate::util::ends_with_ignore_case(&name, ".pak") {
                    continue;
                }
                let dest = format!("{top}/{name}");
                let inner = dest.split_once('/').map_or(dest.as_str(), |(_, i)| i);
                if top.starts_with("Data") && is_stage_inner(inner) {
                    continue;
                }
                found.push((dest, path, rank));
            }
        }
    }
    for (top, dirs) in [
        ("Data", child_dirs_ci(mod_path, "Data")),
        ("Localization", child_dirs_ci(mod_path, "Localization")),
    ] {
        for dir in dirs {
            let canonical = dir.file_name().is_some_and(|n| n.to_string_lossy() == top);
            walk(
                &dir,
                top,
                usize::from(!canonical),
                &mut found,
                &mut warnings,
            );
        }
    }
    // Root files (top level only, like the inventory).
    let mut root: Vec<PathBuf> = std::fs::read_dir(mod_path)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    root.sort();
    for path in root {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if meta.file_type().is_symlink() {
            if !name.eq_ignore_ascii_case("Data") && !name.eq_ignore_ascii_case("Localization") {
                warnings.push(format!(
                    "symlink {} is not held in memory (target could live outside the mod)",
                    path.display()
                ));
            }
            continue;
        }
        if !meta.is_file()
            || crate::util::ends_with_ignore_case(&name, ".pak")
            || name.eq_ignore_ascii_case("mod.manifest")
            || name.eq_ignore_ascii_case("mod.cfg")
        {
            continue;
        }
        found.push((name, path, 0));
    }
    // Canonicalize the top + known inner folders; dedupe
    // case-insensitively, canonical spelling first.
    let mut mapped: Vec<(String, PathBuf, usize)> = found
        .into_iter()
        .map(|(dest, path, rank)| {
            let dest = match dest.split_once('/') {
                Some((top, inner)) => {
                    let top = if top.eq_ignore_ascii_case("Data") {
                        "Data"
                    } else {
                        "Localization"
                    };
                    format!("{top}/{}", canonical_inner_path(inner))
                }
                None => dest,
            };
            (dest, path, rank)
        })
        .collect();
    mapped.sort_by_key(|entry| (entry.2, entry.0.to_lowercase()));
    let mut held: Vec<HeldLooseFile> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (dest, path, _) in mapped {
        if !seen.insert(dest.to_lowercase()) {
            warnings.push(format!(
                "loose file {} duplicates {dest} under another casing; only one copy is held in memory",
                path.display()
            ));
            continue;
        }
        match std::fs::read(&path) {
            Ok(bytes) => held.push(HeldLooseFile::new(dest, bytes)),
            Err(e) => warnings.push(format!(
                "loose file {} could not be read ({e}); it is not held in memory",
                path.display()
            )),
        }
    }
    held.sort_by_key(|entry| entry.dest.to_lowercase());
    (held, warnings)
}

/// Every pak of a mod folder as `(path, top, origin)`:
/// Data/Localization trees (nested paks included, as
/// merge discovery expands them) plus root paks as Data.
/// Sorted for deterministic carried order.
fn mod_paks(mod_path: &Path) -> Vec<(PathBuf, String, String)> {
    let mut paks = Vec::new();
    for (top, dirs) in [
        ("Data", child_dirs_ci(mod_path, "Data")),
        ("Localization", child_dirs_ci(mod_path, "Localization")),
    ] {
        for dir in dirs {
            let mut files = Vec::new();
            crate::pak::collect_files(&dir, &mut files);
            files.sort();
            for file in files {
                if !file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                {
                    continue;
                }
                let rel = file
                    .strip_prefix(&dir)
                    .map(crate::util::slash_path)
                    .unwrap_or_else(|_| {
                        file.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    });
                paks.push((file, top.to_owned(), format!("{top}/{rel}")));
            }
        }
    }
    let mut root_paks: Vec<PathBuf> = std::fs::read_dir(mod_path)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                })
                .collect()
        })
        .unwrap_or_default();
    root_paks.sort();
    for pak in root_paks {
        let name = pak
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        paks.push((pak, "Data".to_owned(), name));
    }
    paks
}

/// A single pak over this size (100 MiB) warns on full
/// load, naming the pak: loading proceeds, but the user
/// hears about the RAM before it is spent.
pub const LARGE_PAK_BYTES: u64 = 100 * 1024 * 1024;
/// A mod whose paks + loose files total over this size (1 GiB) refuses
/// full load without an explicit user confirmation
/// (GUI popup / `--allow-large-mod`): a full load holds
/// the mod's pak and loose content in RAM.
pub const HUGE_MOD_BYTES: u64 = 1024 * 1024 * 1024;

/// Whether a full load may proceed for an over-limit mod.
/// State-like, so an enum, not a bare bool at call sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LargeModLoad {
    /// Refuse with [`TooLargeMod`] (the default posture).
    Refuse,
    /// The user confirmed ("I know what I'm doing").
    Allow,
}

/// A full load refused by the size guard, carrying the
/// exact sizes the GUI popup / CLI error must show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooLargeMod {
    pub id: String,
    pub pak_bytes: u64,
    pub loose_bytes: u64,
    pub largest_pak: Option<(String, u64)>,
    pub largest_loose: Option<(String, u64)>,
}

impl TooLargeMod {
    /// Pak + loose bytes a full load would hold.
    #[must_use]
    pub const fn load_bytes(&self) -> u64 {
        self.pak_bytes + self.loose_bytes
    }
}

impl std::fmt::Display for TooLargeMod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "mod '{}' has {} of pak + loose files (over the {} in-memory load limit); \
             a full load holds its content in RAM — confirm to load it anyway",
            self.id,
            format_bytes(self.load_bytes()),
            format_bytes(HUGE_MOD_BYTES),
        )?;
        if let Some((name, size)) = &self.largest_pak {
            write!(f, "; largest pak {name} is {}", format_bytes(*size))?;
        }
        if let Some((name, size)) = &self.largest_loose
            && *size > LARGE_PAK_BYTES
        {
            write!(f, "; largest loose file {name} is {}", format_bytes(*size))?;
        }
        Ok(())
    }
}

impl std::error::Error for TooLargeMod {}

/// Human size in MiB/GiB, one decimal past 10 units.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        format!("{:.2} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Pak + loose byte totals of a mod folder from file
/// sizes only (the metadata scan's inventory numbers,
/// recomputed for a checked load).
type LoadSizeTotals = (u64, u64, Option<(String, u64)>, Option<(String, u64)>);

fn load_size_totals(mod_path: &Path) -> LoadSizeTotals {
    let inventory = crate::inventory::collect_mod_inventory(mod_path);
    (
        inventory.pak_bytes,
        inventory.loose_bytes,
        inventory.largest_pak,
        inventory.largest_loose,
    )
}

/// The >100 MiB single-pak warning, when the largest pak
/// crosses it. Fires on full load (and pak-merge source
/// load), not on the metadata scan.
#[must_use]
pub fn large_pak_warning(largest_pak: &Option<(String, u64)>) -> Option<String> {
    let (name, size) = largest_pak.as_ref()?;
    (*size > LARGE_PAK_BYTES).then(|| {
        format!(
            "pak {name} is {} (over {}); loading it into memory",
            format_bytes(*size),
            format_bytes(LARGE_PAK_BYTES)
        )
    })
}

/// The >100 MiB single-loose-file warning, same policy
/// as [`large_pak_warning`]: a full load holds the file.
#[must_use]
pub fn large_loose_warning(largest_loose: &Option<(String, u64)>) -> Option<String> {
    let (name, size) = largest_loose.as_ref()?;
    (*size > LARGE_PAK_BYTES).then(|| {
        format!(
            "loose file {name} is {} (over {}); loading it into memory",
            format_bytes(*size),
            format_bytes(LARGE_PAK_BYTES)
        )
    })
}

/// Full load with the size guard: an over-1 GiB mod
/// returns [`TooLargeMod`] unless `large` is
/// [`LargeModLoad::Allow`] (the user's confirmation).
pub fn load_mod_checked(
    mod_path: &Path,
    loading: IconLoading,
    large: LargeModLoad,
) -> std::result::Result<ModData, TooLargeMod> {
    let (pak_bytes, loose_bytes, largest_pak, largest_loose) = load_size_totals(mod_path);
    if pak_bytes + loose_bytes > HUGE_MOD_BYTES && large == LargeModLoad::Refuse {
        return Err(TooLargeMod {
            id: load_mod_manifest(mod_path).id,
            pak_bytes,
            loose_bytes,
            largest_pak,
            largest_loose,
        });
    }
    let mut mod_data = load_mod_with_icon_loading(mod_path, loading);
    mod_data.allow_large_load = large == LargeModLoad::Allow;
    Ok(mod_data)
}

#[must_use]
pub fn load_mod(mod_path: &Path) -> ModData {
    load_mod_with_icon_loading(mod_path, IconLoading::All)
}

#[must_use]
pub fn load_mod_with_icon_loading(mod_path: &Path, loading: IconLoading) -> ModData {
    let mut mod_data = load_mod_manifest(mod_path);
    load_config_with_warnings(&mut mod_data, mod_path);
    (mod_data.localizations, mod_data.localization_trivia) =
        load_localizations_with_trivia(&mod_path.to_string_lossy());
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
    let mut templates = 0usize;
    for dir in &data_dirs {
        let (mut dir_items, dir_skipped, dir_templates, dir_trivia) =
            load_items_counted_with_trivia(dir);
        items.append(&mut dir_items);
        mod_data.table_trivia.extend(dir_trivia);
        skipped += dir_skipped;
        templates += dir_templates;
    }
    if let Some(warning) = super::template_rows_warning(templates) {
        mod_data.load_warnings.push(warning);
    }
    mod_data.items = items;
    mod_data.set_icons(
        data_dirs
            .iter()
            .flat_map(|dir| load_mod_icons_mode(dir, loading))
            .collect(),
    );
    // Hold every pak entry no pool represents: a full
    // load is the whole mod in memory, so deleting the
    // folder afterwards loses nothing export/merge need.
    let (carried, carried_skipped, carried_warnings) =
        collect_carried_from_paks(&mod_paks(mod_path), mod_data.icons());
    mod_data.carried = carried;
    // Hold loose files too, in their own field: deleting
    // the folder after a full load loses neither pak
    // entries nor loose Data/Localization/root files.
    let (held_loose, held_warnings) = collect_held_loose(mod_path);
    mod_data.held_loose = held_loose;
    for warning in held_warnings {
        if !mod_data.load_warnings.contains(&warning) {
            mod_data.load_warnings.push(warning);
        }
    }
    // One incomplete-load count: the same unreadable pak
    // is seen by both the item load and the carried load,
    // so take the larger, never the sum.
    skipped = skipped.max(carried_skipped);
    mod_data.skipped_pak_entries = skipped;
    if skipped > 0 {
        mod_data.load_warnings.push(format!(
            "{skipped} pak entr{} in mod {} could not be read and were skipped — the load is incomplete",
            if skipped == 1 { "y" } else { "ies" },
            mod_data.id
        ));
    }
    for warning in carried_warnings {
        if !mod_data.load_warnings.contains(&warning) {
            mod_data.load_warnings.push(warning);
        }
    }
    fill_inventory(&mut mod_data, mod_path);
    for warning in [
        large_pak_warning(&mod_data.largest_pak),
        large_loose_warning(&mod_data.largest_loose),
    ]
    .into_iter()
    .flatten()
    {
        if !mod_data.load_warnings.contains(&warning) {
            mod_data.load_warnings.push(warning);
        }
    }
    mod_data.load_level = ModLoadLevel::Full;
    mod_data
}

impl ModData {
    /// Load the whole mod into memory if this is a
    /// metadata-only mod, preserving in-memory manifest
    /// fields and config (form edits) plus any pool rows
    /// already added in memory. A mod with no source
    /// folder is in-memory authoritative: marking it
    /// `Full` is the whole job. Every pool reader/mutator
    /// (export, merge, Browser kinds, add-to-mod) goes
    /// through here so an unloaded pool can never pass
    /// for an empty one.
    ///
    /// Refusals stay `Metadata` and warn, never silently
    /// mark `Full` over empty pools: the source folder
    /// is gone (deleted before the full load), or the
    /// mod is over the 1 GiB guard without
    /// `allow_large_load` confirmation.
    pub fn ensure_content_loaded(&mut self, loading: IconLoading) {
        let _ = self.ensure_content_loaded_checked(loading);
    }

    /// Checked form of [`ModData::ensure_content_loaded`]:
    /// `Err(TooLargeMod)` when the size guard refuses.
    pub fn ensure_content_loaded_checked(
        &mut self,
        loading: IconLoading,
    ) -> std::result::Result<(), TooLargeMod> {
        if !self.is_metadata() {
            return Ok(());
        }
        let Some(source) = self.source_folder.clone() else {
            self.load_level = ModLoadLevel::Full;
            return Ok(());
        };
        if !source.is_dir() {
            let warning = format!(
                "mod '{}' was not fully loaded and its folder {} no longer exists; \
                 its content cannot be loaded into memory — restore the folder and load it again",
                self.id,
                source.display()
            );
            if !self.load_warnings.contains(&warning) {
                self.load_warnings.push(warning);
            }
            return Ok(());
        }
        // Size guard from recorded totals; a manifest-only
        // mod has none yet, so measure before deciding.
        if self.load_bytes() == 0 {
            let (pak_bytes, loose_bytes, largest_pak, largest_loose) = load_size_totals(&source);
            self.pak_bytes = pak_bytes;
            self.loose_bytes = loose_bytes;
            self.largest_pak = largest_pak;
            self.largest_loose = largest_loose;
        }
        if self.load_bytes() > HUGE_MOD_BYTES && !self.allow_large_load {
            let error = TooLargeMod {
                id: self.id.clone(),
                pak_bytes: self.pak_bytes,
                loose_bytes: self.loose_bytes,
                largest_pak: self.largest_pak.clone(),
                largest_loose: self.largest_loose.clone(),
            };
            let warning = error.to_string();
            if !self.load_warnings.contains(&warning) {
                self.load_warnings.push(warning);
            }
            return Err(error);
        }
        let mut full = load_mod_with_icon_loading(&source, loading);
        full.allow_large_load = self.allow_large_load;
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
        // The carried manifest tree follows the fields:
        // a text edit's unknown elements must not be
        // clobbered by the disk tree the full load parsed.
        if self.manifest_tree.is_some() {
            full.manifest_tree.clone_from(&self.manifest_tree);
            full.manifest_trivia.clone_from(&self.manifest_trivia);
        }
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
        // Carried entries already in memory (merged copies
        // attached before the load) survive where disk
        // has no entry at that dest.
        for entry in std::mem::take(&mut self.carried) {
            if !full
                .carried
                .iter()
                .any(|e| e.dest.eq_ignore_ascii_case(&entry.dest))
            {
                full.carried.push(entry);
            }
        }
        for warning in std::mem::take(&mut self.load_warnings) {
            if !full.load_warnings.contains(&warning) {
                full.load_warnings.insert(0, warning);
            }
        }
        full.skipped_pak_entries = full.skipped_pak_entries.max(self.skipped_pak_entries);
        *self = full;
        Ok(())
    }
}
