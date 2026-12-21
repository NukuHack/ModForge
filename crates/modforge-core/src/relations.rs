//! Related items: rows that reference each other by id, e.g.
//! `perk_buff(perk_id, buff_id)` links a `Perk` and a `Buff`.
//! Copying one row without its partners (or with colliding ids) is the
//! classic modding footgun, so ModForge treats the connected set as a
//! bundle that can be copied/duplicated together with fresh ids and all
//! internal references rewritten.

use crate::model::{AttrValue, ListSeparator, ModItem};
use indexmap::{IndexMap, IndexSet};
use std::collections::HashSet;

/// Attribute names known to reference another row's id.
const REF_ATTRS: &[&str] = &[
    "perk_id",
    "first_perk_id",
    "second_perk_id",
    "buff_id",
    "item_id",
    "parent_id",
    "owner_id",
    // Document sketch -> BlacksmithRecipe (non-UUID r_* ids) and
    // recipe localisation keys.
    "BlacksmithRecipeId",
    "UIName",
    "UIDesc",
];

#[must_use]
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.as_bytes().get(8) == Some(&b'-') && uuid::Uuid::parse_str(s).is_ok()
}

/// Ids `item` references through known reference attributes (or any
/// attribute whose value token is a UUID), plus parsed child elements
/// that name another row: `ClothingPresetRef`, `InventoryPresetRef`,
/// `WeaponPresetRef`, `PresetItem`, … all carry the target in `Name`.
fn referenced_ids(item: &ModItem) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for a in item.attributes() {
        let known =
            REF_ATTRS.contains(&a.name) || crate::util::contains_ignore_case(a.name, "preset");
        match &a.value {
            // unknown attributes only matter if they can hold a UUID token
            AttrValue::Str(v) | AttrValue::Uuid(v) if known || v.len() >= 36 => {
                out.extend(tokens(v).filter(|t| known || is_uuid(t)));
            }
            AttrValue::XmlNode(node) => collect_node_refs(node, &mut out),
            _ => {}
        }
    }
    // Bare numeric ids collide across classes (AlchemyRecipe 12 vs
    // every other table's row 12): treating them as references made
    // one recipe "directly related" to 1266 rows.
    out.retain(|id| !id.chars().all(|c| c.is_ascii_digit()));
    // Same target named by two attributes (perk_id plus a
    // preset attr, a token repeated in a list): one
    // reference, not two — duplicates inflated the index's
    // referrer lists and every neighbours() walk. Refs per
    // row are a handful, so the linear dedupe is free.
    let mut deduped: Vec<&str> = Vec::with_capacity(out.len());
    for id in out {
        if !deduped.contains(&id) {
            deduped.push(id);
        }
    }
    deduped
}

/// Owned referenced ids of `item` (see `referenced_ids`),
/// for extraction on one thread and index building on another.
#[must_use]
pub fn referenced_ids_owned(item: &ModItem) -> Vec<String> {
    let mut targets = referenced_ids(item);
    targets.retain(|id| item.entry.id_key.contains('+') || *id != item.id);
    targets.into_iter().map(str::to_owned).collect()
}

fn collect_node_refs<'a>(node: &'a crate::xml::XmlNode, out: &mut Vec<&'a str>) {
    for (name, value) in &node.attrs {
        if (matches!(name.as_str(), "Name" | "Id" | "id" | "StringName")
            || name.ends_with("Id")
            || name.ends_with("_id"))
            && !value.trim().is_empty()
        {
            out.push(value.trim());
        }
    }
    for child in &node.children {
        collect_node_refs(child, out);
    }
}

/// Which class a reference attribute points at, when known.
/// `AnyClass` references resolve only when exactly one bundle
/// row carries the id — with the same id in two classes an
/// untyped reference cannot be told apart and is left alone
/// rather than rewritten to the wrong row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefTarget {
    Class(&'static str),
    AnyClass,
}

/// Reference attributes clone rewrites. Everything else —
/// descriptions, notes, UI text mentioning an id — is
/// unrelated text and stays byte-identical. Localisation
/// keys (`UIName`/`UIDesc`) and icon ids are not row
/// references: clones keep sharing them deliberately.
fn reference_target(attr: &str) -> Option<RefTarget> {
    match attr {
        "perk_id" | "first_perk_id" | "second_perk_id" => Some(RefTarget::Class("Perk")),
        "buff_id" => Some(RefTarget::Class("Buff")),
        "BlacksmithRecipeId" => Some(RefTarget::Class("BlacksmithRecipe")),
        "IconId" | "icon_id" | "Icon" | "icon" | "UIName" | "UIDesc" | "UIInfo" => None,
        "item_id" | "parent_id" | "owner_id" => Some(RefTarget::AnyClass),
        _ if crate::util::contains_ignore_case(attr, "preset")
            || attr.ends_with("_id")
            || attr.ends_with("Id") =>
        {
            Some(RefTarget::AnyClass)
        }
        _ => None,
    }
}

/// Fresh-id lookup keyed by (class, id): the same id in two
/// classes is two different rows and gets two different
/// fresh ids.
type IdRemap = IndexMap<(&'static str, String), String>;

fn resolve_ref<'a>(remap: &'a IdRemap, target: RefTarget, token: &str) -> Option<&'a String> {
    match target {
        RefTarget::Class(class) => remap.get(&(class, token.to_owned())),
        RefTarget::AnyClass => {
            let mut found: Option<&String> = None;
            for ((_, id), new) in remap {
                if id == token {
                    match found {
                        None => found = Some(new),
                        Some(prev) if prev != new => return None,
                        Some(_) => {}
                    }
                }
            }
            found
        }
    }
}

fn rewrite_node_refs(node: &mut crate::xml::XmlNode, remap: &IdRemap) {
    // `InventoryPresetRef` -> `InventoryPreset` rows;
    // `PresetItem` and friends point at item-ish rows of no
    // single class.
    let target = match node.tag.strip_suffix("Ref") {
        Some(class) if remap.keys().any(|(c, _)| *c == class) => {
            // Leak-free class lookup: reuse the remap key's
            // &'static str for the matched class.
            let class = remap
                .keys()
                .map(|(c, _)| *c)
                .find(|c| *c == class)
                .expect("checked any");
            RefTarget::Class(class)
        }
        _ => RefTarget::AnyClass,
    };
    for (name, value) in &mut node.attrs {
        let is_ref = matches!(name.as_str(), "Name" | "Id" | "id" | "StringName")
            || name.ends_with("Id")
            || name.ends_with("_id");
        if is_ref && let Some(new) = resolve_ref(remap, target, value.trim()) {
            *value = new.clone();
        }
    }
    for child in &mut node.children {
        rewrite_node_refs(child, remap);
    }
}

fn tokens(value: &str) -> impl Iterator<Item = &str> {
    value
        .split([',', ';', ' '])
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

/// Whole-bundle BFS cap: beyond this many connected rows the
/// bundle is truncated and says so instead of silently
/// copying a partial set.
pub const BUNDLE_CAP: usize = 50;

/// Bundle/direct positions plus whether the cap cut the
/// connected set short.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BundlePositions {
    pub positions: Vec<usize>,
    pub truncated: bool,
}

/// Prebuilt relation index over a pool of items (positions into the
/// caller's pool). Building it scans every attribute of every row —
/// at base-game scale (~100k rows) that is the quarter-second hitch
/// when opening an item — so the GUI builds it once per data
/// generation and reuses it for every selection.
#[derive(Debug, Default)]
pub struct RelationIndex {
    /// Every distinct id (row ids and referenced ids) stored once;
    /// everything below refers to it by index. Not `&'a str` borrows
    /// from the pool: the GUI caches this index in the same struct
    /// that owns the pool, which a lifetime cannot express
    /// (self-referential), and not `Arc<str>`: one owned copy plus
    /// `u32` indices is smaller and needs no refcounting.
    ids: crate::util::FastIndexSet<String>,
    by_id: crate::util::FastIndexMap<u32, Vec<usize>>,
    referrers: crate::util::FastIndexMap<u32, Vec<usize>>,
    refs: Vec<Vec<u32>>,
    classes: Vec<&'static str>,
    /// Each row's own id index, so the bundle walk can find
    /// referrers without cloning id strings per candidate.
    own_ids: Vec<u32>,
}

impl RelationIndex {
    fn with_capacity(rows: usize) -> RelationIndex {
        RelationIndex {
            ids: crate::util::FastIndexSet::with_capacity_and_hasher(rows, Default::default()),
            by_id: crate::util::FastIndexMap::with_capacity_and_hasher(rows, Default::default()),
            referrers: crate::util::FastIndexMap::default(),
            refs: Vec::with_capacity(rows),
            classes: Vec::with_capacity(rows),
            own_ids: Vec::with_capacity(rows),
        }
    }

    fn intern_id(&mut self, id: &str) -> u32 {
        if let Some(index) = self.ids.get_index_of(id) {
            return index as u32;
        }
        self.ids.insert(id.to_owned());
        (self.ids.len() - 1) as u32
    }

    /// One row into the index: the shared core of
    /// `index_one` (borrowed pool) and `build_from_rows`
    /// (pre-extracted owned rows), which hand-copied it.
    fn add_row<'a>(
        &mut self,
        pos: usize,
        class: &'static str,
        id: &str,
        targets: impl IntoIterator<Item = &'a str>,
    ) {
        let own = self.intern_id(id);
        self.own_ids.push(own);
        self.by_id.entry(own).or_default().push(pos);
        self.classes.push(class);
        let refs: Vec<u32> = targets.into_iter().map(|id| self.intern_id(id)).collect();
        for &target in &refs {
            self.referrers.entry(target).or_default().push(pos);
        }
        self.refs.push(refs);
    }

    fn index_one(&mut self, pos: usize, item: &ModItem) {
        // A row's own single id attribute is not a reference to
        // itself; composite-key parts are references to other rows.
        let mut targets = referenced_ids(item);
        targets.retain(|id| item.entry.id_key.contains('+') || *id != item.id);
        self.add_row(pos, item.entry.class, &item.id, targets);
    }

    /// Build from pre-extracted owned rows `(class, id, refs)`:
    /// the GUI extracts rows in parallel on selection, then
    /// builds the index on a worker so the click frame only
    /// shows a loading placeholder.
    #[must_use]
    pub fn build_from_rows(rows: Vec<(&'static str, String, Vec<String>)>) -> RelationIndex {
        let mut index = RelationIndex::with_capacity(rows.len());
        for (pos, (class, id, refs)) in rows.into_iter().enumerate() {
            index.add_row(pos, class, &id, refs.iter().map(String::as_str));
        }
        index
    }

    #[must_use]
    pub fn build<'a>(pool: impl IntoIterator<Item = &'a ModItem>) -> RelationIndex {
        pool.into_iter()
            .enumerate()
            .fold(RelationIndex::default(), |mut index, (pos, item)| {
                index.index_one(pos, item);
                index
            })
    }

    /// Parallel build over a borrowed pool (startup/first-open).
    #[must_use]
    pub fn build_parallel(pool: &[&ModItem]) -> RelationIndex {
        let threads = std::thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get)
            .min(pool.len().max(1));
        if threads <= 1 || pool.len() < 4096 {
            return RelationIndex::build(pool.iter().copied());
        }
        let chunk_size = pool.len().div_ceil(threads);
        let parts: Vec<RelationIndex> = std::thread::scope(|scope| {
            #[allow(clippy::needless_collect, reason = "spawn all chunks before joining")]
            let handles: Vec<_> = pool
                .chunks(chunk_size)
                .enumerate()
                .map(|(ci, chunk)| {
                    scope.spawn(move || {
                        let mut index = RelationIndex::with_capacity(chunk.len());
                        for (off, item) in chunk.iter().enumerate() {
                            // Offset by the full chunk size: the last
                            // chunk is short, and its own length would
                            // shift every position in it.
                            index.index_one(ci * chunk_size + off, item);
                        }
                        index
                    })
                })
                .collect();
            handles.into_iter().map(crate::util::join_worker).collect()
        });
        let mut out = RelationIndex::with_capacity(pool.len());
        for part in parts {
            // Translate the chunk's id indices into the merged table.
            let remap: Vec<u32> = part.ids.iter().map(|id| out.intern_id(id)).collect();
            for (id, positions) in part.by_id {
                out.by_id
                    .entry(remap[id as usize])
                    .or_default()
                    .extend(positions);
            }
            for (id, positions) in part.referrers {
                out.referrers
                    .entry(remap[id as usize])
                    .or_default()
                    .extend(positions);
            }
            out.refs.extend(
                part.refs
                    .into_iter()
                    .map(|refs| refs.into_iter().map(|id| remap[id as usize]).collect()),
            );
            out.classes.extend(part.classes);
            out.own_ids
                .extend(part.own_ids.iter().map(|id| remap[*id as usize]));
        }
        out
    }

    /// Pool position of a row, if present.
    #[must_use]
    pub fn position_of(&self, class: &str, id: &str) -> Option<usize> {
        // by_id + the per-position class table replaces a second
        // (class, id) map: one less id clone per row at build, and
        // no owned key allocation per lookup.
        let id = self.ids.get_index_of(id)? as u32;
        self.by_id
            .get(&id)?
            .iter()
            .copied()
            .find(|&pos| self.classes.get(pos) == Some(&class))
    }

    /// Positions of rows whose id is exactly `id` (clickable
    /// attribute values resolve through this).
    #[must_use]
    pub fn positions_with_id(&self, id: &str) -> &[usize] {
        self.ids
            .get_index_of(id)
            .and_then(|id| self.by_id.get(&(id as u32)))
            .map_or(&[], Vec::as_slice)
    }

    fn neighbours(&self, pos: usize) -> impl Iterator<Item = usize> + '_ {
        let forward = self
            .refs
            .get(pos)
            .into_iter()
            .flatten()
            .flat_map(|target| self.by_id.get(target).into_iter().flatten().copied());
        let backward = self
            .own_ids
            .get(pos)
            .and_then(|id| self.referrers.get(id))
            .into_iter()
            .flatten()
            .copied();
        // Rows referencing the same id/key (e.g. two recipes
        // sharing a UIName localisation key, which is no row's
        // own id) are neighbours too.
        let shared = self
            .refs
            .get(pos)
            .into_iter()
            .flatten()
            .flat_map(|target| self.referrers.get(target).into_iter().flatten().copied());
        forward.chain(backward).chain(shared)
    }

    /// One layer around `start`: itself plus rows it directly
    /// references and rows directly referencing it.
    #[must_use]
    pub fn direct_positions(&self, start: usize) -> BundlePositions {
        let mut seen = IndexSet::from([start]);
        seen.extend(self.neighbours(start));
        BundlePositions {
            positions: seen.into_iter().collect(),
            truncated: false,
        }
    }

    /// Whole connected bundle around `start` (BFS both
    /// directions, capped at [`BUNDLE_CAP`] to avoid
    /// pathological graphs; `truncated` reports the cap).
    #[must_use]
    pub fn bundle_positions(&self, start: usize) -> BundlePositions {
        let mut seen = IndexSet::from([start]);
        let mut frontier = vec![start];
        while let Some(pos) = frontier.pop() {
            if seen.len() >= BUNDLE_CAP {
                break;
            }
            for cand in self.neighbours(pos) {
                if seen.insert(cand) {
                    frontier.push(cand);
                    if seen.len() >= BUNDLE_CAP {
                        break;
                    }
                }
            }
        }
        // Truncated only when a connected row was actually
        // left out: exactly BUNDLE_CAP rows total is complete.
        let truncated = seen.len() >= BUNDLE_CAP
            && seen
                .iter()
                .any(|&pos| self.neighbours(pos).any(|cand| !seen.contains(&cand)));
        BundlePositions {
            positions: seen.into_iter().collect(),
            truncated,
        }
    }
}

/// Borrowed bundle: no item clones. Builds a throwaway index; the
/// GUI caches [`RelationIndex`] instead.
#[must_use]
pub fn bundle_refs<'a>(start: &'a ModItem, pool: &[&'a ModItem]) -> Vec<&'a ModItem> {
    let index = RelationIndex::build_parallel(pool);
    let Some(start_pos) = index.position_of(start.entry.class, &start.id) else {
        return vec![start];
    };
    index
        .bundle_positions(start_pos)
        .positions
        .into_iter()
        .map(|pos| pool[pos])
        .collect()
}

/// Clone a bundle with fresh ids that collide with nothing
/// in `taken` ((class, id) pairs — the same id in another
/// class is a different row): UUID ids get new UUIDs, other
/// ids get a `_copy` suffix. Reference attributes pointing
/// at bundle rows are rewritten (typed references resolve
/// per class; untyped ones only when unambiguous), as are
/// `perk_name`/`buff_name`-style name attributes (suffixed
/// `_copy`). Unrelated text mentioning an id is untouched.
#[must_use]
pub fn clone_bundle<S: std::hash::BuildHasher>(
    items: &[ModItem],
    taken: &HashSet<(&str, &str), S>,
) -> Vec<ModItem> {
    // Borrowed taken ids (73k at base-game scale — cloning them into
    // an owned set per bundle copy was pure waste); only the fresh
    // ids generated here are owned.
    let mut used: IndexSet<(&'static str, String)> = IndexSet::new();
    let mut remap: IdRemap = IndexMap::new();
    for item in items {
        // Composite-key join rows have no id of their own: their
        // identity is the referenced ids, rewritten below.
        let key = (item.entry.class, item.id.clone());
        if remap.contains_key(&key) || item.entry.id_key.contains('+') {
            continue;
        }
        let class = item.entry.class;
        let is_taken = |candidate: &str| {
            taken.contains(&(class, candidate)) || used.contains(&(class, candidate.to_owned()))
        };
        let new_id = if is_uuid(&item.id) {
            loop {
                let candidate = uuid::Uuid::new_v4().to_string();
                if !is_taken(&candidate) {
                    break candidate;
                }
            }
        } else {
            let mut candidate = format!("{}_copy", item.id);
            let mut n = 2;
            while is_taken(&candidate) {
                candidate = format!("{}_copy{n}", item.id);
                n += 1;
            }
            candidate
        };
        used.insert((class, new_id.clone()));
        remap.insert(key, new_id);
    }

    items
        .iter()
        .map(|item| {
            let mut copy = item.clone();
            let own_new = remap.get(&(item.entry.class, item.id.clone())).cloned();
            if let Some(new_id) = &own_new {
                copy.id.clone_from(new_id);
            }
            for attr in copy.attributes_mut().into_iter().flatten() {
                if let AttrValue::XmlNode(node) = &mut attr.value {
                    rewrite_node_refs(node, &remap);
                    continue;
                }
                let value = attr.serialize();
                // The row's own id attribute takes its fresh id.
                if !item.entry.id_key.contains('+') && item.entry.id_keys().any(|k| k == attr.name)
                {
                    if let Some(new_id) = &own_new {
                        attr.value = AttrValue::Str(new_id.clone());
                    }
                    continue;
                }
                // Reference attributes: rewrite exact tokens
                // that resolve to a bundle row.
                if let Some(target) = reference_target(attr.name) {
                    let mut changed = false;
                    let rewritten: Vec<String> = tokens(&value)
                        .map(|token| {
                            resolve_ref(&remap, target, token).map_or_else(
                                || token.to_owned(),
                                |new| {
                                    changed = true;
                                    new.clone()
                                },
                            )
                        })
                        .collect();
                    if changed {
                        let sep = if value.contains(',') {
                            ListSeparator::Comma
                        } else {
                            ListSeparator::Space
                        };
                        attr.value = AttrValue::Str(rewritten.join(&sep.as_char().to_string()));
                    }
                    continue;
                }
                // Human name attributes get a _copy suffix so the clone
                // is distinguishable (and name-keyed lookups stay unique).
                if matches!(attr.name, "perk_name" | "buff_name" | "Name" | "name")
                    && !value.is_empty()
                    && !value.ends_with("_copy")
                {
                    attr.value = AttrValue::Str(format!("{value}_copy"));
                }
            }
            if copy.entry.id_key.contains('+') {
                let parts: Vec<String> = copy
                    .entry
                    .id_keys()
                    .map(|k| {
                        copy.attributes()
                            .iter()
                            .find(|a| a.name == k)
                            .map_or_else(String::new, super::model::Attribute::serialize)
                    })
                    .collect();
                copy.id = parts.join("+");
            }
            copy
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Attribute, ItemEntry};

    fn item(class: &str, id: &str, attrs: &[(&str, &str)]) -> ModItem {
        let entry = ItemEntry::by_class(class).unwrap();
        let mut it = ModItem::new(entry, id, format!("x:{}.xml", entry.file_name));
        *it.attributes_mut().unwrap() =
            attrs.iter().map(|(n, v)| Attribute::create(n, v)).collect();
        it
    }

    fn bundle(start: &ModItem, pool: &[ModItem]) -> Vec<ModItem> {
        let refs: Vec<&ModItem> = pool.iter().collect();
        bundle_refs(start, &refs).into_iter().cloned().collect()
    }

    const PERK: &str = "47a2cb9d-1932-4eba-aaf5-cd21f3a2ffe2";
    const BUFF: &str = "71effec1-5f83-49e8-9389-e7d9b5df80ce";

    fn pool() -> Vec<ModItem> {
        vec![
            item(
                "Perk",
                PERK,
                &[("perk_id", PERK), ("perk_name", "Enthusiast")],
            ),
            item(
                "Buff",
                BUFF,
                &[("buff_id", BUFF), ("buff_name", "perk_enthusiast")],
            ),
            item(
                "PerkBuff",
                &format!("{PERK}+{BUFF}"),
                &[("perk_id", PERK), ("buff_id", BUFF)],
            ),
            item("Perk", "other", &[("perk_id", "other")]),
        ]
    }

    #[test]
    fn build_from_rows_matches_build() {
        let pool = pool();
        let refs: Vec<&ModItem> = pool.iter().collect();
        let direct = RelationIndex::build_parallel(&refs);
        let rows = pool
            .iter()
            .map(|i| (i.entry.class, i.id.clone(), referenced_ids_owned(i)))
            .collect();
        let from_rows = RelationIndex::build_from_rows(rows);
        for item in &pool {
            assert_eq!(
                direct.positions_with_id(&item.id),
                from_rows.positions_with_id(&item.id)
            );
            let pos = direct.position_of(item.entry.class, &item.id).unwrap();
            assert_eq!(
                direct.bundle_positions(pos),
                from_rows.bundle_positions(pos)
            );
        }
    }

    #[test]
    fn duplicate_reference_targets_count_once() {
        // Same target via two ref attributes and a repeated
        // list token: one owned reference, order kept.
        let it = item(
            "PerkBuff",
            &format!("{PERK}+{BUFF}"),
            &[
                ("perk_id", PERK),
                ("buff_id", &format!("{BUFF},{BUFF}")),
                ("parent_id", PERK),
            ],
        );
        assert_eq!(referenced_ids_owned(&it), [PERK, BUFF]);
    }

    #[test]
    fn bundle_from_any_member() {
        let pool = pool();
        for start in &pool[..3] {
            let b = bundle(start, &pool);
            assert_eq!(b.len(), 3, "from {}", start.entry.class);
        }
    }

    #[test]
    fn parallel_index_positions_match_serial() {
        // Above the 4096 parallel threshold with a size no thread
        // count divides evenly, so the last chunk is short: its
        // positions must still be offset by the full chunk size,
        // not by the short chunk's own length.
        let pool: Vec<ModItem> = (0..5003)
            .map(|i| {
                let id = format!("row{i}");
                item("Perk", &id, &[("perk_id", &id)])
            })
            .collect();
        let refs: Vec<&ModItem> = pool.iter().collect();
        let index = RelationIndex::build_parallel(&refs);
        for (pos, it) in pool.iter().enumerate() {
            assert_eq!(index.position_of("Perk", &it.id), Some(pos), "{}", it.id);
            assert_eq!(index.positions_with_id(&it.id), [pos], "{}", it.id);
        }
    }

    #[test]
    fn clone_rewrites_ids_and_refs() {
        let pool = pool();
        let taken: HashSet<(&str, &str)> = pool
            .iter()
            .map(|i| (i.entry.class, i.id.as_str()))
            .collect();
        let cloned = clone_bundle(&bundle(&pool[2], &pool), &taken);
        assert_eq!(cloned.len(), 3);
        let perk = cloned.iter().find(|i| i.entry.class == "Perk").unwrap();
        let buff = cloned.iter().find(|i| i.entry.class == "Buff").unwrap();
        let link = cloned.iter().find(|i| i.entry.class == "PerkBuff").unwrap();
        assert_ne!(perk.id, PERK);
        assert_ne!(buff.id, BUFF);
        assert!(is_uuid(&perk.id) && is_uuid(&buff.id));
        assert_eq!(
            link.attr_string("perk_id").as_deref(),
            Some(perk.id.as_str())
        );
        assert_eq!(
            link.attr_string("buff_id").as_deref(),
            Some(buff.id.as_str())
        );
        assert_eq!(
            perk.attr_string("perk_id").as_deref(),
            Some(perk.id.as_str())
        );
        assert_eq!(
            perk.attr_string("perk_name").as_deref(),
            Some("Enthusiast_copy")
        );
    }
    #[test]
    fn blacksmith_sketch_and_recipe_lang_keys_join_bundle() {
        // Document.BlacksmithRecipeId is a non-UUID r_* id and
        // recipe UIName/UIDesc are localisation StringName keys:
        // both must count as references so Related/bundle-clone
        // include the sketch and rows sharing the lang keys.
        let pool = vec![
            item(
                "Document",
                "doc_sketch",
                &[("Id", "doc_sketch"), ("BlacksmithRecipeId", "r_sword")],
            ),
            item(
                "BlacksmithRecipe",
                "r_sword",
                &[
                    ("Id", "r_sword"),
                    ("UIName", "nm_recipe_sword"),
                    ("UIDesc", "in_recipe_sword"),
                ],
            ),
            item(
                "BlacksmithRecipe",
                "r_other",
                &[("Id", "r_other"), ("UIName", "nm_recipe_sword")],
            ),
            item("Document", "doc_unrelated", &[("Id", "doc_unrelated")]),
        ];
        let b = bundle(&pool[0], &pool);
        assert_eq!(b.len(), 3, "sketch + recipe + row sharing UIName key");
        assert!(b.iter().any(|i| i.id == "r_sword"));
        // lang_keys recognises UIDesc too (Lang page Related).
        let lang = pool[1].lang_keys();
        let keys: Vec<&str> = lang.iter().map(|(_, k)| k.as_str()).collect();
        assert!(keys.contains(&"nm_recipe_sword") && keys.contains(&"in_recipe_sword"));
        // Clone rewrites the sketch's recipe reference.
        let taken: HashSet<(&str, &str)> = pool
            .iter()
            .map(|i| (i.entry.class, i.id.as_str()))
            .collect();
        let cloned = clone_bundle(&b, &taken);
        let sketch = cloned.iter().find(|i| i.id == "doc_sketch_copy").unwrap();
        assert_eq!(
            sketch.attr_string("BlacksmithRecipeId").as_deref(),
            Some("r_sword_copy")
        );
    }

    #[test]
    fn preset_child_refs_join_bundle_and_clone_rewrites_them() {
        // InventoryPreset rows reference other presets/items through
        // parsed child elements, not plain attributes.
        let mut preset = item(
            "InventoryPreset",
            "clothes_cuman_combatLevel_tro",
            &[
                ("Name", "clothes_cuman_combatLevel_tro"),
                ("Mode", "OneChild"),
            ],
        );
        let node = |tag: &str, attrs: &[(&str, &str)]| {
            let mut n = crate::xml::XmlNode::new(tag);
            n.attrs = attrs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            n
        };
        preset.attributes_mut().unwrap().extend([
            Attribute::new(
                "InventoryPresetRef[0]",
                AttrValue::XmlNode(node(
                    "InventoryPresetRef",
                    &[
                        ("Name", "armor_cuman_combat_level_2"),
                        ("CombatLevel", "0.5"),
                    ],
                )),
            ),
            Attribute::new(
                "PresetItem",
                AttrValue::XmlNode(node(
                    "PresetItem",
                    &[("Name", "longswordTraining"), ("Amount", "1")],
                )),
            ),
        ]);
        // summaries are what the details pane / Copy all show
        assert_eq!(
            preset.attributes()[2].display_value(),
            "armor_cuman_combat_level_2 (CombatLevel=0.5)"
        );
        assert_eq!(
            preset.attributes()[3].display_value(),
            "longswordTraining (Amount=1)"
        );
        let pool = vec![
            preset,
            item(
                "InventoryPreset",
                "armor_cuman_combat_level_2",
                &[("Name", "armor_cuman_combat_level_2")],
            ),
            item(
                "ItemAlias",
                "longswordTraining",
                &[("Id", "longswordTraining")],
            ),
            item("InventoryPreset", "unrelated", &[("Name", "unrelated")]),
        ];
        let b = bundle(&pool[0], &pool);
        assert_eq!(b.len(), 3, "preset + referenced preset + preset item");
        let taken: HashSet<(&str, &str)> = pool
            .iter()
            .map(|i| (i.entry.class, i.id.as_str()))
            .collect();
        let cloned = clone_bundle(&b, &taken);
        let copy = cloned
            .iter()
            .find(|i| i.id == "clothes_cuman_combatLevel_tro_copy")
            .unwrap();
        assert_eq!(
            copy.attributes()[2].display_value(),
            "armor_cuman_combat_level_2_copy (CombatLevel=0.5)"
        );
        assert_eq!(
            copy.attributes()[3].display_value(),
            "longswordTraining_copy (Amount=1)"
        );
    }
    #[test]
    fn clone_same_id_in_two_classes_remaps_per_class() {
        // Perk "shared" and Buff "shared" are different rows:
        // each gets its own fresh id, typed references resolve
        // to their own class, unrelated text stays untouched.
        let pool = vec![
            item(
                "Perk",
                "shared",
                &[
                    ("perk_id", "shared"),
                    ("perk_name", "Shared"),
                    ("description", "mentions shared here"),
                ],
            ),
            item(
                "Buff",
                "shared",
                &[("buff_id", "shared"), ("buff_name", "shared")],
            ),
            item(
                "PerkBuff",
                "shared+shared",
                &[("perk_id", "shared"), ("buff_id", "shared")],
            ),
        ];
        let taken: HashSet<(&str, &str)> = pool
            .iter()
            .map(|i| (i.entry.class, i.id.as_str()))
            .collect();
        let cloned = clone_bundle(&pool, &taken);
        let perk = cloned.iter().find(|i| i.entry.class == "Perk").unwrap();
        let buff = cloned.iter().find(|i| i.entry.class == "Buff").unwrap();
        let link = cloned.iter().find(|i| i.entry.class == "PerkBuff").unwrap();
        assert_eq!(perk.id, "shared_copy");
        assert_eq!(buff.id, "shared_copy", "per-class: no cross-class bump");
        assert_eq!(link.attr_string("perk_id").as_deref(), Some("shared_copy"));
        assert_eq!(link.attr_string("buff_id").as_deref(), Some("shared_copy"));
        assert_eq!(
            perk.attr_string("description").as_deref(),
            Some("mentions shared here"),
            "unrelated text must not be rewritten"
        );
    }

    #[test]
    fn bundle_cap_reports_truncation() {
        // Chain of 60 perks each referencing the next: bundle
        // from the head caps at BUNDLE_CAP and says so; a
        // bundle that fits exactly is not truncated.
        let pool: Vec<ModItem> = (0..60)
            .map(|i| {
                let id = format!("p{i}");
                let next = format!("p{}", i + 1);
                item("Perk", &id, &[("perk_id", &id), ("parent_id", &next)])
            })
            .collect();
        let refs: Vec<&ModItem> = pool.iter().collect();
        let index = RelationIndex::build(refs.iter().copied());
        let bundle = index.bundle_positions(0);
        assert_eq!(bundle.positions.len(), BUNDLE_CAP);
        assert!(bundle.truncated);
        let tail = index.bundle_positions(59);
        assert_eq!(tail.positions.len(), BUNDLE_CAP);
        assert!(tail.truncated, "chain continues past the cap both ways");
        let small: Vec<ModItem> = pool[..3].to_vec();
        let refs: Vec<&ModItem> = small.iter().collect();
        let bundle = RelationIndex::build(refs.iter().copied()).bundle_positions(0);
        assert_eq!(bundle.positions.len(), 3);
        assert!(!bundle.truncated);
    }
}
