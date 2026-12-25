//! Bundle select: picking one mod's item row to override
//! another's can take the whole connected bundle from the
//! winning mod as one pick — localization keys (all
//! languages), the icon (whole split-DDS set), related rows
//! and referenced files — keeping the original ids (an
//! override, not a fresh-id clone).
//!
//! Semantics (the back-track guarantee): a bundle pick does
//! not bypass the conflict machinery, it only *defaults*
//! the connected conflicts to the base mod. Every default
//! is therefore individually overridable afterwards:
//!
//! - an explicit per-conflict pick always wins over a
//!   bundle default (pick the icon from another mod and it
//!   stays picked, whatever the bundle says);
//! - unchecking a part in the preview leaves that part's
//!   conflicts manual/unresolved;
//! - changing the base mod re-derives every default from
//!   the new base, without clobbering explicit picks or
//!   unchecked parts;
//! - a part that also conflicts with a third mod (more
//!   than one non-base mod ships a version differing from
//!   the base's) is never swept along: it surfaces as its
//!   own conflict, listed in the preview as separate.
//!
//! Parts only in the winner are carried (they merge on
//! their own anyway); parts only in a loser are listed in
//! the preview and kept, never silently deleted. Missing
//! parts (a referenced localization key or icon no source
//! ships) are noted in the preview. Bundle picks, the
//! parts they defaulted, unchecked/separate parts and
//! explicit overrides are recorded in
//! `merge-provenance.txt`.
//!
//! State lives in the ordinary choices map, under bundle
//! keys (see [`ConflictKey::BundleBase`] and friends), so
//! the GUI, plan and build all read the same picks:
//! the base pick is `BundleBase -> Choice::Mod(base)`, the
//! per-pick take-bundle toggle is
//! `BundleTake -> Choice::BundleToggle(on)` (absent =
//! follow the merge-wide `BundleDefault` toggle, itself
//! absent = off: bundle select is optional, never always),
//! and an unchecked part is
//! `BundlePart -> Choice::BundleToggle(false)` (absent =
//! checked).

use super::{item_key, mod_ref, same_item_set, shown_plain, Choice, Conflict, ConflictKey};
use crate::model::{AttrValue, ItemBody, ItemPath, ModData, ModItem};
use std::collections::{HashMap, HashSet};

/// What one previewed bundle part is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum BundlePartKind {
    /// The picked row itself (not uncheckable: unchecking
    /// it is clearing the base pick).
    #[name = "Row"]
    Row,
    #[name = "Text"]
    Localization,
    #[name = "Icon"]
    Icon,
    #[name = "Related row"]
    RelatedRow,
    #[name = "File"]
    File,
}

/// How one part resolves under a bundle pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum BundlePartStatus {
    /// Conflicts default to the base mod (still
    /// individually overridable per conflict).
    #[name = "follows bundle"]
    Follows,
    /// No conflict: only the winner ships it, or every
    /// source agrees — carried as-is.
    #[name = "carried"]
    Carried,
    /// Only a loser ships it: listed and kept, never
    /// silently deleted.
    #[name = "only in loser, kept"]
    LoserOnly,
    /// Also conflicts with a third mod (or among losers):
    /// surfaces as its own conflict instead of following
    /// the bundle.
    #[name = "separate conflict"]
    Separate,
    /// Referenced but shipped by no source.
    #[name = "missing"]
    Missing,
}

/// One connected part of a bundle candidate, previewed
/// winner-vs-loser before anything applies.
#[derive(Debug, Clone)]
pub struct BundlePart {
    /// Stable identity within the opportunity (kind +
    /// key), so an unchecked part stays unchecked when
    /// the base mod changes.
    pub id: String,
    pub kind: BundlePartKind,
    pub label: String,
    /// Winner vs loser summary, one line.
    pub detail: String,
    pub status: BundlePartStatus,
    /// Conflicts this part defaults to the base mod when
    /// checked (empty unless [`BundlePartStatus::Follows`]
    /// or partly separate).
    pub default_keys: Vec<ConflictKey>,
    /// Defaulted conflicts whose eligibility only the
    /// loose-file phase can verify (split-DDS sets and
    /// referenced files live on disk, not in a pool): the
    /// default applies only when at most one non-base mod
    /// ships a differing variant, else the file conflict
    /// surfaces manually like any third-mod part.
    pub conditional_keys: Vec<ConflictKey>,
    /// Conflicts this part deliberately does not default
    /// (third-mod / loser-vs-loser): they stay manual.
    pub separate_keys: Vec<ConflictKey>,
}

/// One candidate base mod for a bundle opportunity, with
/// the full preview of taking its bundle.
#[derive(Debug, Clone)]
pub struct BundleCandidate {
    pub mod_index: usize,
    pub parts: Vec<BundlePart>,
    /// Missing-part notes (no localization/icon
    /// referenced or shipped, truncated relation graph).
    pub missing: Vec<String>,
}

/// An item collision where a whole-row pick (and
/// optionally its bundle) is offered: same class+id
/// shipped differing by several mods, at one path or
/// under duplicate paths.
#[derive(Debug, Clone)]
pub struct BundleOpportunity {
    /// `ConflictKey::BundleBase(..)` keying the base pick
    /// in the choices map.
    pub key: ConflictKey,
    pub class: String,
    pub id: String,
    /// Anchor path of the collision (the colliding path,
    /// or the first duplicate path).
    pub path: String,
    /// Display label of the row (name attribute or id).
    pub title: String,
    pub candidates: Vec<BundleCandidate>,
}

impl BundleOpportunity {
    fn ikey(&self) -> &str {
        match &self.key {
            ConflictKey::BundleBase(ikey) => ikey,
            _ => "",
        }
    }
    /// The candidate preview for `mod_index`, if offered.
    #[must_use]
    pub fn candidate(&self, mod_index: usize) -> Option<&BundleCandidate> {
        self.candidates.iter().find(|c| c.mod_index == mod_index)
    }
}

/// The merge-wide take-bundle default (absent = off).
#[must_use]
pub fn bundle_default_on<S: std::hash::BuildHasher>(
    choices: &HashMap<ConflictKey, Choice, S>,
) -> bool {
    matches!(
        choices.get(&ConflictKey::BundleDefault),
        Some(Choice::BundleToggle(true))
    )
}

/// The picked base mod for one opportunity, if any.
#[must_use]
pub fn bundle_base<S: std::hash::BuildHasher>(
    opp: &BundleOpportunity,
    choices: &HashMap<ConflictKey, Choice, S>,
) -> Option<usize> {
    match choices.get(&opp.key) {
        Some(Choice::Mod(base)) if opp.candidate(*base).is_some() => Some(*base),
        _ => None,
    }
}

/// Whether this pick takes the connected bundle: the
/// per-pick toggle when set, else the merge-wide default.
#[must_use]
pub fn bundle_take<S: std::hash::BuildHasher>(
    opp: &BundleOpportunity,
    choices: &HashMap<ConflictKey, Choice, S>,
) -> bool {
    match choices.get(&ConflictKey::BundleTake(opp.ikey().to_owned())) {
        Some(Choice::BundleToggle(on)) => *on,
        _ => bundle_default_on(choices),
    }
}

/// Whether one part is checked (absent = checked; an
/// explicit uncheck survives base changes).
#[must_use]
pub fn bundle_part_checked<S: std::hash::BuildHasher>(
    opp: &BundleOpportunity,
    part: &BundlePart,
    choices: &HashMap<ConflictKey, Choice, S>,
) -> bool {
    !matches!(
        choices.get(&ConflictKey::BundlePart(
            opp.ikey().to_owned(),
            part.id.clone()
        )),
        Some(Choice::BundleToggle(false))
    )
}

/// Conflict defaults derived from the bundle picks:
/// conflict key -> base mod, plus the subset whose
/// eligibility the loose-file phase must still verify
/// (see [`BundlePart::conditional_keys`]). Explicit
/// per-conflict picks are *not* applied here; callers
/// overlay them so explicit always wins.
#[derive(Debug, Default, Clone)]
pub struct BundleResolution {
    pub defaults: HashMap<ConflictKey, usize>,
    pub conditional: HashSet<ConflictKey>,
    /// Keys two bundle picks default to different mods
    /// (first pick in plan order wins, the clash is
    /// recorded in provenance, never silent).
    pub clashes: Vec<(ConflictKey, usize, usize)>,
}

#[must_use]
pub fn bundle_resolution<S: std::hash::BuildHasher>(
    bundles: &[BundleOpportunity],
    choices: &HashMap<ConflictKey, Choice, S>,
) -> BundleResolution {
    let mut out = BundleResolution::default();
    for opp in bundles {
        let Some(base) = bundle_base(opp, choices) else {
            continue;
        };
        let Some(candidate) = opp.candidate(base) else {
            continue;
        };
        let take = bundle_take(opp, choices);
        for part in &candidate.parts {
            // The row itself always follows its own pick;
            // connected parts only with the toggle on and
            // the part checked.
            if part.kind != BundlePartKind::Row
                && (!take || !bundle_part_checked(opp, part, choices))
            {
                continue;
            }
            for key in part.default_keys.iter().chain(&part.conditional_keys) {
                match out.defaults.get(key) {
                    Some(&other) if other != base => {
                        out.clashes.push((key.clone(), other, base));
                    }
                    Some(_) => {}
                    None => {
                        out.defaults.insert(key.clone(), base);
                        if part.conditional_keys.contains(key) {
                            out.conditional.insert(key.clone());
                        }
                    }
                }
            }
        }
    }
    out
}

/// Bundle-defaulted conflicts that count as resolved for
/// display/unresolved counting: explicit picks excluded
/// (they resolve on their own), conditional file defaults
/// only when the plan's conflict shows at most one
/// non-base candidate (a third differing variant makes it
/// a separate conflict again, exactly as build treats it).
#[must_use]
pub fn bundle_resolved_keys<S: std::hash::BuildHasher>(
    bundles: &[BundleOpportunity],
    choices: &HashMap<ConflictKey, Choice, S>,
    conflicts: &[Conflict],
) -> HashMap<ConflictKey, usize> {
    let resolution = bundle_resolution(bundles, choices);
    resolution
        .defaults
        .into_iter()
        .filter(|(key, base)| {
            if choices.contains_key(key) {
                return false;
            }
            if !resolution.conditional.contains(key) {
                return true;
            }
            match conflicts.iter().find(|c| &c.key == key) {
                // No such conflict in the plan (identical /
                // single-source file): nothing to resolve.
                None => false,
                Some(conflict) => {
                    conflict
                        .candidates
                        .iter()
                        .filter(|c| c.mod_index != *base)
                        .count()
                        <= 1
                }
            }
        })
        .collect()
}

/// Provenance lines for every bundle pick: base, toggle,
/// parts defaulted / unchecked / separate / loser-only /
/// missing, and explicit picks overriding a default.
pub(super) fn notes<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    bundles: &[BundleOpportunity],
    choices: &HashMap<ConflictKey, Choice, S>,
    resolution: &BundleResolution,
) -> Vec<String> {
    let mut out = Vec::new();
    for opp in bundles {
        let Some(base) = bundle_base(opp, choices) else {
            continue;
        };
        let Some(candidate) = opp.candidate(base) else {
            continue;
        };
        let take = bundle_take(opp, choices);
        out.push(format!(
            "{} '{}' ({}): whole row from {}{}",
            opp.class,
            opp.id,
            opp.path,
            mod_ref(mods, base),
            if take {
                ", connected bundle follows (parts below; explicit per-conflict picks override)"
            } else {
                ", row only (bundle toggle off; connected parts stay manual)"
            }
        ));
        if !take {
            continue;
        }
        for part in &candidate.parts {
            if part.kind == BundlePartKind::Row {
                continue;
            }
            let checked = bundle_part_checked(opp, part, choices);
            let state = if checked {
                match part.status {
                    BundlePartStatus::Follows => {
                        format!("defaults to {}", mod_ref(mods, base))
                    }
                    BundlePartStatus::Carried => "carried (no conflict)".into(),
                    BundlePartStatus::LoserOnly => "only in a loser, kept".into(),
                    BundlePartStatus::Separate => "separate conflict, not swept along".into(),
                    BundlePartStatus::Missing => "missing in every source".into(),
                }
            } else {
                "unchecked by user, left manual".to_owned()
            };
            out.push(format!(
                "  {} {}: {} — {}",
                part.kind.name(),
                part.label,
                state,
                part.detail
            ));
            if checked {
                for key in part.default_keys.iter().chain(&part.conditional_keys) {
                    if let Some(explicit) = choices.get(key) {
                        let what = match explicit {
                            Choice::Mod(m) => format!("took {}", mod_ref(mods, *m)),
                            Choice::Custom(_) => "custom value".into(),
                            Choice::KeepBoth => "kept both".into(),
                            Choice::Loose(s) => format!("strategy {}", s.name()),
                            Choice::ForceLuaPathOverride | Choice::BundleToggle(_) => {
                                "explicit pick".into()
                            }
                        };
                        out.push(format!(
                            "  explicit pick overrides bundle default for {key:?}: {what}"
                        ));
                    }
                }
            }
        }
        for missing in &candidate.missing {
            out.push(format!("  missing: {missing}"));
        }
    }
    for (key, kept, dropped) in &resolution.clashes {
        out.push(format!(
            "two bundle picks default {key:?} to {} and {}; the first ({}) wins — pick that conflict explicitly to override",
            mod_ref(mods, *kept),
            mod_ref(mods, *dropped),
            mod_ref(mods, *kept)
        ));
    }
    out
}

// ── opportunity construction ────────────────────────────────

/// Rows of one (class, id) across the sources:
/// (mod, path, item index).
type RowRefs = Vec<(usize, ItemPath, usize)>;

/// Every item collision offering a bundle pick, in
/// first-seen (class, id) order. Relation indexes are
/// built once per source and only when a collision
/// exists, so a conflict-free merge pays nothing.
pub(super) fn opportunities(mods: &[&ModData]) -> Vec<BundleOpportunity> {
    // (class, id) -> rows, first-seen order.
    let mut order: Vec<(&str, &str)> = Vec::new();
    let mut by_id: crate::util::FastMap<(&str, &str), RowRefs> = crate::util::FastMap::default();
    for (mi, m) in mods.iter().enumerate() {
        for (ii, item) in m.items.iter().enumerate() {
            if item.has_empty_identity() {
                continue;
            }
            let key = (item.entry.class, item.id.as_str());
            if !by_id.contains_key(&key) {
                order.push(key);
            }
            by_id.entry(key).or_default().push((mi, item.path, ii));
        }
    }
    let mut collisions: Vec<(&str, &str, ItemPath, Vec<usize>)> = Vec::new();
    for key in order {
        let Some(rows) = by_id.get(&key) else {
            continue;
        };
        let shipping: Vec<usize> = {
            let mut v: Vec<usize> = rows.iter().map(|(m, _, _)| *m).collect();
            v.dedup();
            v
        };
        if shipping.len() < 2 {
            continue;
        }
        // Anchor: a path several mods ship differing, else
        // duplicate paths with differing bodies.
        let mut paths: Vec<ItemPath> = Vec::new();
        for (_, path, _) in rows {
            if !paths.contains(path) {
                paths.push(*path);
            }
        }
        let anchor = paths.iter().copied().find(|path| {
            let per_mod = per_mod_rows(rows, Some(*path));
            per_mod.len() >= 2 && !all_same_set(mods, &per_mod)
        });
        let anchor = match anchor {
            Some(path) => Some(path),
            None if paths.len() >= 2 => {
                let bodies: Vec<&ItemBody> = rows
                    .iter()
                    .map(|(m, _, i)| &mods[*m].items[*i].body)
                    .collect();
                bodies.iter().any(|b| *b != bodies[0]).then_some(paths[0])
            }
            None => None,
        };
        if let Some(path) = anchor {
            collisions.push((key.0, key.1, path, shipping));
        }
    }
    if collisions.is_empty() {
        return Vec::new();
    }
    let indexes: Vec<crate::relations::RelationIndex> = mods
        .iter()
        .map(|m| crate::relations::RelationIndex::build(m.items.iter()))
        .collect();
    collisions
        .into_iter()
        .map(|(class, id, path, shipping)| {
            let ikey = item_key(class, id, &path);
            let title = shipping
                .first()
                .and_then(|m| {
                    mods[*m]
                        .items
                        .iter()
                        .find(|i| i.entry.class == class && i.id == id)
                })
                .map_or_else(|| id.to_owned(), ModItem::display_label);
            let candidates = shipping
                .iter()
                .map(|&base| candidate(mods, &indexes, &by_id, class, id, path, base))
                .collect();
            BundleOpportunity {
                key: ConflictKey::BundleBase(ikey),
                class: class.to_owned(),
                id: id.to_owned(),
                path: path.to_string(),
                title,
                candidates,
            }
        })
        .collect()
}

/// (mod, item indices) for rows, optionally one path.
fn per_mod_rows(
    rows: &[(usize, ItemPath, usize)],
    path: Option<ItemPath>,
) -> Vec<(usize, Vec<usize>)> {
    let mut out: Vec<(usize, Vec<usize>)> = Vec::new();
    for (m, p, i) in rows {
        if path.is_some_and(|want| want != *p) {
            continue;
        }
        match out.iter_mut().find(|(pm, _)| pm == m) {
            Some((_, idxs)) => idxs.push(*i),
            None => out.push((*m, vec![*i])),
        }
    }
    out
}

fn all_same_set(mods: &[&ModData], per_mod: &[(usize, Vec<usize>)]) -> bool {
    per_mod.iter().all(|g| same_item_set(mods, &per_mod[0], g))
}

/// Connected bundle row indices of `start` rows inside
/// one mod, via the relations graph (same walk as item
/// bundle clone, original ids kept). Returns the row
/// indices plus whether the cap truncated the graph.
fn bundle_rows(index: &crate::relations::RelationIndex, starts: &[usize]) -> (Vec<usize>, bool) {
    let mut out: Vec<usize> = Vec::new();
    let mut truncated = false;
    for &start in starts {
        let bundle = index.bundle_positions(start);
        truncated |= bundle.truncated;
        for pos in bundle.positions {
            if !out.contains(&pos) {
                out.push(pos);
            }
        }
    }
    (out, truncated)
}

/// Eligibility of one conflict for a bundle default: the
/// base ships a version and at most one non-base mod
/// ships a version differing from it. More differing
/// non-base mods = a third mod also changes it, so the
/// part surfaces as its own conflict.
fn eligible<T: PartialEq>(base: usize, versions: &[(usize, Option<&T>)]) -> bool {
    let Some((_, Some(base_version))) = versions.iter().find(|(m, _)| *m == base) else {
        return false;
    };
    versions
        .iter()
        .filter(|(m, v)| *m != base && v.is_some_and(|v| v != *base_version))
        .count()
        <= 1
}

fn candidate(
    mods: &[&ModData],
    indexes: &[crate::relations::RelationIndex],
    by_id: &crate::util::FastMap<(&str, &str), RowRefs>,
    class: &str,
    id: &str,
    anchor: ItemPath,
    base: usize,
) -> BundleCandidate {
    let rows = by_id.get(&(class, id)).map_or(&[][..], Vec::as_slice);
    let base_starts: Vec<usize> = rows
        .iter()
        .filter(|(m, _, _)| *m == base)
        .map(|(_, _, i)| *i)
        .collect();
    let (winner_rows, truncated) = bundle_rows(&indexes[base], &base_starts);
    // Loser bundles: every other mod shipping the row, for
    // loser-only parts.
    let mut loser_bundles: Vec<(usize, Vec<usize>)> = Vec::new();
    for (m, _) in per_mod_rows(rows, None) {
        if m == base {
            continue;
        }
        let starts: Vec<usize> = rows
            .iter()
            .filter(|(rm, _, _)| *rm == m)
            .map(|(_, _, i)| *i)
            .collect();
        loser_bundles.push((m, bundle_rows(&indexes[m], &starts).0));
    }
    let winner_items: Vec<&ModItem> = winner_rows.iter().map(|i| &mods[base].items[*i]).collect();
    let loser_items: Vec<(usize, &ModItem)> = loser_bundles
        .iter()
        .flat_map(|(m, idxs)| idxs.iter().map(move |i| (*m, &mods[*m].items[*i])))
        .collect();

    let mut parts = vec![row_part(mods, rows, class, id, anchor, base)];
    let mut missing = Vec::new();
    if truncated {
        missing.push(format!(
            "connected set hit the {}-row bundle cap; rows past it are not previewed and stay manual",
            crate::relations::BUNDLE_CAP
        ));
    }
    parts.extend(related_parts(
        mods,
        by_id,
        class,
        id,
        base,
        &winner_items,
        &loser_items,
    ));
    let (loc_parts, loc_missing) = localization_parts(mods, base, &winner_items, &loser_items);
    parts.extend(loc_parts);
    missing.extend(loc_missing);
    let (icon_parts, icon_missing) = icon_parts(mods, base, &winner_items, &loser_items);
    parts.extend(icon_parts);
    missing.extend(icon_missing);
    parts.extend(file_parts(&winner_items, &loser_items));
    BundleCandidate {
        mod_index: base,
        parts,
        missing,
    }
}

/// The picked row itself: every attribute/body/set
/// conflict of the (class, id) at every path, plus the
/// duplicate-id conflict, defaults to the base — this is
/// the explicit pick, so third mods do not block it
/// (per-attribute explicit picks still override).
fn row_part(
    mods: &[&ModData],
    rows: &[(usize, ItemPath, usize)],
    class: &str,
    id: &str,
    anchor: ItemPath,
    base: usize,
) -> BundlePart {
    let mut keys = Vec::new();
    let mut paths: Vec<ItemPath> = Vec::new();
    for (_, path, _) in rows {
        if !paths.contains(path) {
            paths.push(*path);
        }
    }
    let mut differing = 0usize;
    for path in &paths {
        let per_mod = per_mod_rows(rows, Some(*path));
        if per_mod.len() < 2 || all_same_set(mods, &per_mod) {
            continue;
        }
        if !per_mod.iter().any(|(m, _)| *m == base) {
            continue;
        }
        let ikey = item_key(class, id, path);
        let whole = per_mod.iter().any(|(_, idxs)| idxs.len() > 1)
            || per_mod.iter().any(|(m, idxs)| {
                idxs.iter()
                    .any(|i| !matches!(mods[*m].items[*i].body, ItemBody::Attributes(_)))
            });
        if whole {
            keys.push(ConflictKey::ItemBody(ikey));
            differing += 1;
        } else {
            for name in attr_names(mods, &per_mod) {
                let versions: Vec<(usize, Option<&AttrValue>)> = per_mod
                    .iter()
                    .map(|(m, idxs)| (*m, attr_of(&mods[*m].items[idxs[0]], name)))
                    .collect();
                let present: Vec<&AttrValue> = versions.iter().filter_map(|(_, v)| *v).collect();
                // Only default attributes the base row
                // actually has: a base-absent attribute
                // cannot win its conflict (absence is not a
                // version), so it stays manual.
                let base_has = versions.iter().any(|(m, v)| *m == base && v.is_some());
                if base_has && present.iter().any(|v| *v != present[0]) {
                    keys.push(ConflictKey::ItemAttr(ikey.clone(), name.to_owned()));
                    differing += 1;
                }
            }
        }
    }
    if paths.len() >= 2 {
        keys.push(ConflictKey::DuplicateId(format!("{class}|{id}")));
    }
    let others: Vec<String> = per_mod_rows(rows, None)
        .iter()
        .filter(|(m, _)| *m != base)
        .map(|(m, _)| mod_ref(mods, *m))
        .collect();
    BundlePart {
        id: "row".into(),
        kind: BundlePartKind::Row,
        label: format!("{class} {id}"),
        detail: format!(
            "{} at {anchor} vs {} ({} differing attribute(s)/version(s) default to the base; explicit per-attribute picks still win)",
            mod_ref(mods, base),
            others.join(", "),
            differing
        ),
        status: BundlePartStatus::Follows,
        default_keys: keys,
        conditional_keys: Vec::new(),
        separate_keys: Vec::new(),
    }
}

fn attr_names(mods: &[&ModData], per_mod: &[(usize, Vec<usize>)]) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    for (m, idxs) in per_mod {
        for i in idxs {
            for attr in mods[*m].items[*i].attributes() {
                if !names.contains(&attr.name) {
                    names.push(attr.name);
                }
            }
        }
    }
    names
}

fn attr_of<'a>(item: &'a ModItem, name: &str) -> Option<&'a AttrValue> {
    item.attributes()
        .iter()
        .find(|a| a.name == name)
        .map(|a| &a.value)
}

/// Related rows: the union of winner/loser bundle rows
/// minus the picked row itself, one part per (class, id).
fn related_parts(
    mods: &[&ModData],
    by_id: &crate::util::FastMap<(&str, &str), RowRefs>,
    class: &str,
    id: &str,
    base: usize,
    winner: &[&ModItem],
    losers: &[(usize, &ModItem)],
) -> Vec<BundlePart> {
    let mut identities: Vec<(&str, &str)> = Vec::new();
    for item in winner.iter().copied().chain(losers.iter().map(|(_, i)| *i)) {
        let key = (item.entry.class, item.id.as_str());
        if key != (class, id) && !identities.contains(&key) {
            identities.push(key);
        }
    }
    identities
        .into_iter()
        .map(|(rclass, rid)| related_part(mods, by_id, rclass, rid, base, winner, losers))
        .collect()
}

fn related_part(
    mods: &[&ModData],
    by_id: &crate::util::FastMap<(&str, &str), RowRefs>,
    class: &str,
    id: &str,
    base: usize,
    winner: &[&ModItem],
    losers: &[(usize, &ModItem)],
) -> BundlePart {
    let rows = by_id.get(&(class, id)).map_or(&[][..], Vec::as_slice);
    let in_winner = winner.iter().any(|i| i.entry.class == class && i.id == id);
    let loser_mods: Vec<usize> = {
        let mut v: Vec<usize> = losers
            .iter()
            .filter(|(_, i)| i.entry.class == class && i.id == id)
            .map(|(m, _)| *m)
            .collect();
        v.dedup();
        v
    };
    let mut default_keys = Vec::new();
    let mut separate_keys = Vec::new();
    let mut paths: Vec<ItemPath> = Vec::new();
    for (_, path, _) in rows {
        if !paths.contains(path) {
            paths.push(*path);
        }
    }
    for path in &paths {
        let per_mod = per_mod_rows(rows, Some(*path));
        if per_mod.len() < 2 || all_same_set(mods, &per_mod) {
            continue;
        }
        let ikey = item_key(class, id, path);
        let whole = per_mod.iter().any(|(_, idxs)| idxs.len() > 1)
            || per_mod.iter().any(|(m, idxs)| {
                idxs.iter()
                    .any(|i| !matches!(mods[*m].items[*i].body, ItemBody::Attributes(_)))
            });
        if whole {
            // Version = the mod's row set at this path,
            // compared by content.
            let versions: Vec<(usize, Option<&Vec<usize>>)> =
                per_mod.iter().map(|(m, idxs)| (*m, Some(idxs))).collect();
            let base_set = versions
                .iter()
                .find(|(m, _)| *m == base)
                .and_then(|(_, v)| *v);
            let differing = match base_set {
                Some(base_idxs) => per_mod
                    .iter()
                    .filter(|(m, idxs)| {
                        *m != base
                            && !same_item_set(mods, &(base, base_idxs.clone()), &(*m, idxs.clone()))
                    })
                    .count(),
                None => usize::MAX,
            };
            if differing <= 1 {
                default_keys.push(ConflictKey::ItemBody(ikey));
            } else {
                separate_keys.push(ConflictKey::ItemBody(ikey));
            }
            continue;
        }
        for name in attr_names(mods, &per_mod) {
            let versions: Vec<(usize, Option<&AttrValue>)> = per_mod
                .iter()
                .map(|(m, idxs)| (*m, attr_of(&mods[*m].items[idxs[0]], name)))
                .collect();
            let present: Vec<&AttrValue> = versions.iter().filter_map(|(_, v)| *v).collect();
            if present.len() < 2 || present.iter().all(|v| *v == present[0]) {
                continue;
            }
            let key = ConflictKey::ItemAttr(ikey.clone(), name.to_owned());
            if eligible(base, &versions) {
                default_keys.push(key);
            } else {
                separate_keys.push(key);
            }
        }
    }
    if paths.len() >= 2 {
        let shipping: Vec<usize> = per_mod_rows(rows, None).iter().map(|(m, _)| *m).collect();
        let bodies_differ = {
            let first = &mods[rows[0].0].items[rows[0].2].body;
            rows.iter()
                .any(|(m, _, i)| &mods[*m].items[*i].body != first)
        };
        if bodies_differ {
            let key = ConflictKey::DuplicateId(format!("{class}|{id}"));
            if shipping.contains(&base) && shipping.iter().filter(|m| **m != base).count() <= 1 {
                default_keys.push(key);
            } else if in_winner || !loser_mods.is_empty() {
                separate_keys.push(key);
            }
        }
    }
    let status = if !separate_keys.is_empty() {
        BundlePartStatus::Separate
    } else if !default_keys.is_empty() {
        BundlePartStatus::Follows
    } else if !in_winner {
        BundlePartStatus::LoserOnly
    } else {
        BundlePartStatus::Carried
    };
    let label = winner
        .iter()
        .copied()
        .chain(losers.iter().map(|(_, i)| *i))
        .find(|i| i.entry.class == class && i.id == id)
        .map_or_else(|| id.to_owned(), ModItem::display_label);
    let detail = format!(
        "{} vs {}: {} conflict(s) follow the bundle, {} separate{}",
        if in_winner {
            mod_ref(mods, base)
        } else {
            format!("{} (absent)", mod_ref(mods, base))
        },
        if loser_mods.is_empty() {
            "no loser copy".to_owned()
        } else {
            loser_mods
                .iter()
                .map(|m| mod_ref(mods, *m))
                .collect::<Vec<_>>()
                .join(", ")
        },
        default_keys.len(),
        separate_keys.len(),
        if status == BundlePartStatus::LoserOnly {
            "; kept, not deleted"
        } else {
            ""
        }
    );
    BundlePart {
        id: format!("row:{class}|{id}"),
        kind: BundlePartKind::RelatedRow,
        label: format!("{class} {label}"),
        detail,
        status,
        default_keys,
        conditional_keys: Vec::new(),
        separate_keys,
    }
}

/// Localization parts: one per referenced key, all
/// languages together (uncheck once for every language).
fn localization_parts(
    mods: &[&ModData],
    base: usize,
    winner: &[&ModItem],
    losers: &[(usize, &ModItem)],
) -> (Vec<BundlePart>, Vec<String>) {
    let mut keys: Vec<String> = Vec::new();
    for item in winner.iter().copied().chain(losers.iter().map(|(_, i)| *i)) {
        for (_, key) in item.lang_keys() {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    if keys.is_empty() {
        return (
            Vec::new(),
            vec!["no localization keys referenced by the connected rows".into()],
        );
    }
    let mut parts = Vec::new();
    for key in keys {
        // (language stem, per-mod text)
        // (language stem, per-mod text)
        type LangVersions<'a> = Vec<(String, Vec<(usize, Option<&'a String>)>)>;
        let mut langs: LangVersions<'_> = Vec::new();
        for (mi, m) in mods.iter().enumerate() {
            for (lang, entries) in &m.localizations {
                let stem = lang.pak_stem().to_owned();
                let entry = if let Some(entry) = langs.iter_mut().find(|(s, _)| *s == stem) {
                    entry
                } else {
                    langs.push((stem, Vec::new()));
                    langs.last_mut().expect("just pushed")
                };
                entry.1.push((mi, entries.get(&key)));
            }
        }
        let shipped_anywhere = langs
            .iter()
            .any(|(_, versions)| versions.iter().any(|(_, v)| v.is_some()));
        if !shipped_anywhere {
            parts.push(BundlePart {
                id: format!("loc:{key}"),
                kind: BundlePartKind::Localization,
                label: key,
                detail: "referenced by the connected rows, shipped by no source".into(),
                status: BundlePartStatus::Missing,
                default_keys: Vec::new(),
                conditional_keys: Vec::new(),
                separate_keys: Vec::new(),
            });
            continue;
        }
        let mut default_keys = Vec::new();
        let mut separate_keys = Vec::new();
        let mut detail_parts: Vec<String> = Vec::new();
        let mut base_ships = false;
        for (stem, versions) in &langs {
            let present: Vec<(usize, &String)> = versions
                .iter()
                .filter_map(|(m, v)| v.map(|v| (*m, v)))
                .collect();
            if present.is_empty() {
                continue;
            }
            base_ships |= present.iter().any(|(m, _)| *m == base);
            let shown: Vec<String> = present
                .iter()
                .map(|(m, v)| format!("{} {}", mod_ref(mods, *m), shown_plain(v)))
                .collect();
            detail_parts.push(format!("{stem}: {}", shown.join(" vs ")));
            if present.iter().all(|(_, v)| *v == present[0].1) {
                continue;
            }
            let ckey = ConflictKey::Loc(stem.clone(), key.clone());
            if eligible(base, versions) {
                default_keys.push(ckey);
            } else {
                separate_keys.push(ckey);
            }
        }
        let status = if !separate_keys.is_empty() {
            BundlePartStatus::Separate
        } else if !default_keys.is_empty() {
            BundlePartStatus::Follows
        } else if !base_ships {
            BundlePartStatus::LoserOnly
        } else {
            BundlePartStatus::Carried
        };
        parts.push(BundlePart {
            id: format!("loc:{key}"),
            kind: BundlePartKind::Localization,
            label: key,
            detail: detail_parts.join("; "),
            status,
            default_keys,
            conditional_keys: Vec::new(),
            separate_keys,
        });
    }
    (parts, Vec::new())
}

/// Icon parts: one per referenced icon id. The pool icon
/// conflict defaults directly; the split-DDS set's file
/// unit defaults conditionally (verified against the
/// real variants in the loose phase).
fn icon_parts(
    mods: &[&ModData],
    base: usize,
    winner: &[&ModItem],
    losers: &[(usize, &ModItem)],
) -> (Vec<BundlePart>, Vec<String>) {
    let mut ids: Vec<String> = Vec::new();
    for item in winner.iter().copied().chain(losers.iter().map(|(_, i)| *i)) {
        if let Some(icon_id) = item.icon_id()
            && !ids.contains(&icon_id)
        {
            ids.push(icon_id);
        }
    }
    if ids.is_empty() {
        return (
            Vec::new(),
            vec!["no icon referenced by the connected rows".into()],
        );
    }
    let mut parts = Vec::new();
    for icon_id in ids {
        // Per mod: the pool icon for this id, if shipped.
        let shipped: Vec<(usize, Option<&crate::model::Icon>)> = mods
            .iter()
            .enumerate()
            .map(|(mi, m)| (mi, m.get_icon(&icon_id)))
            .collect();
        if shipped.iter().all(|(_, icon)| icon.is_none()) {
            parts.push(BundlePart {
                id: format!("icon:{icon_id}"),
                kind: BundlePartKind::Icon,
                label: icon_id.clone(),
                detail: "referenced by the connected rows, shipped by no source".into(),
                status: BundlePartStatus::Missing,
                default_keys: Vec::new(),
                conditional_keys: Vec::new(),
                separate_keys: Vec::new(),
            });
            continue;
        }
        // Group by inner mount path: the same icon id at
        // different paths is two shipped files, and the
        // loser's path is kept (listed), never deleted.
        let mut inners: Vec<String> = Vec::new();
        for (_, icon) in &shipped {
            if let Some(icon) = icon {
                let inner = icon.path.inner().replace('\\', "/").to_ascii_lowercase();
                if !inners.contains(&inner) {
                    inners.push(inner);
                }
            }
        }
        let mut default_keys = Vec::new();
        let mut conditional_keys = Vec::new();
        let mut separate_keys = Vec::new();
        let mut detail_parts: Vec<String> = Vec::new();
        let base_ships = shipped.iter().any(|(m, icon)| *m == base && icon.is_some());
        for inner in &inners {
            let versions: Vec<(usize, Option<&Vec<u8>>)> = shipped
                .iter()
                .map(|(mi, icon)| {
                    (
                        *mi,
                        icon.filter(|icon| {
                            icon.path
                                .inner()
                                .replace('\\', "/")
                                .eq_ignore_ascii_case(inner)
                        })
                        .map(|icon| &icon.data),
                    )
                })
                .collect();
            let present: Vec<String> = versions
                .iter()
                .filter_map(|(m, v)| {
                    v.map(|data| {
                        let split = split_part_count(mods[*m], inner);
                        format!(
                            "{} {} bytes{}",
                            mod_ref(mods, *m),
                            data.len(),
                            if split > 0 {
                                format!(" + {split} split part(s)")
                            } else {
                                String::new()
                            }
                        )
                    })
                })
                .collect();
            detail_parts.push(format!("{inner}: {}", present.join(" vs ")));
            let differing = {
                let present_data: Vec<&Vec<u8>> = versions.iter().filter_map(|(_, v)| *v).collect();
                present_data.iter().any(|d| *d != present_data[0])
            };
            let base_here = versions.iter().any(|(m, v)| *m == base && v.is_some());
            if differing {
                let ckey = ConflictKey::Icon(inner.clone());
                if eligible(base, &versions) {
                    default_keys.push(ckey);
                } else {
                    separate_keys.push(ckey);
                }
            }
            // The split set follows the same pick whenever
            // the base ships this path (even when the main
            // .dds agrees, the mips may differ); the loose
            // phase verifies third-mod eligibility against
            // the real file variants.
            if base_here {
                conditional_keys.push(ConflictKey::File(format!("data/{inner}")));
            }
        }
        if inners.len() > 1 {
            detail_parts.push(
                "same icon id at several paths: every path ships, the loser's is kept".into(),
            );
        }
        let status = if !separate_keys.is_empty() {
            BundlePartStatus::Separate
        } else if !default_keys.is_empty() || !conditional_keys.is_empty() {
            BundlePartStatus::Follows
        } else if !base_ships {
            BundlePartStatus::LoserOnly
        } else {
            BundlePartStatus::Carried
        };
        parts.push(BundlePart {
            id: format!("icon:{icon_id}"),
            kind: BundlePartKind::Icon,
            label: icon_id,
            detail: detail_parts.join("; "),
            status,
            default_keys,
            conditional_keys,
            separate_keys,
        });
    }
    (parts, Vec::new())
}

/// Split-DDS parts of `inner` held in a mod's carried
/// entries (pak parts of a full load; loose parts on disk
/// are counted by the loose phase, not here).
fn split_part_count(m: &ModData, inner: &str) -> usize {
    let base = format!("data/{}", inner.to_ascii_lowercase());
    m.carried
        .iter()
        .filter(|entry| {
            let dest = entry.dest.to_ascii_lowercase();
            dest.strip_prefix(&base)
                .is_some_and(|suffix| suffix.starts_with('.') && suffix.len() > 1)
        })
        .count()
}

/// Referenced-file parts: path-valued attributes
/// (scripts, materials, entities, …) of the connected
/// rows. The file conflict defaults conditionally — the
/// loose phase verifies the base actually ships a variant
/// and no third mod differs.
fn file_parts(winner: &[&ModItem], losers: &[(usize, &ModItem)]) -> Vec<BundlePart> {
    const EXTS: &[&str] = &[".lua", ".mtl", ".ent", ".adb", ".xml", ".dds", ".png"];
    let mut refs: Vec<(String, bool)> = Vec::new(); // (inner, winner references)
    let mut collect = |item: &ModItem, from_winner: bool| {
        for attr in item.attributes() {
            let AttrValue::Str(value) = &attr.value else {
                continue;
            };
            let value = value.trim().replace('\\', "/");
            let lower = value.to_ascii_lowercase();
            if !value.contains('/')
                || !EXTS.iter().any(|ext| lower.ends_with(ext))
                || lower.starts_with("libs/tables/")
                || lower.starts_with("libs/ui/textures/")
            {
                continue;
            }
            let inner = lower
                .strip_prefix("data/")
                .map_or(lower.as_str(), |rest| rest)
                .to_owned();
            match refs.iter_mut().find(|(known, _)| *known == inner) {
                Some((_, winner_ref)) => *winner_ref |= from_winner,
                None => refs.push((inner, from_winner)),
            }
        }
    };
    for item in winner {
        collect(item, true);
    }
    for (_, item) in losers {
        collect(item, false);
    }
    refs.into_iter()
        .map(|(inner, winner_ref)| BundlePart {
            id: format!("file:{inner}"),
            kind: BundlePartKind::File,
            label: inner.clone(),
            detail: if winner_ref {
                "referenced by the winner's rows; the shipped file follows the bundle when the base ships it and no third mod differs".into()
            } else {
                "referenced only by a loser's rows; kept, not deleted".into()
            },
            status: if winner_ref {
                BundlePartStatus::Follows
            } else {
                BundlePartStatus::LoserOnly
            },
            default_keys: Vec::new(),
            conditional_keys: if winner_ref {
                vec![ConflictKey::File(format!("data/{inner}"))]
            } else {
                Vec::new()
            },
            separate_keys: Vec::new(),
        })
        .collect()
}
