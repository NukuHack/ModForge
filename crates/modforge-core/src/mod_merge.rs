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
}

#[derive(Debug, Default, Clone)]
pub struct MergeStats {
    pub items: usize,
    pub config: usize,
    pub localization: usize,
    pub icons: usize,
    pub files: usize,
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
    /// loose files to copy into the new mod folder (source, relative dest)
    pub copies: Vec<(PathBuf, PathBuf)>,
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
        None | Some(Choice::KeepBoth) => {}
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

fn run<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    out: &mut ModData,
) -> (Run, Vec<(PathBuf, PathBuf)>) {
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
    // the mod root (readmes etc.), preserving paths. Represented
    // content is not copied twice: manifest/config are regenerated,
    // generated localization tables come from the merged text, and
    // exported .paks are rebuilt from merged items/icons/text —
    // a source pak with other content is warned about, not carried.
    let mut copies: Vec<(PathBuf, PathBuf)> = Vec::new();
    if !game_dir.trim().is_empty() {
        let mut file_order: Vec<String> = Vec::new();
        let mut files: HashMap<String, Vec<(usize, PathBuf, PathBuf)>> = HashMap::new();
        let mut warned_paks: HashSet<String> = HashSet::new();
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
                for f in list {
                    let Ok(rel) = f.strip_prefix(&root) else {
                        continue;
                    };
                    let rel_s = rel.to_string_lossy().replace('\\', "/");
                    let low = rel_s.to_ascii_lowercase();
                    if top.is_empty() {
                        // root: only top-level extras; Data/Localization
                        // handled above, manifest/config regenerated
                        if rel_s.contains('/')
                            || matches!(
                                low.as_str(),
                                "mod.manifest" | "mod.cfg" | "merge-provenance.txt"
                            )
                        {
                            continue;
                        }
                    }
                    if low.starts_with("_stage/") {
                        continue;
                    }
                    if crate::util::ends_with_ignore_case(&low, ".pak") {
                        if warned_paks.insert(format!("{}:{low}", m.id)) {
                            r.warnings.push(format!(
                                "'{}' ships {top}/{rel_s}; exported paks are rebuilt from merged content, so anything in it beyond items/icons/text/loose files is not carried over.",
                                mod_label(m)
                            ));
                        }
                        continue;
                    }
                    // generated localization tables: merged text regenerates them
                    let file_name = low.rsplit('/').next().unwrap_or(&low);
                    if top == "Localization"
                        && (file_name.starts_with("text__") || file_name.contains("_xml__"))
                        && crate::util::ends_with_ignore_case(&low, ".xml")
                    {
                        continue;
                    }
                    // 0-byte vanilla-named .tbl crashes startup (1.5.6):
                    // never carry it into the merged mod.
                    let size = std::fs::metadata(&f).map_or(0, |md| md.len());
                    if low.starts_with("libs/tables/")
                        && crate::util::ends_with_ignore_case(&low, ".tbl")
                    {
                        let stem = file_name.strip_suffix(".tbl").unwrap_or(file_name);
                        if size == 0 && !stem.contains("__") {
                            r.warnings.push(format!(
                                "'{}' has 0-byte Data/{rel_s} (vanilla table name): it crashes game startup, so it is dropped from the merge.",
                                mod_label(m)
                            ));
                            continue;
                        }
                        if size > 0 {
                            r.warnings.push(format!(
                                "'{}' has binary Data/{rel_s}; it is preserved in the folder but export does not pack non-empty .tbl files.",
                                mod_label(m)
                            ));
                        }
                    }
                    if low.starts_with("libs/tables/")
                        && crate::util::ends_with_ignore_case(&low, ".xml")
                    {
                        let stem = file_name.strip_suffix(".xml").unwrap_or(file_name);
                        if !stem.contains("__") {
                            r.warnings.push(format!(
                                "'{}' loose Data/{rel_s} overrides a whole vanilla table (not a __patch); it is carried as-is.",
                                mod_label(m)
                            ));
                        }
                    }
                    let dest = if top.is_empty() {
                        PathBuf::from(rel)
                    } else {
                        PathBuf::from(top).join(rel)
                    };
                    let key = dest
                        .to_string_lossy()
                        .replace('\\', "/")
                        .to_ascii_lowercase();
                    if !files.contains_key(&key) {
                        file_order.push(key.clone());
                    }
                    files.entry(key).or_default().push((mi, f.clone(), dest));
                }
            }
        }
        for key in &file_order {
            let Some(srcs) = files.get(key) else {
                continue;
            };
            // same mod listed twice / same source file: dedupe first
            let mut uniq: Vec<&(usize, PathBuf, PathBuf)> = Vec::new();
            for s in srcs {
                if !uniq.iter().any(|u| u.1 == s.1) {
                    uniq.push(s);
                }
            }
            let first = uniq[0];
            let same = uniq.len() == 1 || {
                let a = std::fs::read(&first.1).ok();
                uniq.iter().skip(1).all(|s| std::fs::read(&s.1).ok() == a)
            };
            r.stats.files += 1;
            if same {
                if uniq.len() > 1 {
                    r.stats.identical += 1;
                }
                copies.push((first.1.clone(), first.2.clone()));
                continue;
            }
            let ckey = ConflictKey::File(key.clone());
            let picked = match choices.get(&ckey) {
                Some(Choice::Mod(want)) => uniq.iter().find(|s| s.0 == *want).copied(),
                _ => None,
            };
            if let Some(s) = picked {
                copies.push((s.1.clone(), s.2.clone()));
            } else {
                r.conflicts.push(Conflict {
                    key: ckey,
                    kind: ConflictKind::File,
                    title: first.2.to_string_lossy().replace('\\', "/"),
                    context: "loose file".into(),
                    candidates: uniq
                        .iter()
                        .map(|s| Candidate {
                            mod_index: s.0,
                            value: format!(
                                "{} bytes",
                                std::fs::metadata(&s.1).map_or(0, |md| md.len())
                            ),
                        })
                        .collect(),
                    editable: false,
                });
                copies.push((first.1.clone(), first.2.clone()));
            }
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
    let meta = MergeMeta {
        id: "merged".into(),
        name: "merged".into(),
        author: String::new(),
        version: "1.0".into(),
        created: String::new(),
    };
    let mut out = base_output(mods, &meta);
    let (r, _) = run(mods, game_dir, &HashMap::new(), &mut out);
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
    if mods.len() < 2 {
        return Err("Select at least two mods to merge.".into());
    }
    let mut out = base_output(mods, meta);
    let (r, copies) = run(mods, game_dir, choices, &mut out);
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
    copies: &[(PathBuf, PathBuf)],
    provenance: &str,
) -> Result<(), String> {
    for (src, rel) in copies {
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("unsafe merge destination: {}", rel.display()));
        }
        std::fs::metadata(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    }
    let mut done: Vec<PathBuf> = Vec::new();
    let attempt = |done: &mut Vec<PathBuf>| -> Result<(), String> {
        for (src, rel) in copies {
            let dest = folder.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            let tmp = dest.with_extension("merge-tmp");
            std::fs::copy(src, &tmp).map_err(|e| format!("cannot copy {}: {e}", src.display()))?;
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
        assert!(out.copies.iter().any(|(_, d)| d.ends_with("Scripts/x.lua")));
        assert!(
            out.copies.iter().any(|(_, d)| d.ends_with("readme.txt")),
            "root extras carried"
        );
        assert!(
            !out.copies
                .iter()
                .any(|(_, d)| d.to_string_lossy().ends_with(".tbl")),
            "crasher dropped"
        );
        assert_eq!(out.data.localizations[&Language::ENGLISH]["test_key_x"], "Pear");
        // apply + rollback on missing source
        let folder = dir.join("Mods/merged");
        std::fs::create_dir_all(&folder).unwrap();
        apply_copies(&folder, &out.copies, &out.provenance).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("Data/Scripts/x.lua")).unwrap(),
            "bbb"
        );
        assert!(folder.join("merge-provenance.txt").exists());
        let bad = vec![(dir.join("nope.lua"), PathBuf::from("Data/nope.lua"))];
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
        let loaded = crate::services::load_mod(&folder).unwrap();
        assert_eq!(
            loaded.items.len(),
            2,
            "duplicate-id rows survive export+reload"
        );
        assert_eq!(loaded.id, "merged");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
