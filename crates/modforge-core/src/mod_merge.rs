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
use crate::paths::{mod_data_dir, mod_local_dir};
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

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    Mod(usize),
    Custom(String),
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
#[allow(clippy::too_many_arguments)]
fn pick_text(
    r: &mut Run,
    key: ConflictKey,
    kind: ConflictKind,
    title: &str,
    context: &str,
    vals: &[(usize, String)],
    choices: &HashMap<ConflictKey, Choice>,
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
        None => {}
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

fn run(mods: &[&ModData], game_dir: &str, choices: &HashMap<ConflictKey, Choice>, out: &mut ModData) -> (Run, Vec<(PathBuf, PathBuf)>) {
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
        let v = pick_text(&mut r, ConflictKey::Config(lk.clone()), ConflictKind::Config, display, "mod.cfg", vals, choices);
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
            out.localizations.entry(*lang).or_default().insert(key.1.clone(), v);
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
        let same = refs.iter().all(|(m, i)| fingerprint(&mods[*m].icons[*i].data) == fp);
        let chosen = if same {
            if refs.len() > 1 {
                r.stats.identical += 1;
            }
            first
        } else {
            let key = ConflictKey::Icon(path.to_string());
            match choices.get(&key) {
                Some(Choice::Mod(want)) if refs.iter().any(|(m, _)| m == want) => {
                    let (m, i) = refs.iter().find(|(m, _)| m == want).copied().unwrap_or((fm, fi));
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
                                value: format!("{} bytes · #{:08x}", mods[*m].icons[*i].data.len(), fingerprint(&mods[*m].icons[*i].data) & 0xffff_ffff),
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
            by_id.entry((item.entry.class.to_owned(), item.id.clone())).or_default().push((mi, item.path));
        }
    }
    for key in &item_order {
        let Some(refs) = items.get(key) else {
            continue;
        };
        let (fm, fi) = refs[0];
        let first = &mods[fm].items[fi];
        let all_same = refs.iter().all(|(m, i)| first.same_content(&mods[*m].items[*i]));
        r.stats.items += 1;
        if all_same {
            if refs.len() > 1 {
                r.stats.identical += 1;
            }
            out.items.push(first.clone());
            continue;
        }
        let ikey = item_key(&key.0, &key.1, &key.2);
        let all_attrs = refs.iter().all(|(m, i)| matches!(mods[*m].items[*i].body, ItemBody::Attributes(_)));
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
                Some(Choice::Mod(want)) => have.iter().find(|(m, _)| m == want).map(|(_, a)| (*a).clone()),
                Some(Choice::Custom(text)) if editable => match &fa.value {
                    AttrValue::Double(_) => match text.trim().parse::<f64>() {
                        Ok(n) => Some(Attribute { name, value: AttrValue::Double(n) }),
                        Err(_) => {
                            r.errors.push(format!("'{text}' is not a number ({} / {name})", key.1));
                            None
                        }
                    },
                    _ => Some(Attribute { name, value: AttrValue::Str(text.clone()) }),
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
    // same id, different path: both load in game
    let mut shown = 0usize;
    for ((class, id), list) in &by_id {
        let mods_seen: HashSet<usize> = list.iter().map(|(m, _)| *m).collect();
        let paths: HashSet<&ItemPath> = list.iter().map(|(_, p)| p).collect();
        if mods_seen.len() > 1 && paths.len() > 1 {
            shown += 1;
            if shown <= 25 {
                r.warnings.push(format!("{class} '{id}' exists in several mods under different paths; both versions will load in game."));
            }
        }
    }
    if shown > 25 {
        r.warnings.push(format!("…and {} more items with the same id under different paths.", shown - 25));
    }

    // ── loose files (Data/**, Localization/**.ogg) ───────────────────
    let mut copies: Vec<(PathBuf, PathBuf)> = Vec::new();
    if !game_dir.trim().is_empty() {
        let mut file_order: Vec<String> = Vec::new();
        let mut files: HashMap<String, Vec<(usize, PathBuf, PathBuf)>> = HashMap::new();
        for (mi, m) in mods.iter().enumerate() {
            let data = mod_data_dir(game_dir, &m.id);
            let local = mod_local_dir(game_dir, &m.id);
            for (root, top, only_ogg) in [(data, "Data", false), (local, "Localization", true)] {
                let mut list = Vec::new();
                crate::pak::collect_files(&root, &mut list);
                for f in list {
                    let Ok(rel) = f.strip_prefix(&root) else {
                        continue;
                    };
                    let rel_s = rel.to_string_lossy().replace('\\', "/");
                    let low = rel_s.to_ascii_lowercase();
                    let skip = if only_ogg {
                        !low.ends_with(".ogg")
                    } else {
                        low.starts_with("_stage/") || low.ends_with(".pak")
                    };
                    if skip {
                        continue;
                    }
                    let key = format!("{}/{}", top.to_ascii_lowercase(), low);
                    if !files.contains_key(&key) {
                        file_order.push(key.clone());
                    }
                    files
                        .entry(key)
                        .or_default()
                        .push((mi, f.clone(), PathBuf::from(top).join(rel)));
                }
            }
        }
        for key in &file_order {
            let Some(srcs) = files.get(key) else {
                continue;
            };
            let first = &srcs[0];
            let same = srcs.len() == 1 || {
                let a = std::fs::read(&first.1).ok();
                srcs.iter().skip(1).all(|s| std::fs::read(&s.1).ok() == a)
            };
            r.stats.files += 1;
            if same {
                if srcs.len() > 1 {
                    r.stats.identical += 1;
                }
                copies.push((first.1.clone(), first.2.clone()));
                continue;
            }
            let ckey = ConflictKey::File(key.clone());
            let picked = match choices.get(&ckey) {
                Some(Choice::Mod(want)) => srcs.iter().find(|s| s.0 == *want),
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
                    candidates: srcs
                        .iter()
                        .map(|s| Candidate {
                            mod_index: s.0,
                            value: format!("{} bytes", std::fs::metadata(&s.1).map_or(0, |m| m.len())),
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
    for m in mods {
        for v in &m.supports_game_versions {
            if !out.supports_game_versions.contains(v) {
                out.supports_game_versions.push(v.clone());
            }
        }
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
        .filter(|(_, m)| m.items.is_empty() && m.config.is_empty() && m.localizations.is_empty() && m.icons.is_empty())
        .map(|(i, _)| i)
        .collect();
    for i in &empty_mods {
        warnings.push(format!("'{}' has no loaded content (nothing to merge from it).", mod_label(mods[*i])));
    }
    for m in mods {
        if m.modifies_level {
            warnings.push(format!("'{}' modifies a level; the merged mod will be flagged the same way.", mod_label(m)));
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
pub fn build(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice>,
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
        return Err(format!("{} conflict(s) still unresolved.", r.conflicts.len()));
    }
    Ok(MergeOutput {
        data: out,
        copies,
        stats: r.stats,
    })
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
        let meta = MergeMeta { id: "m".into(), name: "m".into(), author: String::new(), version: "1".into(), created: String::new() };
        assert!(build(&mods, "", &HashMap::new(), &meta).is_err());
        let mut ch = HashMap::new();
        ch.insert(p.conflicts[0].key.clone(), Choice::Custom("5".into()));
        let out = build(&mods, "", &ch, &meta).unwrap();
        assert_eq!(out.data.config.get("x").map(String::as_str), Some("5"));
        assert_eq!(out.data.config.len(), 3);
    }
}
