//! Merge several loaded mods into one new mod.
//!
//! Git-style, without a base: everything that appears in only one mod or is
//! identical across mods merges silently; the rest becomes a [`Conflict`]
//! the user resolves by picking one mod's value (or typing a custom value
//! for plain text / number fields). Conflicts are granular: config keys,
//! localization keys, single item *attributes*, icons and loose files, so a
//! "3 vs 4" on one attribute does not drag in the rest of the item.

use crate::language::Language;
use crate::model::{AttrValue, Attribute, ItemBody, ItemPath, ModData};
use crate::paths::{mod_data_dir, mod_folder, mod_local_dir};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConflictKey {
    /// lowercased cvar name
    Config(String),
    /// language pak stem, key
    Loc(String, String),
    Icon(String),
    /// "class|id|path", attribute name
    ItemAttr(String, String),
    /// "class|id|path"
    ItemBody(String),
    /// "class|id" present under several paths
    DuplicateId(String),
    /// relative path (lowercased, `/` separators)
    File(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    Config,
    Localization,
    Icon,
    ItemAttribute,
    ItemBody,
    DuplicateId,
    File,
}

impl ConflictKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            ConflictKind::Config => "Config",
            ConflictKind::Localization => "Text",
            ConflictKind::Icon => "Icon",
            ConflictKind::ItemAttribute => "Item attribute",
            ConflictKind::ItemBody => "Item",
            ConflictKind::DuplicateId => "Duplicate id",
            ConflictKind::File => "File",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    /// index into the `mods` slice given to [`plan`] / [`build`]
    pub mod_index: usize,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct Conflict {
    pub key: ConflictKey,
    pub kind: ConflictKind,
    pub title: String,
    pub context: String,
    pub candidates: Vec<Candidate>,
    /// a custom value may be typed instead of picking a candidate
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Mod(usize),
    Custom(String),
    /// duplicate-id conflicts only: keep every path's version
    KeepBoth,
    /// loose-file conflicts only: automated strategy for this file
    Loose(LooseStrategy),
}

/// Automated handling for loose files several mods ship at the
/// same path with different content. `Manual` (default) is the
/// existing behaviour: a conflict the user picks per file, never
/// a silent drop. The others apply to every loose collision
/// unless a per-file [`Choice`] overrides them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LooseStrategy {
    #[default]
    Manual,
    /// Last mod in merge order wins (load-order intuition:
    /// later overrides earlier), the rest are overwritten.
    Whatever,
    /// Keep every version, renamed `name__<modid>.ext`.
    /// Renamed game files no longer load under the original
    /// path — good for licences/docs, not for game data.
    KeepAll,
    /// One combined file at the original path: header plus a
    /// section per mod. Text files only; binary falls back to
    /// [`LooseStrategy::KeepAll`] with a warning. Documentation
    /// value; the game will not parse the combined form.
    SumBy,
}

impl LooseStrategy {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            LooseStrategy::Manual => "Manual pick",
            LooseStrategy::Whatever => "Whatever (last wins)",
            LooseStrategy::KeepAll => "Keep all (rename)",
            LooseStrategy::SumBy => "Sum by (combine text)",
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct MergeOptions {
    pub loose: LooseStrategy,
}

/// One loose file to write into the merged folder: copied from
/// `source`, or generated `content` (sum-by combined files).
#[derive(Debug, Clone)]
pub struct LooseCopy {
    pub source: Option<PathBuf>,
    /// entry inside a source `.pak` (pak path, inner path),
    /// extracted at apply time instead of copied loose
    pub pak_entry: Option<(PathBuf, String)>,
    pub dest: PathBuf,
    pub content: Option<Vec<u8>>,
}

impl LooseCopy {
    const fn copy(source: PathBuf, dest: PathBuf) -> Self {
        Self {
            source: Some(source),
            pak_entry: None,
            dest,
            content: None,
        }
    }
    const fn pak(pak: PathBuf, inner: String, dest: PathBuf) -> Self {
        Self {
            source: None,
            pak_entry: Some((pak, inner)),
            dest,
            content: None,
        }
    }
    const fn generated(dest: PathBuf, content: Vec<u8>) -> Self {
        Self {
            source: None,
            pak_entry: None,
            dest,
            content: Some(content),
        }
    }
}

/// One loose-file candidate: a file on disk or an entry inside
/// a source mod's `.pak`, both headed for the same dest path.
#[derive(Clone)]
struct FileSrc {
    mod_index: usize,
    dest: PathBuf,
    size: u64,
    kind: FileSrcKind,
}

#[derive(Clone)]
enum FileSrcKind {
    Loose(PathBuf),
    Pak(PathBuf, String),
}

impl FileSrc {
    fn read(&self) -> Vec<u8> {
        match &self.kind {
            FileSrcKind::Loose(p) => std::fs::read(p).unwrap_or_default(),
            FileSrcKind::Pak(p, inner) => crate::pak::read_entry(p, inner)
                .ok()
                .flatten()
                .unwrap_or_default(),
        }
    }
    /// Streamed content hash (never holds a large file in RAM).
    fn content_hash(&self) -> u64 {
        use std::io::Read as _;
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let feed = |hash: &mut u64, data: &[u8]| {
            for byte in data {
                *hash ^= u64::from(*byte);
                *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        match &self.kind {
            FileSrcKind::Loose(p) => {
                if let Ok(mut f) = std::fs::File::open(p) {
                    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
                    loop {
                        match f.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => feed(&mut hash, &buf[..n]),
                        }
                    }
                }
            }
            FileSrcKind::Pak(p, inner) => {
                if let Ok(Some((h, _))) = crate::pak::hash_entry(p, inner) {
                    return h;
                }
            }
        }
        hash
    }
    fn to_copy(&self, dest: PathBuf) -> LooseCopy {
        match &self.kind {
            FileSrcKind::Loose(p) => LooseCopy::copy(p.clone(), dest),
            FileSrcKind::Pak(p, inner) => LooseCopy::pak(p.clone(), inner.clone(), dest),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MergeStats {
    pub items: usize,
    pub config: usize,
    pub localization: usize,
    pub icons: usize,
    pub files: usize,
    /// subset of `files`: textures (.dds incl. split parts, .png, …)
    pub textures: usize,
    /// subset of `files`: audio (.ogg/.wav/.bank/…)
    pub audio: usize,
    /// entries present in several mods with identical content
    pub identical: usize,
    /// items present in several mods that merged without a conflict
    pub auto_merged_items: usize,
    /// same class+id under several paths (kept, or awaiting a pick)
    pub duplicate_ids: usize,
}

#[derive(Debug, Default, Clone)]
pub struct ModMergePlan {
    pub conflicts: Vec<Conflict>,
    pub warnings: Vec<String>,
    pub stats: MergeStats,
    /// mods with nothing loaded (probably not loaded yet)
    pub empty_mods: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct MergeMeta {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub created: String,
}

#[derive(Debug)]
pub struct MergeOutput {
    pub data: ModData,
    /// loose files to write into the new mod folder
    pub copies: Vec<LooseCopy>,
    pub stats: MergeStats,
    /// human-readable provenance for `merge-provenance.txt` in the
    /// merged folder (ignored by the game; the editor does not need it)
    pub provenance: String,
}

#[derive(Default)]
struct Run {
    conflicts: Vec<Conflict>,
    warnings: Vec<String>,
    errors: Vec<String>,
    stats: MergeStats,
    /// loose-file strategy mapping lines for the provenance file
    loose_notes: Vec<String>,
}

fn item_key(class: &str, id: &str, path: &ItemPath) -> String {
    format!("{class}|{id}|{path}")
}

fn fingerprint(data: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

fn mod_label(m: &ModData) -> String {
    if m.name.trim().is_empty() {
        m.id.clone()
    } else {
        m.name.clone()
    }
}

/// Resolve a text-like field. Identical values pass; differing ones need a
/// choice, otherwise a conflict is recorded and the first value stands in.
#[allow(
    clippy::too_many_arguments,
    reason = "one call per field kind; bundling hides the conflict data"
)]
fn pick_text<S: std::hash::BuildHasher>(
    r: &mut Run,
    key: ConflictKey,
    kind: ConflictKind,
    title: &str,
    context: &str,
    vals: &[(usize, String)],
    choices: &HashMap<ConflictKey, Choice, S>,
) -> String {
    let first = vals[0].1.clone();
    if vals.iter().all(|(_, v)| *v == first) {
        if vals.len() > 1 {
            r.stats.identical += 1;
        }
        return first;
    }
    match choices.get(&key) {
        Some(Choice::Custom(s)) => return s.clone(),
        Some(Choice::Mod(i)) => {
            if let Some((_, v)) = vals.iter().find(|(m, _)| m == i) {
                return v.clone();
            }
        }
        None | Some(Choice::KeepBoth | Choice::Loose(_)) => {}
    }
    r.conflicts.push(Conflict {
        key,
        kind,
        title: title.to_owned(),
        context: context.to_owned(),
        candidates: vals
            .iter()
            .map(|(m, v)| Candidate {
                mod_index: *m,
                value: v.clone(),
            })
            .collect(),
        editable: true,
    });
    first
}

fn sanitize_modid(id: &str) -> String {
    let clean: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "mod".into()
    } else {
        clean
    }
}

/// `dir/name.ext` + modid -> `dir/name__<modid>.ext`
/// (no extension: `dir/name__<modid>`; dotfiles keep their name).
fn keep_all_dest(dest: &std::path::Path, modid: &str) -> PathBuf {
    let name = dest
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let renamed = match name.rfind('.') {
        Some(dot) if dot > 0 => format!(
            "{}__{}{}",
            &name[..dot],
            sanitize_modid(modid),
            &name[dot..]
        ),
        _ => format!("{name}__{}", sanitize_modid(modid)),
    };
    dest.with_file_name(renamed)
}

fn is_text(data: &[u8]) -> bool {
    !data.contains(&0)
        && std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)).is_ok()
}

/// Comment prefix for sum-by headers/separators, by extension.
fn comment_prefix(dest: &std::path::Path) -> Option<&'static str> {
    let ext = dest.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "lua" | "sql" => "-- ",
        "cfg" | "ini" => "; ",
        "txt" | "md" | "py" | "sh" | "toml" | "yaml" | "yml" | "properties" => "# ",
        "js" | "ts" | "java" | "c" | "h" | "cpp" | "hpp" | "rs" | "cs" => "// ",
        _ => return None,
    })
}

fn sum_by_content(
    dest: &std::path::Path,
    parts: &[(String, String, Vec<u8>)], // (modid, label, content)
) -> Vec<u8> {
    let path = dest.to_string_lossy().replace('\\', "/");
    let ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let xml = matches!(
        ext.as_str(),
        "xml" | "html" | "htm" | "ent" | "mtl" | "adb" | "manifest" | "ui"
    );
    let prefix = comment_prefix(dest).unwrap_or("");
    let line = |text: &str| -> String {
        if xml {
            format!("<!-- {text} -->\n")
        } else {
            format!("{prefix}{text}\n")
        }
    };
    let mut out = String::new();
    out.push_str(&line(&format!("Merged by ModForge: {path}")));
    out.push_str(&line(&format!(
        "Combined from {} mod(s); sections below, in merge order. Documentation form — the game will not parse this combined file.",
        parts.len()
    )));
    for (modid, label, content) in parts {
        out.push('\n');
        out.push_str(&line(&format!("===== {modid} ({label}) =====")));
        out.push_str(&String::from_utf8_lossy(content));
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.into_bytes()
}

/// Split-DDS part suffix of a dest path: `tex.dds` -> "",
/// `tex.dds.1` / `tex.dds.a` / `tex.dds.12a` -> ".1" / ".a" /
/// ".12a", anything else -> None. The whole set (main + mips +
/// alpha) is one texture and must merge as a unit: picking or
/// renaming one part without the rest corrupts the texture.
fn dds_part_suffix(dest: &std::path::Path) -> Option<String> {
    let name = dest.file_name()?.to_str()?.to_ascii_lowercase();
    let pos = name.rfind(".dds")?;
    let suffix = &name[pos + 4..];
    if suffix.is_empty() {
        return Some(String::new());
    }
    let part = suffix.strip_prefix('.')?;
    let digits = part.trim_end_matches('a');
    let alpha = part.len() - digits.len();
    (alpha <= 1
        && (digits.is_empty() && alpha == 1
            || !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())))
    .then(|| suffix.to_owned())
}

/// Base dest of a split-DDS part (`tex.dds.1` -> `tex.dds`).
fn dds_base(dest: &std::path::Path) -> PathBuf {
    match dds_part_suffix(dest) {
        Some(suffix) if !suffix.is_empty() => {
            let text = dest.to_string_lossy();
            PathBuf::from(&text[..text.len() - suffix.len()])
        }
        _ => dest.to_path_buf(),
    }
}

fn count_file(stats: &mut MergeStats, dest: &std::path::Path) {
    stats.files += 1;
    let name = dest
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().to_ascii_lowercase());
    if dds_part_suffix(dest).is_some()
        || [".png", ".jpg", ".jpeg", ".tga", ".bmp", ".tif", ".tiff"]
            .iter()
            .any(|e| name.ends_with(e))
    {
        stats.textures += 1;
    } else if [".ogg", ".wav", ".bank", ".mp3", ".flac"]
        .iter()
        .any(|e| name.ends_with(e))
    {
        stats.audio += 1;
    }
}

fn run<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: MergeOptions,
    out: &mut ModData,
) -> (Run, Vec<LooseCopy>) {
    let mut r = Run::default();

    // ── config (cvar names are case-insensitive) ─────────────────────
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (String, Vec<(usize, String)>)> = HashMap::new();
    for (mi, m) in mods.iter().enumerate() {
        for (k, v) in &m.config {
            let lk = k.to_ascii_lowercase();
            if !groups.contains_key(&lk) {
                order.push(lk.clone());
                groups.insert(lk.clone(), (k.clone(), Vec::new()));
            }
            if let Some(g) = groups.get_mut(&lk) {
                g.1.push((mi, v.clone()));
            }
        }
    }
    for lk in &order {
        let Some((display, vals)) = groups.get(lk) else {
            continue;
        };
        let v = pick_text(
            &mut r,
            ConflictKey::Config(lk.clone()),
            ConflictKind::Config,
            display,
            "mod.cfg",
            vals,
            choices,
        );
        out.config.insert(display.clone(), v);
        r.stats.config += 1;
    }

    // ── localization ─────────────────────────────────────────────────
    let mut langs: HashMap<String, Language> = HashMap::new();
    let mut loc_order: Vec<(String, String)> = Vec::new();
    let mut loc: HashMap<(String, String), Vec<(usize, String)>> = HashMap::new();
    for (mi, m) in mods.iter().enumerate() {
        for (lang, entries) in &m.localizations {
            let stem = lang.pak_stem().to_owned();
            langs.insert(stem.clone(), *lang);
            for (k, v) in entries {
                let key = (stem.clone(), k.clone());
                if !loc.contains_key(&key) {
                    loc_order.push(key.clone());
                }
                loc.entry(key).or_default().push((mi, v.clone()));
            }
        }
    }
    for key in &loc_order {
        let Some(vals) = loc.get(key) else {
            continue;
        };
        let v = pick_text(
            &mut r,
            ConflictKey::Loc(key.0.clone(), key.1.clone()),
            ConflictKind::Localization,
            &key.1,
            &key.0,
            vals,
            choices,
        );
        if let Some(lang) = langs.get(&key.0) {
            out.localizations
                .entry(*lang)
                .or_default()
                .insert(key.1.clone(), v);
            r.stats.localization += 1;
        }
    }

    // ── icons ────────────────────────────────────────────────────────
    let mut icon_order: Vec<ItemPath> = Vec::new();
    let mut icons: HashMap<ItemPath, Vec<(usize, usize)>> = HashMap::new();
    for (mi, m) in mods.iter().enumerate() {
        for (ii, icon) in m.icons.iter().enumerate() {
            if !icons.contains_key(&icon.path) {
                icon_order.push(icon.path);
            }
            icons.entry(icon.path).or_default().push((mi, ii));
        }
    }
    for path in &icon_order {
        let Some(refs) = icons.get(path) else {
            continue;
        };
        let (fm, fi) = refs[0];
        let first = &mods[fm].icons[fi];
        let fp = fingerprint(&first.data);
        let same = refs
            .iter()
            .all(|(m, i)| fingerprint(&mods[*m].icons[*i].data) == fp);
        let chosen = if same {
            if refs.len() > 1 {
                r.stats.identical += 1;
            }
            first
        } else {
            let key = ConflictKey::Icon(path.to_string());
            match choices.get(&key) {
                Some(Choice::Mod(want)) if refs.iter().any(|(m, _)| m == want) => {
                    let (m, i) = refs
                        .iter()
                        .find(|(m, _)| m == want)
                        .copied()
                        .unwrap_or((fm, fi));
                    &mods[m].icons[i]
                }
                _ => {
                    r.conflicts.push(Conflict {
                        key,
                        kind: ConflictKind::Icon,
                        title: path.to_string(),
                        context: "icon".into(),
                        candidates: refs
                            .iter()
                            .map(|(m, i)| Candidate {
                                mod_index: *m,
                                value: format!(
                                    "{} bytes · #{:08x}",
                                    mods[*m].icons[*i].data.len(),
                                    fingerprint(&mods[*m].icons[*i].data) & 0xffff_ffff
                                ),
                            })
                            .collect(),
                        editable: false,
                    });
                    first
                }
            }
        };
        out.icons.push(chosen.clone());
        r.stats.icons += 1;
    }

    // ── items ────────────────────────────────────────────────────────
    let mut item_order: Vec<(String, String, ItemPath)> = Vec::new();
    let mut items: HashMap<(String, String, ItemPath), Vec<(usize, usize)>> = HashMap::new();
    let mut by_id: HashMap<(String, String), Vec<(usize, ItemPath)>> = HashMap::new();
    for (mi, m) in mods.iter().enumerate() {
        for (ii, item) in m.items.iter().enumerate() {
            let key = (item.entry.class.to_owned(), item.id.clone(), item.path);
            if !items.contains_key(&key) {
                item_order.push(key.clone());
            }
            items.entry(key).or_default().push((mi, ii));
            by_id
                .entry((item.entry.class.to_owned(), item.id.clone()))
                .or_default()
                .push((mi, item.path));
        }
    }
    for key in &item_order {
        let Some(refs) = items.get(key) else {
            continue;
        };
        let (fm, fi) = refs[0];
        let first = &mods[fm].items[fi];
        let all_same = refs
            .iter()
            .all(|(m, i)| first.same_content(&mods[*m].items[*i]));
        r.stats.items += 1;
        if all_same {
            if refs.len() > 1 {
                r.stats.identical += 1;
            }
            out.items.push(first.clone());
            continue;
        }
        let ikey = item_key(&key.0, &key.1, &key.2);
        let all_attrs = refs
            .iter()
            .all(|(m, i)| matches!(mods[*m].items[*i].body, ItemBody::Attributes(_)));
        if !all_attrs {
            // Storm / mixed bodies: whole-item pick.
            let ckey = ConflictKey::ItemBody(ikey);
            let picked = match choices.get(&ckey) {
                Some(Choice::Mod(want)) => refs.iter().find(|(m, _)| m == want).copied(),
                _ => None,
            };
            if let Some((m, i)) = picked {
                out.items.push(mods[m].items[i].clone());
            } else {
                r.conflicts.push(Conflict {
                    key: ckey,
                    kind: ConflictKind::ItemBody,
                    title: key.1.clone(),
                    context: format!("{} · {}", key.0, key.2),
                    candidates: refs
                        .iter()
                        .map(|(m, i)| Candidate {
                            mod_index: *m,
                            value: match &mods[*m].items[*i].body {
                                ItemBody::Attributes(a) => format!("{} attributes", a.len()),
                                ItemBody::Storm(_) => "STORM definition".into(),
                            },
                        })
                        .collect(),
                    editable: false,
                });
                out.items.push(first.clone());
            }
            continue;
        }
        // Attribute-level merge: union of attribute names, per-attribute pick.
        let mut names: Vec<&'static str> = Vec::new();
        for (m, i) in refs {
            if let ItemBody::Attributes(attrs) = &mods[*m].items[*i].body {
                for a in attrs {
                    if !names.contains(&a.name) {
                        names.push(a.name);
                    }
                }
            }
        }
        let mut merged: Vec<Attribute> = Vec::new();
        for name in names {
            let mut have: Vec<(usize, &Attribute)> = Vec::new();
            for (m, i) in refs {
                if let ItemBody::Attributes(attrs) = &mods[*m].items[*i].body
                    && let Some(a) = attrs.iter().find(|a| a.name == name)
                {
                    have.push((*m, a));
                }
            }
            let fa = have[0].1;
            if have.iter().all(|(_, a)| a.value == fa.value) {
                merged.push(fa.clone());
                continue;
            }
            let ckey = ConflictKey::ItemAttr(ikey.clone(), name.to_owned());
            let editable = matches!(fa.value, AttrValue::Double(_) | AttrValue::Str(_));
            let resolved = match choices.get(&ckey) {
                Some(Choice::Mod(want)) => have
                    .iter()
                    .find(|(m, _)| m == want)
                    .map(|(_, a)| (*a).clone()),
                Some(Choice::Custom(text)) if editable => match &fa.value {
                    AttrValue::Double(_) => {
                        if let Ok(n) = text.trim().parse::<f64>() {
                            Some(Attribute {
                                name,
                                value: AttrValue::Double(n),
                            })
                        } else {
                            r.errors
                                .push(format!("'{text}' is not a number ({} / {name})", key.1));
                            None
                        }
                    }
                    _ => Some(Attribute {
                        name,
                        value: AttrValue::Str(text.clone()),
                    }),
                },
                _ => None,
            };
            if let Some(a) = resolved {
                merged.push(a);
            } else {
                r.conflicts.push(Conflict {
                    key: ckey,
                    kind: ConflictKind::ItemAttribute,
                    title: format!("{} · {name}", key.1),
                    context: format!("{} · {}", key.0, key.2),
                    candidates: have
                        .iter()
                        .map(|(m, a)| Candidate {
                            mod_index: *m,
                            value: a.display_value(),
                        })
                        .collect(),
                    editable,
                });
                merged.push(fa.clone());
            }
        }
        let mut item = first.clone();
        item.body = ItemBody::Attributes(merged);
        out.items.push(item);
        r.stats.auto_merged_items += 1;
    }
    // Same class+id under several paths: the game loads every
    // version, so this is never silently dropped. Identical
    // bodies dedupe to one; differing bodies are a conflict —
    // keep both paths, or keep only one mod's version.
    let mut dup_keys: Vec<(String, String)> = by_id.keys().cloned().collect();
    dup_keys.sort();
    for (class, id) in dup_keys {
        let list = &by_id[&(class.clone(), id.clone())];
        let paths: HashSet<&ItemPath> = list.iter().map(|(_, p)| p).collect();
        if paths.len() < 2 {
            continue;
        }
        let idxs: Vec<usize> = out
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.entry.class == class && it.id == id)
            .map(|(i, _)| i)
            .collect();
        if idxs.len() < 2 {
            continue;
        }
        r.stats.duplicate_ids += 1;
        let first_body = out.items[idxs[0]].body.clone();
        if idxs.iter().all(|i| out.items[*i].body == first_body) {
            // identical under several paths: one copy is enough
            r.stats.identical += 1;
            let drop: HashSet<usize> = idxs[1..].iter().copied().collect();
            let mut n = 0;
            out.items.retain(|_| {
                let keep = !drop.contains(&n);
                n += 1;
                keep
            });
            r.stats.items -= drop.len();
            continue;
        }
        let ckey = ConflictKey::DuplicateId(format!("{class}|{id}"));
        match choices.get(&ckey) {
            Some(Choice::KeepBoth) => {
                r.warnings.push(format!(
                    "{class} '{id}' kept under {} paths; both versions will load in game.",
                    idxs.len()
                ));
            }
            Some(Choice::Mod(want)) => {
                let keep_paths: HashSet<ItemPath> = list
                    .iter()
                    .filter(|(m, _)| m == want)
                    .map(|(_, p)| *p)
                    .collect();
                let before = out.items.len();
                out.items.retain(|it| {
                    !(it.entry.class == class && it.id == id) || keep_paths.contains(&it.path)
                });
                r.stats.items -= before - out.items.len();
            }
            _ => {
                let mut cands: Vec<Candidate> = Vec::new();
                for (m, path) in list {
                    if !cands
                        .iter()
                        .any(|c: &Candidate| c.mod_index == *m && c.value == path.to_string())
                    {
                        cands.push(Candidate {
                            mod_index: *m,
                            value: path.to_string(),
                        });
                    }
                }
                r.conflicts.push(Conflict {
                    key: ckey,
                    kind: ConflictKind::DuplicateId,
                    title: id.clone(),
                    context: format!(
                        "{class} · same id under {} paths; keep both or one mod's",
                        idxs.len()
                    ),
                    candidates: cands,
                    editable: false,
                });
            }
        }
    }

    // ── loose files ──────────────────────────────────────────────────
    // Everything under Data/ and Localization/, plus extra files at
    // the mod root (readmes etc.), preserving paths — including
    // entries inside source .paks, which merge like loose files.
    // Represented content is not copied twice: manifest/config are
    // regenerated, table XML / icons / localization text already
    // loaded into ModData merge through items/icons/text, and
    // generated localization tables come from the merged text.
    // Only genuinely unmergeable entries (unsafe inner paths,
    // unreadable paks, 0-byte vanilla .tbl) are skipped, each
    // warned individually — never a whole pak.
    let mut copies: Vec<LooseCopy> = Vec::new();
    if !game_dir.trim().is_empty() {
        let mut file_order: Vec<String> = Vec::new();
        let mut files: HashMap<String, Vec<FileSrc>> = HashMap::new();
        // (mod, top, rel, kind, size) candidates before classification
        let mut candidates: Vec<(usize, &'static str, String, FileSrcKind, u64)> = Vec::new();
        for (mi, m) in mods.iter().enumerate() {
            let folder = mod_folder(game_dir, &m.id);
            let roots = [
                (mod_data_dir(game_dir, &m.id), "Data"),
                (mod_local_dir(game_dir, &m.id), "Localization"),
                (folder, ""),
            ];
            for (root, top) in roots {
                let mut list = Vec::new();
                crate::pak::collect_files(&root, &mut list);
                list.sort();
                for f in list {
                    let Ok(rel) = f.strip_prefix(&root) else {
                        continue;
                    };
                    let rel_s = rel.to_string_lossy().replace('\\', "/");
                    let low = rel_s.to_ascii_lowercase();
                    if top.is_empty()
                        && (rel_s.contains('/')
                            || matches!(
                                low.as_str(),
                                "mod.manifest" | "mod.cfg" | "merge-provenance.txt"
                            ))
                    {
                        continue;
                    }
                    if low.starts_with("_stage/") {
                        continue;
                    }
                    if crate::util::ends_with_ignore_case(&low, ".pak") {
                        match crate::pak::entry_index(&f) {
                            Ok(entries) => {
                                for (inner, size) in entries {
                                    let inner = inner.replace('\\', "/");
                                    if inner.is_empty() || inner.ends_with('/') {
                                        continue;
                                    }
                                    candidates.push((
                                        mi,
                                        if top.is_empty() { "Data" } else { top },
                                        inner.clone(),
                                        FileSrcKind::Pak(f.clone(), inner),
                                        size,
                                    ));
                                }
                            }
                            Err(e) => r.warnings.push(format!(
                                "'{}' ships {top}/{rel_s} but it cannot be read ({e}); its entries are skipped.",
                                mod_label(m)
                            )),
                        }
                        continue;
                    }
                    let size = std::fs::metadata(&f).map_or(0, |md| md.len());
                    candidates.push((mi, top, rel_s, FileSrcKind::Loose(f), size));
                }
            }
        }
        for (mi, top, rel_s, kind, size) in candidates {
            let m = mods[mi];
            let low = rel_s.to_ascii_lowercase();
            let is_pak = matches!(kind, FileSrcKind::Pak(..));
            // unsafe inner path (pak entry escaping the folder)
            if rel_s.starts_with('/') || rel_s.split('/').any(|c| c == ".." || c.contains(':')) {
                r.warnings.push(format!(
                    "'{}' has unsafe path {top}/{rel_s}; skipped.",
                    mod_label(m)
                ));
                continue;
            }
            if low.starts_with("_stage/") {
                continue;
            }
            let file_name = low.rsplit('/').next().unwrap_or(&low);
            // generated localization tables: merged text regenerates them
            if top == "Localization"
                && (file_name.starts_with("text__") || file_name.contains("_xml__"))
                && crate::util::ends_with_ignore_case(&low, ".xml")
            {
                continue;
            }
            if is_pak {
                // already represented in ModData: table/storm XML
                // parsed into items, localization text into text,
                // loaded icons into icons — merging those again as
                // loose files would duplicate them on export.
                let represented = (top == "Data"
                    && (low.starts_with("libs/tables/") || low.starts_with("libs/storm/"))
                    && crate::util::ends_with_ignore_case(&low, ".xml"))
                    || (top == "Localization" && crate::util::ends_with_ignore_case(&low, ".xml"))
                    || (top == "Data"
                        && low.starts_with("libs/ui/textures")
                        && crate::util::ends_with_ignore_case(&low, ".dds")
                        && m.icons
                            .iter()
                            .any(|i| i.path.inner().eq_ignore_ascii_case(&rel_s)));
                if represented {
                    continue;
                }
            }
            // 0-byte vanilla-named .tbl crashes startup (1.5.6):
            // never carry it into the merged mod.
            if low.starts_with("libs/tables/") && crate::util::ends_with_ignore_case(&low, ".tbl") {
                let stem = file_name.strip_suffix(".tbl").unwrap_or(file_name);
                if size == 0 && !stem.contains("__") {
                    r.warnings.push(format!(
                        "'{}' has 0-byte {top}/{rel_s} (vanilla table name): it crashes game startup, so it is dropped from the merge.",
                        mod_label(m)
                    ));
                    continue;
                }
                if size > 0 {
                    r.warnings.push(format!(
                        "'{}' has binary {top}/{rel_s}; it is preserved in the folder but export does not pack non-empty .tbl files.",
                        mod_label(m)
                    ));
                }
            }
            if low.starts_with("libs/tables/") && crate::util::ends_with_ignore_case(&low, ".xml") {
                let stem = file_name.strip_suffix(".xml").unwrap_or(file_name);
                if !stem.contains("__") {
                    r.warnings.push(format!(
                        "'{}' loose {top}/{rel_s} overrides a whole vanilla table (not a __patch); it is carried as-is.",
                        mod_label(m)
                    ));
                }
            }
            let dest = if top.is_empty() {
                PathBuf::from(&rel_s)
            } else {
                PathBuf::from(top).join(&rel_s)
            };
            let key = dest
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase();
            if !files.contains_key(&key) {
                file_order.push(key.clone());
            }
            files.entry(key).or_default().push(FileSrc {
                mod_index: mi,
                dest,
                size,
                kind,
            });
        }
        // Group dests into merge units: a split-DDS set
        // (tex.dds + .1/.a/.1a parts) is one unit, everything
        // else is a single-file unit. Collision, identical
        // dedupe and strategies all act on the whole unit, so
        // a texture is never half one mod's and half another's,
        // and keep-all renames every part together.
        let mut unit_order: Vec<String> = Vec::new();
        // unit key -> per-mod variants: (mod, [(suffix, src)])
        type Variant = (usize, Vec<(String, FileSrc)>);
        let mut units: HashMap<String, Vec<Variant>> = HashMap::new();
        for key in &file_order {
            let Some(srcs) = files.get(key) else { continue };
            for src in srcs {
                let (unit_key, suffix) = match dds_part_suffix(&src.dest) {
                    Some(suffix) => (
                        dds_base(&src.dest)
                            .to_string_lossy()
                            .replace('\\', "/")
                            .to_ascii_lowercase(),
                        suffix,
                    ),
                    None => (key.clone(), String::new()),
                };
                if !units.contains_key(&unit_key) {
                    unit_order.push(unit_key.clone());
                }
                let variants = units.entry(unit_key).or_default();
                match variants.iter_mut().find(|(m, _)| *m == src.mod_index) {
                    Some((_, parts)) => {
                        // same mod, same part twice (loose + pak):
                        // keep the first, they target one dest
                        if !parts.iter().any(|(suf, _)| *suf == suffix) {
                            parts.push((suffix, src.clone()));
                        }
                    }
                    None => variants.push((src.mod_index, vec![(suffix, src.clone())])),
                }
            }
        }
        // every dest name that exists, so keep-all renames never
        // collide with a real file or each other
        let mut reserved: HashSet<String> = file_order.iter().cloned().collect();
        let (mut n_whatever, mut n_keep_all, mut n_sum_by) = (0usize, 0usize, 0usize);
        for unit_key in &unit_order {
            let Some(variants) = units.get(unit_key) else {
                continue;
            };
            // group identical variants: same part set, same sizes,
            // same streamed hashes — size checked before hashing,
            // contents never held in RAM (sum-by text excepted)
            type Sig = Vec<(String, u64, u64)>;
            let sig_of = |parts: &[(String, FileSrc)]| -> Sig {
                let mut sig: Sig = parts
                    .iter()
                    .map(|(suf, src)| (suf.clone(), src.size, src.content_hash()))
                    .collect();
                sig.sort();
                sig
            };
            let mut groups: Vec<(Sig, Vec<&Variant>)> = Vec::new();
            if variants.len() == 1 {
                groups.push((Vec::new(), vec![&variants[0]]));
            } else {
                for v in variants {
                    // cheap pre-check: differing part/size layout
                    // cannot be identical, skip hashing those
                    let layout: Vec<(String, u64)> = {
                        let mut l: Vec<_> =
                            v.1.iter()
                                .map(|(suf, src)| (suf.clone(), src.size))
                                .collect();
                        l.sort();
                        l
                    };
                    let found = groups.iter_mut().find(|g| {
                        g.0.len() == layout.len()
                            && g.0
                                .iter()
                                .zip(&layout)
                                .all(|(a, b)| a.0 == b.0 && a.1 == b.1)
                            && g.0 == sig_of(&v.1)
                    });
                    match found {
                        Some(g) => g.1.push(v),
                        None => groups.push((sig_of(&v.1), vec![v])),
                    }
                }
            }
            let first_variant = &groups[0].1[0].1;
            let base_dest = dds_base(&first_variant[0].1.dest);
            let dest_s = base_dest.to_string_lossy().replace('\\', "/");
            let is_dds_set = first_variant.len() > 1
                || variants.iter().any(|(_, parts)| parts.len() > 1)
                || dds_part_suffix(&first_variant[0].1.dest).is_some_and(|suf| !suf.is_empty());
            let emit = |r: &mut Run,
                        copies: &mut Vec<LooseCopy>,
                        parts: &[(String, FileSrc)],
                        rename_base: Option<PathBuf>| {
                for (suffix, src) in parts {
                    let dest = match &rename_base {
                        Some(base) => {
                            let mut text = base.to_string_lossy().into_owned();
                            text.push_str(suffix);
                            PathBuf::from(text)
                        }
                        None => src.dest.clone(),
                    };
                    count_file(&mut r.stats, &dest);
                    copies.push(src.to_copy(dest));
                }
            };
            if groups.len() == 1 {
                if variants.len() > 1 {
                    r.stats.identical += 1;
                }
                emit(&mut r, &mut copies, first_variant, None);
                continue;
            }
            let ckey = ConflictKey::File(unit_key.clone());
            let strategy = match choices.get(&ckey) {
                Some(Choice::Loose(s)) => *s,
                _ => options.loose,
            };
            if let Some(Choice::Mod(want)) = choices.get(&ckey)
                && let Some((_, parts)) = variants.iter().find(|(m, _)| m == want)
            {
                emit(&mut r, &mut copies, parts, None);
                continue;
            }
            let variant_label = |parts: &[(String, FileSrc)]| -> String {
                let bytes: u64 = parts.iter().map(|(_, s)| s.size).sum();
                if parts.len() > 1 {
                    format!("{} parts · {bytes} bytes", parts.len())
                } else {
                    format!("{bytes} bytes")
                }
            };
            match strategy {
                LooseStrategy::Manual => {
                    r.conflicts.push(Conflict {
                        key: ckey,
                        kind: ConflictKind::File,
                        title: dest_s,
                        context: if is_dds_set {
                            "split-DDS texture (whole set)".into()
                        } else {
                            "loose file".into()
                        },
                        candidates: groups
                            .iter()
                            .map(|g| Candidate {
                                mod_index: g.1[0].0,
                                value: variant_label(&g.1[0].1),
                            })
                            .collect(),
                        editable: false,
                    });
                    emit(&mut r, &mut copies, first_variant, None);
                }
                LooseStrategy::Whatever => {
                    let winner = &groups.last().expect("groups non-empty").1[0];
                    n_whatever += 1;
                    r.loose_notes.push(format!(
                        "whatever: {dest_s} <- {} (last in merge order; {} version(s) overwritten)",
                        mods[winner.0].id,
                        groups.len() - 1
                    ));
                    emit(&mut r, &mut copies, &winner.1, None);
                }
                LooseStrategy::KeepAll | LooseStrategy::SumBy => {
                    // sum-by: single text file only; a DDS set or
                    // binary falls back to keep-all for the unit
                    let single_text: Option<Vec<(String, String, Vec<u8>)>> = if strategy
                        == LooseStrategy::SumBy
                        && groups.iter().all(|g| g.1[0].1.len() == 1)
                    {
                        let parts: Vec<_> = groups
                            .iter()
                            .map(|g| {
                                let (mi, parts) = g.1[0];
                                (
                                    mods[*mi].id.clone(),
                                    mod_label(mods[*mi]),
                                    parts[0].1.read(),
                                )
                            })
                            .collect();
                        parts.iter().all(|p| is_text(&p.2)).then_some(parts)
                    } else {
                        None
                    };
                    if let Some(parts) = single_text {
                        n_sum_by += 1;
                        r.loose_notes.push(format!(
                            "sum-by: {dest_s} <- combined {}",
                            parts
                                .iter()
                                .map(|p| p.0.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                        count_file(&mut r.stats, &base_dest);
                        copies.push(LooseCopy::generated(
                            base_dest.clone(),
                            sum_by_content(&base_dest, &parts),
                        ));
                    } else {
                        if strategy == LooseStrategy::SumBy {
                            r.warnings.push(format!(
                                "{dest_s} is binary{}, so sum-by fell back to keep-all renaming for it.",
                                if is_dds_set { " (split-DDS set)" } else { "" }
                            ));
                        }
                        n_keep_all += 1;
                        for g in &groups {
                            let (mi, parts) = g.1[0];
                            // rename the base, parts follow with
                            // their suffixes: tex__a.dds, tex__a.dds.1
                            let mut base = keep_all_dest(&base_dest, &mods[*mi].id);
                            let mut n = 2;
                            let collides = |base: &PathBuf, reserved: &HashSet<String>| {
                                parts.iter().any(|(suffix, _)| {
                                    reserved.contains(
                                        &format!(
                                            "{}{}",
                                            base.to_string_lossy().replace('\\', "/"),
                                            suffix
                                        )
                                        .to_ascii_lowercase(),
                                    )
                                })
                            };
                            while collides(&base, &reserved) {
                                let stem = keep_all_dest(&base_dest, &mods[*mi].id);
                                let name = stem
                                    .file_name()
                                    .map_or_else(String::new, |x| x.to_string_lossy().into_owned());
                                let renamed = match name.rfind('.') {
                                    Some(dot) if dot > 0 => {
                                        format!("{}__{}{}", &name[..dot], n, &name[dot..])
                                    }
                                    _ => format!("{name}__{n}"),
                                };
                                base = stem.with_file_name(renamed);
                                n += 1;
                            }
                            for (suffix, _) in parts {
                                reserved.insert(
                                    format!(
                                        "{}{}",
                                        base.to_string_lossy().replace('\\', "/"),
                                        suffix
                                    )
                                    .to_ascii_lowercase(),
                                );
                            }
                            r.loose_notes.push(format!(
                                "keep-all: {dest_s} ({}) -> {}{}",
                                mods[*mi].id,
                                base.to_string_lossy().replace('\\', "/"),
                                if parts.len() > 1 {
                                    format!(" (+{} parts)", parts.len() - 1)
                                } else {
                                    String::new()
                                }
                            ));
                            emit(&mut r, &mut copies, parts, Some(base));
                        }
                    }
                }
            }
        }
        if n_whatever > 0 {
            r.warnings.push(format!(
                "Loose files (whatever): {n_whatever} collision(s) resolved last-in-merge-order wins; overwritten versions are not in the merged mod."
            ));
        }
        if n_keep_all > 0 {
            r.warnings.push(format!(
                "Loose files (keep-all): {n_keep_all} collision(s) renamed name__<modid>.ext; renamed game files will not load under the original path."
            ));
        }
        if n_sum_by > 0 {
            r.warnings.push(format!(
                "Loose files (sum-by): {n_sum_by} text collision(s) combined into one file each; the game will not parse the combined form."
            ));
        }
    }
    (r, copies)
}

fn base_output(mods: &[&ModData], meta: &MergeMeta) -> ModData {
    let names: Vec<String> = mods.iter().map(|m| mod_label(m)).collect();
    let mut out = ModData::new(
        &meta.id,
        &meta.name,
        &format!("Merged from: {}", names.join(", ")),
        &meta.author,
        &meta.version,
        &meta.created,
    );
    // supports = versions every source claims (union would claim
    // versions some source never supported); empty intersection
    // (e.g. disjoint ranges) falls back to union, plan() warns.
    let mut inter: Vec<String> = mods
        .first()
        .map(|m| m.supports_game_versions.clone())
        .unwrap_or_default();
    for m in &mods[1.min(mods.len())..] {
        inter.retain(|v| m.supports_game_versions.contains(v));
    }
    if inter.is_empty() {
        for m in mods {
            for v in &m.supports_game_versions {
                if !out.supports_game_versions.contains(v) {
                    out.supports_game_versions.push(v.clone());
                }
            }
        }
    } else {
        out.supports_game_versions = inter;
    }
    for m in mods {
        out.modifies_level |= m.modifies_level;
    }
    out
}

/// Analyze: what merges silently, what conflicts, what looks odd.
#[must_use]
pub fn plan(mods: &[&ModData], game_dir: &str) -> ModMergePlan {
    plan_with(mods, game_dir, MergeOptions::default())
}

#[must_use]
pub fn plan_with(mods: &[&ModData], game_dir: &str, options: MergeOptions) -> ModMergePlan {
    let meta = MergeMeta {
        id: "merged".into(),
        name: "merged".into(),
        author: String::new(),
        version: "1.0".into(),
        created: String::new(),
    };
    let mut out = base_output(mods, &meta);
    let (r, _) = run(mods, game_dir, &HashMap::new(), options, &mut out);
    let mut warnings = r.warnings;
    let empty_mods: Vec<usize> = mods
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.items.is_empty()
                && m.config.is_empty()
                && m.localizations.is_empty()
                && m.icons.is_empty()
        })
        .map(|(i, _)| i)
        .collect();
    for i in &empty_mods {
        warnings.push(format!(
            "'{}' has no loaded content (nothing to merge from it).",
            mod_label(mods[*i])
        ));
    }
    {
        let mut seen: HashSet<&str> = HashSet::new();
        for m in mods {
            if !seen.insert(m.id.as_str()) {
                warnings.push(format!(
                    "'{}' is selected more than once (self-merge); duplicates merge as identical.",
                    mod_label(m)
                ));
            }
        }
        let sets: HashSet<&Vec<String>> = mods.iter().map(|m| &m.supports_game_versions).collect();
        if sets.len() > 1 {
            warnings.push("Source mods declare different supported game versions; the merged mod keeps only versions all of them claim (union if none overlap — check the manifest).".into());
        }
    }
    for m in mods {
        if m.modifies_level {
            warnings.push(format!(
                "'{}' modifies a level; the merged mod will be flagged the same way.",
                mod_label(m)
            ));
        }
    }
    ModMergePlan {
        conflicts: r.conflicts,
        warnings,
        stats: r.stats,
        empty_mods,
    }
}

/// Build the merged mod. Fails while any conflict is unresolved.
pub fn build<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    meta: &MergeMeta,
) -> Result<MergeOutput, String> {
    build_with(mods, game_dir, choices, MergeOptions::default(), meta)
}

pub fn build_with<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: MergeOptions,
    meta: &MergeMeta,
) -> Result<MergeOutput, String> {
    if mods.len() < 2 {
        return Err("Select at least two mods to merge.".into());
    }
    let mut out = base_output(mods, meta);
    let (r, copies) = run(mods, game_dir, choices, options, &mut out);
    if let Some(e) = r.errors.first() {
        return Err(e.clone());
    }
    if !r.conflicts.is_empty() {
        return Err(format!(
            "{} conflict(s) still unresolved.",
            r.conflicts.len()
        ));
    }
    let mut provenance = format!(
        "Merged by ModForge on {} into '{}' ({}).\nSelection order (candidate/load order):\n",
        meta.created, meta.name, meta.id
    );
    for (i, m) in mods.iter().enumerate() {
        use std::fmt::Write as _;
        let _ = writeln!(
            provenance,
            "{}. {} ({}) version {}",
            i + 1,
            mod_label(m),
            m.id,
            m.mod_version
        );
    }
    {
        use std::fmt::Write as _;
        let _ = write!(
            provenance,
        "Result: {} items, {} config, {} text, {} icons, {} loose files, {} identical duplicates, {} duplicate ids.\n\
         Original mods were not modified. This file is ignored by the game.\n",
        r.stats.items,
        r.stats.config,
        r.stats.localization,
        r.stats.icons,
        r.stats.files,
        r.stats.identical,
            r.stats.duplicate_ids
        );
    }
    if options.loose != LooseStrategy::Manual || !r.loose_notes.is_empty() {
        use std::fmt::Write as _;
        let _ = writeln!(
            provenance,
            "Loose-file strategy: {} (per-file picks override).",
            options.loose.label()
        );
        for note in &r.loose_notes {
            let _ = writeln!(provenance, "  {note}");
        }
    }
    Ok(MergeOutput {
        data: out,
        copies,
        stats: r.stats,
        provenance,
    })
}

/// Copy merged loose files + provenance into the new mod folder.
/// Preflight first (every source readable, every dest inside the
/// folder); on any failure, files already copied by this call are
/// removed again so no half-merged output is left behind.
pub fn apply_copies(
    folder: &std::path::Path,
    copies: &[LooseCopy],
    provenance: &str,
) -> Result<(), String> {
    for copy in copies {
        let rel = &copy.dest;
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("unsafe merge destination: {}", rel.display()));
        }
        if let Some(src) = &copy.source {
            std::fs::metadata(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
        }
        if let Some((pak, _)) = &copy.pak_entry {
            std::fs::metadata(pak).map_err(|e| format!("cannot read {}: {e}", pak.display()))?;
        }
    }
    let mut done: Vec<PathBuf> = Vec::new();
    let attempt = |done: &mut Vec<PathBuf>| -> Result<(), String> {
        for copy in copies {
            let dest = folder.join(&copy.dest);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            let tmp = dest.with_extension("merge-tmp");
            match (&copy.source, &copy.pak_entry, &copy.content) {
                (_, _, Some(content)) => std::fs::write(&tmp, content)
                    .map_err(|e| format!("cannot write {}: {e}", dest.display()))?,
                (Some(src), _, None) => {
                    std::fs::copy(src, &tmp)
                        .map_err(|e| format!("cannot copy {}: {e}", src.display()))?;
                }
                (None, Some((pak, inner)), None) => {
                    let data = crate::pak::read_entry(pak, inner)
                        .map_err(|e| format!("cannot read {}:{inner}: {e}", pak.display()))?
                        .ok_or_else(|| format!("missing pak entry {}:{inner}", pak.display()))?;
                    std::fs::write(&tmp, &data)
                        .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
                }
                (None, None, None) => {
                    return Err(format!("empty merge copy: {}", dest.display()));
                }
            }
            std::fs::rename(&tmp, &dest)
                .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
            done.push(dest);
        }
        let prov = folder.join("merge-provenance.txt");
        crate::util::write_atomic(&prov, provenance.as_bytes())
            .map_err(|e| format!("cannot write provenance: {e}"))?;
        done.push(prov);
        Ok(())
    };
    if let Err(e) = attempt(&mut done) {
        for f in done {
            let _ = std::fs::remove_file(f);
        }
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_mod(id: &str, kv: &[(&str, &str)]) -> ModData {
        let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
        for (k, v) in kv {
            m.config.insert((*k).to_owned(), (*v).to_owned());
        }
        m
    }

    #[test]
    fn config_conflict_pick_and_custom() {
        let a = cfg_mod("a", &[("x", "3"), ("only_a", "1")]);
        let b = cfg_mod("b", &[("X", "4"), ("same", "1")]);
        let c = cfg_mod("c", &[("same", "1")]);
        let mods = [&a, &b, &c];
        let p = plan(&mods, "");
        assert_eq!(p.conflicts.len(), 1);
        let meta = MergeMeta {
            id: "m".into(),
            name: "m".into(),
            author: String::new(),
            version: "1".into(),
            created: String::new(),
        };
        build(&mods, "", &HashMap::new(), &meta).unwrap_err();
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Custom("5".into()));
        let out = build(&mods, "", &ch, &meta).unwrap();
        assert_eq!(out.data.config.get("x").map(String::as_str), Some("5"));
        assert_eq!(out.data.config.len(), 3);
    }
    fn meta() -> MergeMeta {
        MergeMeta {
            id: "merged".into(),
            name: "Merged".into(),
            author: "me".into(),
            version: "1.0".into(),
            created: "2026".into(),
        }
    }

    fn perk_mod(id: &str, path: &str, name: &str) -> ModData {
        let mut m = ModData::new(id, id, "", "me", "1.0", "2026");
        let entry = crate::model::ItemEntry::by_class("Perk").unwrap();
        m.items.push(crate::model::ModItem::with_attributes(
            entry,
            "eee4fd1d-461d-4915-997c-1d6d4ba67f5f",
            path,
            vec![Attribute::string("Name", name)],
        ));
        m
    }

    #[test]
    fn duplicate_uuid_different_paths_keep_both_or_one() {
        let a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
        let b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
        let mods = [&a, &b];
        let p = plan(&mods, "");
        assert_eq!(p.stats.duplicate_ids, 1);
        assert_eq!(p.conflicts.len(), 1);
        assert_eq!(p.conflicts[0].kind, ConflictKind::DuplicateId);
        build(&mods, "", &HashMap::new(), &meta()).unwrap_err();
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::KeepBoth);
        let out = build(&mods, "", &ch, &meta()).unwrap();
        assert_eq!(out.data.items.len(), 2, "both paths kept");
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
        let out = build(&mods, "", &ch, &meta()).unwrap();
        assert_eq!(out.data.items.len(), 1);
        assert_eq!(out.data.items[0].attributes()[0].display_value(), "two");
        // identical bodies under different paths dedupe silently
        let c = perk_mod("c", "Other.pak:Libs/Tables/rpg/perk.xml", "one");
        let p = plan(&[&a, &c], "");
        assert!(p.conflicts.is_empty());
        assert_eq!(p.stats.items, 1);
    }

    #[test]
    fn loose_collision_lang_collision_and_tbl_warning() {
        let dir = crate::util::temp_dir("merge-loose");
        let game = dir.to_string_lossy().into_owned();
        for (id, body) in [("a", "aaa"), ("b", "bbb")] {
            let data = dir.join(format!("Mods/{id}/Data/Scripts"));
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("x.lua"), body).unwrap();
            let tables = dir.join(format!("Mods/{id}/Data/Libs/Tables/rpg"));
            std::fs::create_dir_all(&tables).unwrap();
            std::fs::write(tables.join("perk2perk_exclusivity.tbl"), "").unwrap();
        }
        std::fs::write(dir.join("Mods/a/readme.txt"), "hello").unwrap();
        let mut a = cfg_mod("a", &[]);
        let mut b = cfg_mod("b", &[]);
        for (m, text) in [(&mut a, "Apple"), (&mut b, "Pear")] {
            let mut lang = indexmap::IndexMap::new();
            lang.insert("test_key_x".to_owned(), text.to_owned());
            m.localizations.insert(Language::ENGLISH, lang);
        }
        let mods = [&a, &b];
        let p = plan(&mods, &game);
        assert!(
            p.warnings
                .iter()
                .any(|w| w.contains("crashes game startup")),
            "{:?}",
            p.warnings
        );
        assert_eq!(
            p.conflicts.len(),
            2,
            "file + localization: {:?}",
            p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        let mut ch = HashMap::new();
        for c in &p.conflicts {
            ch.insert(c.key.clone(), Choice::Mod(1));
        }
        let out = build(&mods, &game, &ch, &meta()).unwrap();
        assert!(out.copies.iter().any(|c| c.dest.ends_with("Scripts/x.lua")));
        assert!(
            out.copies.iter().any(|c| c.dest.ends_with("readme.txt")),
            "root extras carried"
        );
        assert!(
            !out.copies
                .iter()
                .any(|c| c.dest.to_string_lossy().ends_with(".tbl")),
            "crasher dropped"
        );
        assert_eq!(
            out.data.localizations[&Language::ENGLISH]["test_key_x"],
            "Pear"
        );
        // apply + rollback on missing source
        let folder = dir.join("Mods/merged");
        std::fs::create_dir_all(&folder).unwrap();
        apply_copies(&folder, &out.copies, &out.provenance).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("Data/Scripts/x.lua")).unwrap(),
            "bbb"
        );
        assert!(folder.join("merge-provenance.txt").exists());
        let bad = vec![LooseCopy::copy(
            dir.join("nope.lua"),
            PathBuf::from("Data/nope.lua"),
        )];
        assert!(apply_copies(&folder, &bad, "x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merged_mod_round_trips_through_export_and_reload() {
        let dir = crate::util::temp_dir("merge-roundtrip");
        let game = dir.to_string_lossy().into_owned();
        let config = dir.join("config");
        let a = perk_mod("a", "Tables.pak:Libs/Tables/rpg/perk.xml", "one");
        let b = perk_mod("b", "Other.pak:Libs/Tables/rpg/perk.xml", "two");
        for (id, rel, body) in [
            (
                "a",
                "Data/Libs/UI/Textures/Icons/Perks/a.dds",
                b"DDS-A" as &[u8],
            ),
            ("b", "Data/Scripts/b.lua", b"-- b"),
        ] {
            let path = dir.join(format!("Mods/{id}/{rel}"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let p = plan(&[&a, &b], &game);
        let mut ch = HashMap::new();
        for c in &p.conflicts {
            ch.insert(c.key.clone(), Choice::KeepBoth);
        }
        let out = build(&[&a, &b], &game, &ch, &meta()).unwrap();
        assert_eq!(out.data.items.len(), 2);
        let folder = dir.join("Mods/merged");
        std::fs::create_dir_all(&folder).unwrap();
        apply_copies(&folder, &out.copies, &out.provenance).unwrap();
        crate::services::write_manifest(&game, &out.data).unwrap();
        crate::services::export_mod(&out.data, &game, &config).unwrap();
        // Consolidated: no source pak recreated, duplicate row in
        // its own dup pak, loose files packed into data.pak and
        // their loose copies removed.
        let mut paks: Vec<String> = std::fs::read_dir(folder.join("Data"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| crate::util::ends_with_ignore_case(n, ".pak"))
            .collect();
        paks.sort();
        assert_eq!(paks, ["Tables.pak", "data.pak", "merged.pak"]);
        assert!(!folder.join("Data/Libs").exists(), "loose DDS packed away");
        let loaded = crate::services::load_mod(&folder).unwrap();
        assert_eq!(
            loaded.items.len(),
            2,
            "duplicate-id rows survive export+reload"
        );
        assert_eq!(loaded.id, "merged");
        let _ = std::fs::remove_dir_all(&dir);
    }
    fn loose_mods(
        dir: &std::path::Path,
        files: &[(&str, &str, &[u8])],
    ) -> (ModData, ModData, ModData) {
        for (id, rel, body) in files {
            let path = dir.join(format!("Mods/{id}/{rel}"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        (cfg_mod("a", &[]), cfg_mod("b", &[]), cfg_mod("c", &[]))
    }

    #[test]
    fn loose_strategies_whatever_keep_all_sum_by() {
        let dir = crate::util::temp_dir("merge-strategies");
        let game = dir.to_string_lossy().into_owned();
        let (a, b, c) = loose_mods(
            &dir,
            &[
                ("a", "Data/Scripts/x.lua", b"-- a\nprint(1)\n"),
                ("b", "Data/Scripts/x.lua", b"-- b\nprint(2)\n"),
                // c identical to a: dedupes under every strategy
                ("c", "Data/Scripts/x.lua", b"-- a\nprint(1)\n"),
                ("a", "LICENSE", b"license a"),
                ("b", "LICENSE", b"license b"),
                // pre-existing rename target forces __2 suffix
                ("a", "Data/Scripts/x__a.lua", b"other"),
            ],
        );
        let mods = [&a, &b, &c];
        let opts = |loose| MergeOptions { loose };

        // whatever: last distinct version (b) wins, no conflict
        let p = plan_with(&mods, &game, opts(LooseStrategy::Whatever));
        assert!(
            p.conflicts.is_empty(),
            "{:?}",
            p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        let out = build_with(
            &mods,
            &game,
            &HashMap::new(),
            opts(LooseStrategy::Whatever),
            &meta(),
        )
        .unwrap();
        let folder = dir.join("Mods/merged-whatever");
        std::fs::create_dir_all(&folder).unwrap();
        apply_copies(&folder, &out.copies, &out.provenance).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("Data/Scripts/x.lua")).unwrap(),
            "-- b\nprint(2)\n"
        );
        assert!(
            out.provenance.contains("whatever: Data/Scripts/x.lua <- b"),
            "{}",
            out.provenance
        );

        // keep-all: renamed per modid, identical a/c one file, no ext handled, __2 on collision
        let out = build_with(
            &mods,
            &game,
            &HashMap::new(),
            opts(LooseStrategy::KeepAll),
            &meta(),
        )
        .unwrap();
        let dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        assert!(
            dests.contains(&"Data/Scripts/x__a__2.lua".to_owned()),
            "{dests:?}"
        );
        assert!(
            dests.contains(&"Data/Scripts/x__b.lua".to_owned()),
            "{dests:?}"
        );
        assert!(dests.contains(&"LICENSE__a".to_owned()), "{dests:?}");
        assert!(dests.contains(&"LICENSE__b".to_owned()), "{dests:?}");
        assert!(
            !dests.iter().any(|d| d.contains("__c")),
            "identical deduped, no c copy: {dests:?}"
        );
        assert!(out.provenance.contains("keep-all:"), "{}", out.provenance);

        // sum-by: combined text with lua comment header + sections, identical once
        let out = build_with(
            &mods,
            &game,
            &HashMap::new(),
            opts(LooseStrategy::SumBy),
            &meta(),
        )
        .unwrap();
        let combined = out
            .copies
            .iter()
            .find(|c| c.dest.ends_with("Scripts/x.lua"))
            .unwrap();
        let text = String::from_utf8(combined.content.clone().unwrap()).unwrap();
        assert!(
            text.starts_with("-- Merged by ModForge: Data/Scripts/x.lua"),
            "{text}"
        );
        assert!(text.contains("-- ===== a (a) ====="), "{text}");
        assert!(text.contains("-- ===== b (b) ====="), "{text}");
        assert_eq!(
            text.matches("print(1)").count(),
            1,
            "identical section once: {text}"
        );
        assert!(out.provenance.contains("sum-by:"), "{}", out.provenance);

        // per-file strategy choice overrides manual default
        let p = plan(&mods, &game);
        let file_conflicts: Vec<_> = p
            .conflicts
            .iter()
            .filter(|c| c.kind == ConflictKind::File)
            .collect();
        assert_eq!(file_conflicts.len(), 2);
        let mut ch = HashMap::new();
        for c in file_conflicts {
            ch.insert(c.key.clone(), Choice::Loose(LooseStrategy::KeepAll));
        }
        let out = build(&mods, &game, &ch, &meta()).unwrap();
        assert!(out.copies.iter().any(|c| c.dest.ends_with("x__b.lua")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sum_by_binary_falls_back_to_keep_all() {
        let dir = crate::util::temp_dir("merge-sumby-binary");
        let game = dir.to_string_lossy().into_owned();
        let (a, b, _) = loose_mods(
            &dir,
            &[
                ("a", "Data/tex.dds", b"\x00\x01a"),
                ("b", "Data/tex.dds", b"\x00\x02b"),
            ],
        );
        let mods = [&a, &b];
        let opts = MergeOptions {
            loose: LooseStrategy::SumBy,
        };
        let p = plan_with(&mods, &game, opts);
        assert!(p.conflicts.is_empty());
        assert!(
            p.warnings.iter().any(|w| w.contains("binary")),
            "{:?}",
            p.warnings
        );
        let out = build_with(&mods, &game, &HashMap::new(), opts, &meta()).unwrap();
        let dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        assert!(dests.contains(&"Data/tex__a.dds".to_owned()), "{dests:?}");
        assert!(dests.contains(&"Data/tex__b.dds".to_owned()), "{dests:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn pak_entries_merge_like_loose_files() {
        let dir = crate::util::temp_dir("merge-pak");
        let game = dir.to_string_lossy().into_owned();
        // mod a: everything inside a pak (script, material, table
        // xml represented as items, 0-byte vanilla tbl crasher)
        let a_data = dir.join("Mods/a/Data");
        std::fs::create_dir_all(&a_data).unwrap();
        crate::pak::write_pak(
            &a_data.join("data.pak"),
            &[
                ("Scripts/from_pak.lua".into(), b"print('a')".to_vec()),
                ("Objects/thing.mtl".into(), b"<Material/>".to_vec()),
                (
                    "Libs/Tables/rpg/perk__a.xml".into(),
                    b"<database/>".to_vec(),
                ),
                (
                    "Libs/Tables/rpg/perk2perk_exclusivity.tbl".into(),
                    Vec::new(),
                ),
            ],
        )
        .unwrap();
        // mod b: loose script colliding with a's pak script + own file
        let b_scripts = dir.join("Mods/b/Data/Scripts");
        std::fs::create_dir_all(&b_scripts).unwrap();
        std::fs::write(b_scripts.join("from_pak.lua"), "print('b')").unwrap();
        std::fs::write(b_scripts.join("only_b.lua"), "print('only b')").unwrap();
        let a = cfg_mod("a", &[]);
        let b = cfg_mod("b", &[]);
        let mods = [&a, &b];

        // manual: pak-vs-loose collision is a normal file conflict;
        // no-conflict pak entries carried; represented/crasher/unsafe not
        let p = plan(&mods, &game);
        assert_eq!(
            p.conflicts.len(),
            1,
            "{:?}",
            p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        assert_eq!(p.conflicts[0].kind, ConflictKind::File);
        assert!(
            p.warnings
                .iter()
                .any(|w| w.contains("crashes game startup")),
            "{:?}",
            p.warnings
        );
        assert!(
            !p.warnings.iter().any(|w| w.contains("not carried")),
            "{:?}",
            p.warnings
        );
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Mod(0));
        let out = build(&mods, &game, &ch, &meta()).unwrap();
        let dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        assert!(
            dests.contains(&"Data/Objects/thing.mtl".to_owned()),
            "{dests:?}"
        );
        assert!(
            dests.contains(&"Data/Scripts/only_b.lua".to_owned()),
            "{dests:?}"
        );
        assert!(
            !dests.iter().any(|d| d.contains("perk__a")),
            "table xml represented, not loose: {dests:?}"
        );
        assert!(
            !dests
                .iter()
                .any(|d| d.to_ascii_lowercase().ends_with(".tbl")),
            "{dests:?}"
        );
        let folder = dir.join("Mods/merged");
        std::fs::create_dir_all(&folder).unwrap();
        apply_copies(&folder, &out.copies, &out.provenance).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("Data/Scripts/from_pak.lua")).unwrap(),
            "print('a')"
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("Data/Objects/thing.mtl")).unwrap(),
            "<Material/>"
        );

        // strategy applies to pak collisions too
        let opts = MergeOptions {
            loose: LooseStrategy::KeepAll,
        };
        let out = build_with(&mods, &game, &HashMap::new(), opts, &meta()).unwrap();
        let dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        assert!(
            dests.contains(&"Data/Scripts/from_pak__a.lua".to_owned()),
            "{dests:?}"
        );
        assert!(
            dests.contains(&"Data/Scripts/from_pak__b.lua".to_owned()),
            "{dests:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pak_vs_pak_identical_dedupes_and_no_conflict_carries() {
        let dir = crate::util::temp_dir("merge-pak-pak");
        let game = dir.to_string_lossy().into_owned();
        for (id, extra) in [("a", "Scripts/a.lua"), ("b", "Scripts/b.lua")] {
            let data = dir.join(format!("Mods/{id}/Data"));
            std::fs::create_dir_all(&data).unwrap();
            crate::pak::write_pak(
                &data.join("data.pak"),
                &[
                    ("Scripts/shared.lua".into(), b"same".to_vec()),
                    (extra.into(), b"own".to_vec()),
                ],
            )
            .unwrap();
        }
        let a = cfg_mod("a", &[]);
        let b = cfg_mod("b", &[]);
        let p = plan(&[&a, &b], &game);
        assert!(
            p.conflicts.is_empty(),
            "{:?}",
            p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        assert_eq!(p.stats.files, 3);
        assert_eq!(p.stats.identical, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn split_dds_merges_as_one_texture() {
        let dir = crate::util::temp_dir("merge-dds");
        let game = dir.to_string_lossy().into_owned();
        // a: loose split set; b: same main, different .1, no alpha;
        // c: identical to a. One conflict for the whole texture.
        let (a, b, c) = loose_mods(
            &dir,
            &[
                ("a", "Data/Objects/tex.dds", b"\x00main"),
                ("a", "Data/Objects/tex.dds.1", b"\x00mip-a"),
                ("a", "Data/Objects/tex.dds.a", b"\x00alpha"),
                ("a", "Data/Objects/tex.dds.1a", b"\x00alpha-mip"),
                ("b", "Data/Objects/tex.dds", b"\x00main"),
                ("b", "Data/Objects/tex.dds.1", b"\x00mip-b"),
                ("c", "Data/Objects/tex.dds", b"\x00main"),
                ("c", "Data/Objects/tex.dds.1", b"\x00mip-a"),
                ("c", "Data/Objects/tex.dds.a", b"\x00alpha"),
                ("c", "Data/Objects/tex.dds.1a", b"\x00alpha-mip"),
            ],
        );
        let mods = [&a, &b, &c];
        let p = plan(&mods, &game);
        assert_eq!(p.conflicts.len(), 1, "{:?}", p.conflicts);
        assert_eq!(p.conflicts[0].title, "Data/Objects/tex.dds");
        assert!(p.conflicts[0].context.contains("split-DDS"));
        assert_eq!(p.conflicts[0].candidates.len(), 2, "a/c identical deduped");
        // manual pick b: whole b set, no a alpha parts mixed in
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Mod(1));
        let out = build(&mods, &game, &ch, &meta()).unwrap();
        let dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            dests,
            ["Data/Objects/tex.dds", "Data/Objects/tex.dds.1"],
            "{dests:?}"
        );
        assert_eq!(out.stats.textures, 2);
        // keep-all: parts renamed together
        let opts = MergeOptions {
            loose: LooseStrategy::KeepAll,
        };
        let out = build_with(&mods, &game, &HashMap::new(), opts, &meta()).unwrap();
        let mut dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        dests.sort();
        assert_eq!(
            dests,
            [
                "Data/Objects/tex__a.dds",
                "Data/Objects/tex__a.dds.1",
                "Data/Objects/tex__a.dds.1a",
                "Data/Objects/tex__a.dds.a",
                "Data/Objects/tex__b.dds",
                "Data/Objects/tex__b.dds.1",
            ],
            "{dests:?}"
        );
        // sum-by falls back to keep-all for the set
        let opts = MergeOptions {
            loose: LooseStrategy::SumBy,
        };
        let p = plan_with(&mods, &game, opts);
        assert!(p.conflicts.is_empty());
        assert!(
            p.warnings.iter().any(|w| w.contains("split-DDS")),
            "{:?}",
            p.warnings
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_mtl_unknown_binary_loose_and_pak() {
        let dir = crate::util::temp_dir("merge-kinds");
        let game = dir.to_string_lossy().into_owned();
        let (a, b, _) = loose_mods(
            &dir,
            &[
                ("a", "Data/Music/theme.ogg", b"\x00ogg-a"),
                ("b", "Data/Music/theme.ogg", b"\x00ogg-b"),
                ("a", "Data/Sounds/hit.wav", b"\x00wav"),
                ("b", "Data/Sounds/hit.wav", b"\x00wav"),
                ("a", "Data/Objects/thing.mtl", b"<Material/>"),
                ("a", "Data/Objects/thing.ent", b"<Entity/>"),
                ("a", "Data/Animations/x.adb", b"<AnimDB/>"),
                ("a", "Data/blob.zzz", b"\x00\x01\x02"),
            ],
        );
        // b also ships a .bank + unknown binary inside a pak
        let b_data = dir.join("Mods/b/Data");
        crate::pak::write_pak(
            &b_data.join("data.pak"),
            &[
                ("Sounds/voice.bank".into(), b"\x00bank".to_vec()),
                ("Objects/pakthing.mtl".into(), b"<Material/>".to_vec()),
            ],
        )
        .unwrap();
        let mods = [&a, &b];
        let p = plan(&mods, &game);
        assert_eq!(
            p.conflicts.len(),
            1,
            "only the ogg collides: {:?}",
            p.conflicts.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        assert_eq!(p.stats.identical, 1, "identical wav deduped");
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Mod(0));
        let out = build(&mods, &game, &ch, &meta()).unwrap();
        let dests: Vec<String> = out
            .copies
            .iter()
            .map(|c| c.dest.to_string_lossy().replace('\\', "/"))
            .collect();
        for want in [
            "Data/Music/theme.ogg",
            "Data/Sounds/hit.wav",
            "Data/Sounds/voice.bank",
            "Data/Objects/thing.mtl",
            "Data/Objects/thing.ent",
            "Data/Animations/x.adb",
            "Data/Objects/pakthing.mtl",
            "Data/blob.zzz",
        ] {
            assert!(
                dests.contains(&want.to_owned()),
                "missing {want}: {dests:?}"
            );
        }
        assert_eq!(out.stats.audio, 3, "ogg + wav + bank");
        assert_eq!(out.stats.files, dests.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
