//! Smart `.adb` 3-way merge against vanilla. Pure move out
//! of `mod_merge.rs`; parent items via `super::*`.

use super::{
    AdbChange, AdbDeletion, AdbDeletionKind, AdbEntryDiff, AdbEntryStatus, AdbFileDiff, AdbSide,
    Candidate, Choice, Conflict, ConflictKey, HashMap, HashSet, PathBuf,
};

/// Vanilla (base-game) copy of a merged `.adb` destination,
/// for the 3-way merge: loose file under `<game>/Data/` first,
/// then the game paks (animation-named paks first, so the
/// common case does not scan every pak's directory). `None`
/// when the game folder/Data is unknown or the file is not in
/// vanilla — the merge then degrades to the 2-way pick.
pub(super) fn vanilla_adb(game_dir: &str, dest_s: &str) -> Option<AnimDb> {
    if game_dir.trim().is_empty() {
        return None;
    }
    // Only Data/ destinations have a vanilla counterpart;
    // a mod-root or Localization .adb must not false-match
    // a same-named Data entry.
    let inner = dest_s
        .strip_prefix("Data/")
        .or_else(|| dest_s.strip_prefix("data/"))?;
    let data = crate::paths::data_dir(game_dir);
    if let Ok(bytes) = std::fs::read(data.join(inner))
        && let Some(db) = AnimDb::parse(&bytes)
    {
        return Some(db);
    }
    let mut paks: Vec<PathBuf> = std::fs::read_dir(&data)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")))
        .collect();
    paks.sort_by_key(|p| {
        let name = p
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().to_ascii_lowercase());
        (!name.contains("anim"), name)
    });
    for pak in paks {
        if let Ok(Some(bytes)) = crate::pak::read_entry(&pak, inner)
            && let Some(db) = AnimDb::parse(&bytes)
        {
            return Some(db);
        }
    }
    None
}

// ── Smart .adb merge ─────────────────────────────────────────────────────
//
// Several mods shipping the same Mannequin database (the common
// case: each tweaked a few fragments of the vanilla file) used
// to be one whole-file conflict. Instead merge keyed: fragment
// groups by id, fragments by GUID, blends by (from, to),
// variants by (from, to, fromFrag), SubADBs by File, attributes
// by name. Identical entries dedupe, entries only one mod has
// union in, differing entries with the same key become
// per-entry conflicts — never a silent drop. Unknown sections
// and children union (identical deduped, differing kept both).
// An unparseable .adb falls back to the whole-file conflict.

use crate::adb::{
    AnimDb, AnimDbSection, BlendVariant, Fragment, FragmentBlend, FragmentGroup,
    FragmentGroupChild, Layer, SubAdb,
};

/// Attribute sets per source mod: (mod index, attrs).
type AttrSets = Vec<(usize, Vec<(String, Option<String>)>)>;
/// Entries of one kind per source mod: (mod index, entries).
type PerMod<'a, T> = Vec<(usize, Vec<&'a T>)>;

/// Vanilla participates in the merge as a pseudo-mod with
/// this index: it is the base every side is compared against,
/// never a candidate. Entries only vanilla has union in (the
/// merged file is vanilla + the mods' real changes), entries
/// identical to vanilla never conflict, a change only one mod
/// made auto-takes, and distinct changes from several mods
/// conflict. Absence in a mod is *not* a deletion — mods are
/// often full copies based on an older game version, so a
/// fragment one mod lacks and another kept unchanged stays.
const VANILLA: usize = usize::MAX;

/// Group per-mod entries by key in first-appearance order
/// (vanilla first, as `per_mod` is ordered): the one
/// scaffolding behind fragment/variant/blend/group/SubADB
/// grouping. With `occurrence_suffix`, duplicate keys
/// within one mod keep occurrence order (`key`, `key#1`,
/// …) so nothing is dropped; without it, duplicates from
/// one mod collect under the same key.
fn group_by_key<'a, T>(
    per_mod: &PerMod<'a, T>,
    key_of: impl Fn(&T) -> String,
    occurrence_suffix: bool,
) -> Vec<(String, PerMod<'a, T>)> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, PerMod<'a, T>> = HashMap::new();
    for (mi, items) in per_mod {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for item in items {
            let base = key_of(item);
            let key = if occurrence_suffix {
                let occurrence = seen.entry(base.clone()).or_default();
                let key = if *occurrence == 0 {
                    base
                } else {
                    format!("{base}#{occurrence}")
                };
                *occurrence += 1;
                key
            } else {
                base
            };
            if !by_key.contains_key(&key) {
                order.push(key.clone());
            }
            let entry = by_key.entry(key).or_default();
            match entry.iter_mut().find(|(m, _)| m == mi) {
                Some((_, items)) => items.push(item),
                None => entry.push((*mi, vec![item])),
            }
        }
    }
    order
        .into_iter()
        .map(|key| {
            let vals = by_key.remove(&key).expect("key from order");
            (key, vals)
        })
        .collect()
}

/// Attribute sets from each entry's extra attrs (the
/// group/variant/blend/section-list shape: no known slots).
fn extra_attr_sets<T>(
    per_mod: &PerMod<'_, T>,
    extra_attrs: impl Fn(&T) -> &[(String, String)],
) -> AttrSets {
    let extra_attrs = &extra_attrs;
    per_mod
        .iter()
        .flat_map(|(mi, items)| {
            items
                .iter()
                .map(move |item| (*mi, attr_set(&[], extra_attrs(item))))
        })
        .collect()
}

struct AdbMerge<'a, S: std::hash::BuildHasher> {
    dest_key: &'a str,
    dest_s: &'a str,
    choices: &'a HashMap<ConflictKey, Choice, S>,
    conflicts: Vec<Conflict>,
    entries: Vec<AdbEntryDiff>,
    deletions: Vec<AdbDeletion>,
    /// Mods shipping this file (absence scope for whole
    /// groups/blends/SubADBs).
    file_mods: Vec<usize>,
    /// Mods that have the current fragment container
    /// (absence scope while `merge_fragments` picks).
    absent_scope: Vec<usize>,
    agreed: usize,
    vanilla_found: bool,
}

impl<S: std::hash::BuildHasher> AdbMerge<'_, S> {
    /// Record every mod in `scope` that lacks `title`
    /// (present in `present`, vanilla included as
    /// [`VANILLA`]) as an explicit absence with reason.
    fn note_absent(&mut self, title: &str, present: &[usize], scope: &[usize]) {
        let in_vanilla = present.contains(&VANILLA);
        let present_in: Vec<usize> = present
            .iter()
            .copied()
            .filter(|mi| *mi != VANILLA)
            .collect();
        for mi in scope {
            if !present.contains(mi) {
                self.deletions.push(AdbDeletion {
                    title: title.to_owned(),
                    mod_index: *mi,
                    kind: AdbDeletionKind::Absent {
                        in_vanilla,
                        present_in: present_in.clone(),
                    },
                    merged_deleted: false,
                });
            }
        }
    }

    /// 3-way pick over `vals` (mod, value, summary), where a
    /// [`VANILLA`] side, when present, is the base: identical
    /// values pass, a recorded choice wins, one distinct
    /// change vs vanilla auto-takes, several distinct changes
    /// (or no vanilla) conflict and the first mod value stands
    /// in (build refuses while conflicts remain). Differing
    /// entries are recorded for the side-by-side diff view.
    fn pick<T: Clone + PartialEq>(
        &mut self,
        subkey: &str,
        title: &str,
        vals: &[(usize, T, String)],
    ) -> T {
        let mods: Vec<&(usize, T, String)> =
            vals.iter().filter(|(m, _, _)| *m != VANILLA).collect();
        let vanilla = vals.iter().find(|(m, _, _)| *m == VANILLA);
        // Explicit absence records for container mods that
        // lack this entry, even when present mods agree.
        if !self.absent_scope.is_empty() {
            let present: Vec<usize> = vals.iter().map(|(m, _, _)| *m).collect();
            let scope = self.absent_scope.clone();
            self.note_absent(title, &present, &scope);
        }
        let first = mods
            .first()
            .map_or_else(|| vals[0].1.clone(), |v| v.1.clone());
        if mods.iter().all(|(_, v, _)| *v == first) {
            self.agreed += 1;
            return first;
        }
        let key = ConflictKey::Adb(format!("{}|{subkey}", self.dest_key));
        let sides: Vec<AdbSide> = mods
            .iter()
            .map(|(m, v, summary)| AdbSide {
                mod_index: *m,
                summary: summary.clone(),
                change: match vanilla {
                    None if !self.vanilla_found => AdbChange::Unknown,
                    None => AdbChange::Added,
                    Some((_, base, _)) if *v == *base => AdbChange::Unchanged,
                    Some(_) => AdbChange::Changed,
                },
            })
            .collect();
        let record = |status: AdbEntryStatus| AdbEntryDiff {
            key: key.clone(),
            title: title.to_owned(),
            status,
            vanilla: vanilla.map(|(_, _, summary)| summary.clone()),
            sides: sides.clone(),
        };
        if let Some(Choice::Mod(want)) = self.choices.get(&key)
            && let Some((_, v, _)) = mods.iter().find(|(m, _, _)| m == want)
        {
            self.entries.push(record(AdbEntryStatus::AutoTaken(*want)));
            return v.clone();
        }
        // Distinct values that differ from vanilla: exactly
        // one means a single real change to auto-take, however
        // many mods carry it or kept the vanilla entry.
        if let Some((_, base, _)) = vanilla {
            let mut changed: Vec<&(usize, T, String)> = Vec::new();
            for v in &mods {
                if v.1 != *base && !changed.iter().any(|c| c.1 == v.1) {
                    changed.push(v);
                }
            }
            if changed.len() == 1 {
                let (winner, value, _) = changed[0];
                self.entries
                    .push(record(AdbEntryStatus::AutoTaken(*winner)));
                return value.clone();
            }
        }
        self.entries.push(record(AdbEntryStatus::Conflict));
        self.conflicts.push(Conflict {
            key,
            title: title.to_owned(),
            context: format!("{} (smart .adb merge)", self.dest_s),
            candidates: mods
                .iter()
                .map(|(m, _, summary)| Candidate {
                    mod_index: *m,
                    value: summary.clone(),
                })
                .collect(),
            editable: false,
            variants: Vec::new(),
        });
        first
    }

    /// Merge attribute sets by name, 3-way like [`Self::pick`]:
    /// absence is a value here (an attribute one mod removed
    /// and another kept at the vanilla value auto-removes;
    /// without vanilla, absence unions in as before).
    fn attrs(
        &mut self,
        subkey: &str,
        title: &str,
        per_mod: &AttrSets,
    ) -> Vec<(String, Option<String>)> {
        let mut order: Vec<String> = Vec::new();
        for (_, attrs) in per_mod {
            for (name, _) in attrs {
                if !order.contains(name) {
                    order.push(name.clone());
                }
            }
        }
        // One row per source (vanilla included), first wins
        // when a mod carries the parent entry twice.
        let mut sources: Vec<usize> = Vec::new();
        for (mi, _) in per_mod {
            if !sources.contains(mi) {
                sources.push(*mi);
            }
        }
        let has_vanilla = sources.contains(&VANILLA);
        let mut out = Vec::new();
        for name in order {
            let vals: Vec<(usize, Option<String>, String)> = sources
                .iter()
                .map(|mi| {
                    let value = per_mod
                        .iter()
                        .find(|(m, _)| m == mi)
                        .and_then(|(_, attrs)| {
                            attrs
                                .iter()
                                .find(|(n, _)| *n == name)
                                .map(|(_, v)| v.clone())
                        })
                        .flatten();
                    let summary = value.clone().unwrap_or_else(|| "(absent)".to_owned());
                    (*mi, value, summary)
                })
                .collect();
            let present: Vec<&(usize, Option<String>, String)> = vals
                .iter()
                .filter(|(m, v, _)| *m != VANILLA && v.is_some())
                .collect();
            let value = if present.len() <= 1 && !has_vanilla {
                // No vanilla base: union, as before.
                present.first().and_then(|v| v.1.clone())
            } else {
                // Mark removals in the diff sides.
                let picked = self.pick(
                    &format!("{subkey}@{name}"),
                    &format!("{title} @{name}"),
                    &vals,
                );
                if let Some(entry) = self.entries.last_mut()
                    && entry.title == format!("{title} @{name}")
                {
                    for side in &mut entry.sides {
                        if side.summary == "(absent)" && side.change == AdbChange::Changed {
                            side.change = AdbChange::Removed;
                        }
                    }
                }
                picked
            };
            // Every attribute deletion/absence explicit:
            // removed vs vanilla, or absent while another
            // mod (or vanilla) carries it.
            let vanilla_value = vals
                .iter()
                .find(|(m, _, _)| *m == VANILLA)
                .and_then(|(_, v, _)| v.clone());
            let present_in: Vec<usize> = present.iter().map(|(m, _, _)| *m).collect();
            for (mi, v, _) in &vals {
                if *mi == VANILLA || v.is_some() {
                    continue;
                }
                let kind = match &vanilla_value {
                    Some(vanilla_value) => AdbDeletionKind::AttributeRemoved {
                        vanilla_value: vanilla_value.clone(),
                    },
                    None if !present_in.is_empty() => AdbDeletionKind::Absent {
                        in_vanilla: false,
                        present_in: present_in.clone(),
                    },
                    None => continue,
                };
                self.deletions.push(AdbDeletion {
                    title: format!("{title} @{name}"),
                    mod_index: *mi,
                    merged_deleted: matches!(kind, AdbDeletionKind::AttributeRemoved { .. })
                        && value.is_none(),
                    kind,
                });
            }
            out.push((name, value));
        }
        out
    }
}

fn attr_set(
    known: &[(&str, &Option<String>)],
    extra: &[(String, String)],
) -> Vec<(String, Option<String>)> {
    known
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_ref()
                .map(|v| ((*name).to_owned(), Some(v.clone())))
        })
        .chain(extra.iter().map(|(n, v)| (n.clone(), Some(v.clone()))))
        .collect()
}

/// Split a merged attribute set back into known slots + extras.
fn split_attrs(
    merged: Vec<(String, Option<String>)>,
    known: &mut [(&str, &mut Option<String>)],
    extra: &mut Vec<(String, String)>,
) {
    for (name, value) in merged {
        match known.iter_mut().find(|(known_name, _)| *known_name == name) {
            Some((_, slot)) => **slot = value,
            None => {
                if let Some(value) = value {
                    extra.push((name, value));
                }
            }
        }
    }
}

fn fragment_key(fragment: &Fragment) -> String {
    match &fragment.guid {
        Some(guid) if !guid.trim().is_empty() => format!("guid:{}", guid.trim()),
        _ => format!(
            "noguid:{}|{}",
            fragment.tags.as_deref().unwrap_or_default(),
            fragment.frag_tags.as_deref().unwrap_or_default()
        ),
    }
}

/// Token summary of a fragment for conflict candidates and
/// the side-by-side diff (` · `-joined; the UI highlights
/// tokens that differ from vanilla). Capped so a huge
/// fragment cannot flood the merge page.
fn fragment_summary(fragment: &Fragment) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut attr = |name: &str, value: &Option<String>| {
        if let Some(value) = value {
            parts.push(format!("{name}={value}"));
        }
    };
    attr("Tags", &fragment.tags);
    attr("FragTags", &fragment.frag_tags);
    attr("BlendOutDuration", &fragment.blend_out_duration);
    attr("selectTime", &fragment.select_time);
    attr("startTime", &fragment.start_time);
    attr("enterTime", &fragment.enter_time);
    for (name, value) in &fragment.extra_attrs {
        parts.push(format!("{name}={value}"));
    }
    for layer in &fragment.layers {
        match layer {
            Layer::Anim(layer) => {
                for entry in &layer.entries {
                    match entry {
                        crate::adb::AnimEntry::Animation(animation) => {
                            let mut token = animation.name.clone();
                            if let Some(flags) = &animation.flags {
                                token.push_str(" flags=");
                                token.push_str(flags);
                            }
                            for (name, value) in &animation.extra_attrs {
                                token.push(' ');
                                token.push_str(name);
                                token.push('=');
                                token.push_str(value);
                            }
                            parts.push(token);
                        }
                        crate::adb::AnimEntry::Blend(blend) => {
                            parts.push(blend_summary(blend));
                        }
                        crate::adb::AnimEntry::Unknown(_) => {}
                    }
                }
            }
            Layer::Proc(layer) => {
                for entry in &layer.entries {
                    match entry {
                        crate::adb::ProcEntry::Procedural(procedural)
                            if !procedural.kind.is_empty() =>
                        {
                            let params: Vec<String> = procedural
                                .params
                                .iter()
                                .map(|param| {
                                    param.value.as_ref().map_or_else(
                                        || param.name.clone(),
                                        |v| format!("{}={v}", param.name),
                                    )
                                })
                                .collect();
                            if params.is_empty() {
                                parts.push(format!("proc:{}", procedural.kind));
                            } else {
                                parts.push(format!(
                                    "proc:{}({})",
                                    procedural.kind,
                                    params.join(", ")
                                ));
                            }
                        }
                        crate::adb::ProcEntry::Blend(blend) => {
                            parts.push(blend_summary(blend));
                        }
                        _ => {}
                    }
                }
            }
            Layer::Unknown(_) => {}
        }
    }
    if parts.is_empty() {
        return "(empty fragment)".to_owned();
    }
    const MAX_TOKENS: usize = 14;
    if parts.len() > MAX_TOKENS {
        let extra = parts.len() - MAX_TOKENS;
        parts.truncate(MAX_TOKENS);
        parts.push(format!("+{extra} more"));
    }
    parts.join(" · ")
}

fn blend_summary(blend: &crate::adb::BlendTiming) -> String {
    let mut token = "blend".to_owned();
    for (name, value) in [
        ("ExitTime", &blend.exit_time),
        ("StartTime", &blend.start_time),
        ("Duration", &blend.duration),
        ("terminal", &blend.terminal),
    ] {
        if let Some(value) = value {
            token.push(' ');
            token.push_str(name);
            token.push('=');
            token.push_str(value);
        }
    }
    token
}

/// Keyed fragment merge for one container (group or variant).
/// Duplicate keys within one mod keep occurrence order
/// (`key#1`, `key#2`, …) so nothing is dropped.
fn merge_fragments<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    subkey: &str,
    title: &str,
    per_mod: &PerMod<'_, Fragment>,
) -> Vec<Fragment> {
    let grouped = group_by_key(per_mod, fragment_key, true);
    // Absence scope: mods that have this container at all.
    // A mod lacking the whole group/blend is recorded once
    // at that level instead of per fragment.
    ctx.absent_scope = per_mod
        .iter()
        .map(|(mi, _)| *mi)
        .filter(|mi| *mi != VANILLA)
        .collect();
    let out = grouped
        .into_iter()
        .map(|(key, per_mod)| {
            let vals: Vec<(usize, Fragment, String)> = per_mod
                .into_iter()
                .flat_map(|(mi, fragments)| {
                    fragments
                        .into_iter()
                        .map(move |fragment| (mi, fragment.clone(), fragment_summary(fragment)))
                })
                .collect();
            ctx.pick(
                &format!("{subkey}|{key}"),
                &format!("{title} fragment {key}"),
                &vals,
            )
        })
        .collect();
    ctx.absent_scope.clear();
    out
}

fn union_unknown(
    per_mod: impl Iterator<Item = Vec<crate::xml::XmlNode>>,
) -> Vec<crate::xml::XmlNode> {
    let mut out: Vec<crate::xml::XmlNode> = Vec::new();
    for nodes in per_mod {
        for node in nodes {
            if !out.contains(&node) {
                out.push(node);
            }
        }
    }
    out
}

fn merge_group<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    id: &str,
    per_mod: &PerMod<'_, FragmentGroup>,
) -> FragmentGroup {
    let attr_sets = extra_attr_sets(per_mod, |g| &g.extra_attrs);
    let merged_attrs = ctx.attrs(&format!("group:{id}"), &format!("Group {id}"), &attr_sets);
    let fragments: PerMod<'_, Fragment> = per_mod
        .iter()
        .map(|(mi, groups)| {
            (
                *mi,
                groups
                    .iter()
                    .flat_map(|g| &g.children)
                    .filter_map(|child| match child {
                        FragmentGroupChild::Fragment(fragment) => Some(fragment),
                        FragmentGroupChild::Unknown(_) => None,
                    })
                    .collect(),
            )
        })
        .collect();
    let mut children: Vec<FragmentGroupChild> = merge_fragments(
        ctx,
        &format!("group:{id}"),
        &format!("Group {id}"),
        &fragments,
    )
    .into_iter()
    .map(FragmentGroupChild::Fragment)
    .collect();
    children.extend(
        union_unknown(per_mod.iter().map(|(_, groups)| {
            groups
                .iter()
                .flat_map(|g| &g.children)
                .filter_map(|child| match child {
                    FragmentGroupChild::Unknown(node) => Some(node.clone()),
                    FragmentGroupChild::Fragment(_) => None,
                })
                .collect()
        }))
        .into_iter()
        .map(FragmentGroupChild::Unknown),
    );
    let mut group = FragmentGroup {
        id: id.to_owned(),
        extra_attrs: Vec::new(),
        children,
    };
    split_attrs(merged_attrs, &mut [], &mut group.extra_attrs);
    group
}

fn merge_variant<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    subkey: &str,
    title: &str,
    per_mod: &PerMod<'_, BlendVariant>,
) -> BlendVariant {
    let first = per_mod[0].1[0];
    let attr_sets = extra_attr_sets(per_mod, |v| &v.extra_attrs);
    let merged_attrs = ctx.attrs(subkey, title, &attr_sets);
    let fragments: PerMod<'_, Fragment> = per_mod
        .iter()
        .map(|(mi, variants)| (*mi, variants.iter().flat_map(|v| &v.fragments).collect()))
        .collect();
    let mut variant = BlendVariant {
        from: first.from.clone(),
        to: first.to.clone(),
        from_frag: first.from_frag.clone(),
        extra_attrs: Vec::new(),
        fragments: merge_fragments(ctx, subkey, title, &fragments),
        extra_children: union_unknown(per_mod.iter().map(|(_, variants)| {
            variants
                .iter()
                .flat_map(|v| &v.extra_children)
                .cloned()
                .collect()
        })),
    };
    split_attrs(merged_attrs, &mut [], &mut variant.extra_attrs);
    variant
}

fn merge_blend<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    per_mod: &PerMod<'_, FragmentBlend>,
) -> FragmentBlend {
    let first = per_mod[0].1[0];
    let subkey = format!("blend:{}>{}", first.from, first.to);
    let title = format!("Blend {} → {}", first.from, first.to);
    let attr_sets = extra_attr_sets(per_mod, |b| &b.extra_attrs);
    let merged_attrs = ctx.attrs(&subkey, &title, &attr_sets);
    // Variants keyed (from, to, fromFrag), occurrence-suffixed
    // within one mod like fragments.
    let variants_per_mod: PerMod<'_, BlendVariant> = per_mod
        .iter()
        .map(|(mi, blends)| (*mi, blends.iter().flat_map(|b| &b.variants).collect()))
        .collect();
    let grouped = group_by_key(
        &variants_per_mod,
        |variant| {
            format!(
                "{}>{}>{}",
                variant.from,
                variant.to,
                variant.from_frag.as_deref().unwrap_or_default()
            )
        },
        true,
    );
    let blend_scope: Vec<usize> = per_mod
        .iter()
        .map(|(mi, _)| *mi)
        .filter(|mi| *mi != VANILLA)
        .collect();
    let variants = grouped
        .into_iter()
        .map(|(key, vals)| {
            let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
            ctx.note_absent(&format!("{title} variant {key}"), &present, &blend_scope);
            merge_variant(
                ctx,
                &format!("{subkey}|variant:{key}"),
                &format!("{title} variant {key}"),
                &vals,
            )
        })
        .collect();
    let mut blend = FragmentBlend {
        from: first.from.clone(),
        to: first.to.clone(),
        extra_attrs: Vec::new(),
        variants,
        extra_children: union_unknown(per_mod.iter().map(|(_, blends)| {
            blends
                .iter()
                .flat_map(|b| &b.extra_children)
                .cloned()
                .collect()
        })),
    };
    split_attrs(merged_attrs, &mut [], &mut blend.extra_attrs);
    blend
}

fn merge_sub_adb<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    per_mod: &PerMod<'_, SubAdb>,
) -> SubAdb {
    let first = per_mod[0].1[0];
    let file = first.file.clone().unwrap_or_default();
    let attr_sets: AttrSets = per_mod
        .iter()
        .flat_map(|(mi, subs)| {
            subs.iter().map(move |sub| {
                (
                    *mi,
                    attr_set(&[("Optional", &sub.optional)], &sub.extra_attrs),
                )
            })
        })
        .collect();
    let merged_attrs = ctx.attrs(
        &format!("subadb:{file}"),
        &format!("SubADB {file}"),
        &attr_sets,
    );
    let mut fragment_ids: Vec<String> = Vec::new();
    for (_, subs) in per_mod {
        for id in subs.iter().flat_map(|sub| &sub.fragment_ids) {
            if !fragment_ids.contains(id) {
                fragment_ids.push(id.clone());
            }
        }
    }
    let mut sub = SubAdb {
        file: first.file.clone(),
        optional: None,
        extra_attrs: Vec::new(),
        fragment_ids,
        extra_children: union_unknown(per_mod.iter().map(|(_, subs)| {
            subs.iter()
                .flat_map(|sub| &sub.extra_children)
                .cloned()
                .collect()
        })),
    };
    split_attrs(
        merged_attrs,
        &mut [("Optional", &mut sub.optional)],
        &mut sub.extra_attrs,
    );
    sub
}

/// Merge parsed databases; returns the merged document plus
/// (groups, fragments, blends) counts for the provenance note.
pub(super) fn merge_adb<S: std::hash::BuildHasher>(
    dest_key: &str,
    dest_s: &str,
    dbs: &[(usize, AnimDb)],
    vanilla: Option<&AnimDb>,
    choices: &HashMap<ConflictKey, Choice, S>,
    conflicts: &mut Vec<Conflict>,
) -> (AnimDb, usize, usize, usize, AdbFileDiff) {
    // Vanilla first, as the base pseudo-mod (see VANILLA):
    // section/group order follows vanilla, mod additions
    // append, vanilla-only entries union in.
    let mut all_dbs: Vec<(usize, &AnimDb)> = Vec::with_capacity(dbs.len() + 1);
    if let Some(vanilla) = vanilla {
        all_dbs.push((VANILLA, vanilla));
    }
    all_dbs.extend(dbs.iter().map(|(mi, db)| (*mi, db)));
    let dbs = &all_dbs;
    let mut ctx = AdbMerge {
        dest_key,
        dest_s,
        choices,
        conflicts: Vec::new(),
        entries: Vec::new(),
        deletions: Vec::new(),
        file_mods: dbs
            .iter()
            .map(|(mi, _)| *mi)
            .filter(|mi| *mi != VANILLA)
            .collect(),
        absent_scope: Vec::new(),
        agreed: 0,
        vanilla_found: vanilla.is_some(),
    };
    // Root attributes.
    let root_sets: AttrSets = dbs
        .iter()
        .map(|(mi, db)| {
            (
                *mi,
                attr_set(
                    &[("FragDef", &db.frag_def), ("TagDef", &db.tag_def)],
                    &db.extra_attrs,
                ),
            )
        })
        .collect();
    let root_attrs = ctx.attrs("root", "AnimDB", &root_sets);
    let mut out = AnimDb::default();
    split_attrs(
        root_attrs,
        &mut [("FragDef", &mut out.frag_def), ("TagDef", &mut out.tag_def)],
        &mut out.extra_attrs,
    );

    // Section slots in first-appearance order; unknown
    // sections dedupe when identical, differing ones each
    // keep their slot (never dropped).
    #[derive(PartialEq)]
    enum Slot {
        Fragments,
        Blends,
        Subs,
        Unknown(crate::xml::XmlNode),
    }
    let mut slots: Vec<Slot> = Vec::new();
    for (_, db) in dbs {
        for section in &db.sections {
            let slot = match section {
                AnimDbSection::FragmentList(_) => Slot::Fragments,
                AnimDbSection::FragmentBlendList(_) => Slot::Blends,
                AnimDbSection::SubAdbs(_) => Slot::Subs,
                AnimDbSection::Unknown(node) => Slot::Unknown(node.clone()),
            };
            if !slots.contains(&slot) {
                slots.push(slot);
            }
        }
    }

    let (mut n_groups, mut n_fragments, mut n_blends) = (0usize, 0usize, 0usize);
    for slot in slots {
        match slot {
            Slot::Unknown(node) => out.sections.push(AnimDbSection::Unknown(node)),
            Slot::Fragments => {
                let lists: Vec<(usize, Vec<&crate::adb::FragmentList>)> = dbs
                    .iter()
                    .map(|(mi, db)| {
                        (
                            *mi,
                            db.sections
                                .iter()
                                .filter_map(|section| match section {
                                    AnimDbSection::FragmentList(list) => Some(list),
                                    _ => None,
                                })
                                .collect(),
                        )
                    })
                    .collect();
                let attr_sets = extra_attr_sets(&lists, |list| &list.extra_attrs);
                let merged_attrs = ctx.attrs("fragmentlist", "FragmentList", &attr_sets);
                let groups_per_mod: PerMod<'_, FragmentGroup> = lists
                    .iter()
                    .map(|(mi, lists)| (*mi, lists.iter().flat_map(|list| &list.groups).collect()))
                    .collect();
                let grouped = group_by_key(&groups_per_mod, |g| g.id.clone(), false);
                let mut list = crate::adb::FragmentList::default();
                split_attrs(merged_attrs, &mut [], &mut list.extra_attrs);
                for (id, vals) in grouped {
                    let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
                    let scope = ctx.file_mods.clone();
                    ctx.note_absent(&format!("Group {id}"), &present, &scope);
                    let group = merge_group(&mut ctx, &id, &vals);
                    n_groups += 1;
                    n_fragments += group
                        .children
                        .iter()
                        .filter(|child| matches!(child, FragmentGroupChild::Fragment(_)))
                        .count();
                    list.groups.push(group);
                }
                out.sections.push(AnimDbSection::FragmentList(list));
            }
            Slot::Blends => {
                let lists: Vec<(usize, Vec<&crate::adb::FragmentBlendList>)> = dbs
                    .iter()
                    .map(|(mi, db)| {
                        (
                            *mi,
                            db.sections
                                .iter()
                                .filter_map(|section| match section {
                                    AnimDbSection::FragmentBlendList(list) => Some(list),
                                    _ => None,
                                })
                                .collect(),
                        )
                    })
                    .collect();
                let attr_sets = extra_attr_sets(&lists, |list| &list.extra_attrs);
                let merged_attrs = ctx.attrs("fragmentblendlist", "FragmentBlendList", &attr_sets);
                let blends_per_mod: PerMod<'_, FragmentBlend> = lists
                    .iter()
                    .map(|(mi, lists)| (*mi, lists.iter().flat_map(|list| &list.blends).collect()))
                    .collect();
                let grouped = group_by_key(
                    &blends_per_mod,
                    |blend| format!("{}>{}", blend.from, blend.to),
                    true,
                );
                let mut list = crate::adb::FragmentBlendList::default();
                split_attrs(merged_attrs, &mut [], &mut list.extra_attrs);
                for (_key, vals) in grouped {
                    let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
                    let scope = ctx.file_mods.clone();
                    let first = vals[0].1[0];
                    ctx.note_absent(
                        &format!("Blend {} \u{2192} {}", first.from, first.to),
                        &present,
                        &scope,
                    );
                    let blend = merge_blend(&mut ctx, &vals);
                    n_blends += 1;
                    n_fragments += blend
                        .variants
                        .iter()
                        .map(|variant| variant.fragments.len())
                        .sum::<usize>();
                    list.blends.push(blend);
                }
                list.extra_children = union_unknown(lists.iter().map(|(_, lists)| {
                    lists
                        .iter()
                        .flat_map(|list| &list.extra_children)
                        .cloned()
                        .collect()
                }));
                out.sections.push(AnimDbSection::FragmentBlendList(list));
            }
            Slot::Subs => {
                let lists: Vec<(usize, Vec<&crate::adb::SubAdbs>)> = dbs
                    .iter()
                    .map(|(mi, db)| {
                        (
                            *mi,
                            db.sections
                                .iter()
                                .filter_map(|section| match section {
                                    AnimDbSection::SubAdbs(list) => Some(list),
                                    _ => None,
                                })
                                .collect(),
                        )
                    })
                    .collect();
                let attr_sets = extra_attr_sets(&lists, |list| &list.extra_attrs);
                let merged_attrs = ctx.attrs("subadbs", "SubADBs", &attr_sets);
                let subs_per_mod: PerMod<'_, SubAdb> = lists
                    .iter()
                    .map(|(mi, lists)| (*mi, lists.iter().flat_map(|list| &list.sub_dbs).collect()))
                    .collect();
                let grouped = group_by_key(
                    &subs_per_mod,
                    |sub| sub.file.clone().unwrap_or_default(),
                    false,
                );
                let mut list = crate::adb::SubAdbs::default();
                split_attrs(merged_attrs, &mut [], &mut list.extra_attrs);
                for (key, vals) in grouped {
                    let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
                    let scope = ctx.file_mods.clone();
                    ctx.note_absent(&format!("SubADB {key}"), &present, &scope);
                    list.sub_dbs.push(merge_sub_adb(&mut ctx, &vals));
                }
                list.extra_children = union_unknown(lists.iter().map(|(_, lists)| {
                    lists
                        .iter()
                        .flat_map(|list| &list.extra_children)
                        .cloned()
                        .collect()
                }));
                out.sections.push(AnimDbSection::SubAdbs(list));
            }
        }
    }
    // Trivia: merged output diff-syncs into the vanilla
    // document (else the first source that carries one),
    // so that source's comments/layout survive the merge —
    // deleted entries leave their comments in place, moved
    // entries carry theirs, and fragments inserted from
    // non-base sources carry their attached comments
    // (insertion grafts). No trivia source (all
    // forgiving-loader-only shapes) keeps the canonical
    // serializer. Semantics are unchanged either way and
    // the render verifies by reparse before use.
    let carried_comments = if let Some((base_at, (_, base))) = dbs
        .iter()
        .enumerate()
        .find(|(_, (_, db))| db.preserves_trivia())
    {
        let sources: Vec<&AnimDb> = dbs
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != base_at)
            .map(|(_, (_, db))| *db)
            .collect();
        out.inherit_trivia_grafted(base, &sources)
    } else {
        0
    };
    conflicts.append(&mut ctx.conflicts);
    // Duplicate parents (same group twice in one mod) can
    // record the same absence twice; list each once.
    let mut seen_deletions: HashSet<String> = HashSet::new();
    ctx.deletions.retain(|d| {
        seen_deletions.insert(format!(
            "{}|{}|{}|{:?}",
            d.title, d.mod_index, d.merged_deleted, d.kind
        ))
    });
    let diff = AdbFileDiff {
        dest: dest_s.to_owned(),
        vanilla_found: vanilla.is_some(),
        entries: ctx.entries,
        deletions: ctx.deletions,
        agreed: ctx.agreed,
        identical_to_vanilla: vanilla.is_some_and(|v| *v == out),
        preview: None,
        carried_comments,
    };
    (out, n_groups, n_fragments, n_blends, diff)
}
