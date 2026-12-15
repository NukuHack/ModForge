//! Related items: rows that reference each other by id, e.g.
//! `perk_buff(perk_id, buff_id)` links a `Perk` and a `Buff`.
//! Copying one row without its partners (or with colliding ids) is the
//! classic modding footgun, so ModForge treats the connected set as a
//! bundle that can be copied/duplicated together with fresh ids and all
//! internal references rewritten.

use crate::model::{AttrValue, ModItem};
use std::collections::{HashMap, HashSet};

/// Attribute names known to reference another row's id.
const REF_ATTRS: &[&str] = &[
    "perk_id",
    "first_perk_id",
    "second_perk_id",
    "buff_id",
    "item_id",
    "parent_id",
    "owner_id",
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
        let known = REF_ATTRS.contains(&a.name) || a.name.to_lowercase().contains("preset");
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
    out
}

fn collect_node_refs<'a>(node: &'a crate::xml::XmlNode, out: &mut Vec<&'a str>) {
    for (name, value) in &node.attrs {
        if (matches!(name.as_str(), "Name" | "Id" | "id")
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

fn rewrite_node_refs(node: &mut crate::xml::XmlNode, remap: &HashMap<String, String>) {
    for (_, value) in &mut node.attrs {
        if let Some(new) = remap.get(value.trim()) {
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

/// The connected bundle around `start` within `pool` (which should
/// include `start`): everything reachable by following id references in
/// either direction, so starting from a Perk also pulls in its
/// PerkBuff and Buff. Capped to avoid pathological graphs.
#[must_use]
pub fn bundle(start: &ModItem, pool: &[ModItem]) -> Vec<ModItem> {
    let refs: Vec<&ModItem> = pool.iter().collect();
    bundle_refs(start, &refs).into_iter().cloned().collect()
}

/// Prebuilt relation index over a pool of items (positions into the
/// caller's pool). Building it scans every attribute of every row —
/// at base-game scale (~100k rows) that is the quarter-second hitch
/// when opening an item — so the GUI builds it once per data
/// generation and reuses it for every selection.
#[derive(Debug, Default)]
pub struct RelationIndex {
    by_id: HashMap<String, Vec<usize>>,
    referrers: HashMap<String, Vec<usize>>,
    refs: Vec<Vec<String>>,
    position: HashMap<(&'static str, String), usize>,
}

impl RelationIndex {
    #[must_use]
    pub fn build<'a>(pool: impl IntoIterator<Item = &'a ModItem>) -> RelationIndex {
        let mut index = RelationIndex::default();
        for (pos, item) in pool.into_iter().enumerate() {
            index.by_id.entry(item.id.clone()).or_default().push(pos);
            index
                .position
                .entry((item.entry.class, item.id.clone()))
                .or_insert(pos);
            // A row's own single id attribute is not a reference to
            // itself; composite-key parts are references to other rows.
            let refs: Vec<String> = referenced_ids(item)
                .into_iter()
                .filter(|id| item.entry.id_key.contains('+') || *id != item.id)
                .map(str::to_owned)
                .collect();
            for target in &refs {
                index.referrers.entry(target.clone()).or_default().push(pos);
            }
            index.refs.push(refs);
        }
        index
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
                        let mut index = RelationIndex::default();
                        for (off, item) in chunk.iter().enumerate() {
                            // Offset by the full chunk size: the last
                            // chunk is short, and its own length would
                            // shift every position in it.
                            let pos = ci * chunk_size + off;
                            index.by_id.entry(item.id.clone()).or_default().push(pos);
                            index
                                .position
                                .entry((item.entry.class, item.id.clone()))
                                .or_insert(pos);
                            let refs: Vec<String> = referenced_ids(item)
                                .into_iter()
                                .filter(|id| item.entry.id_key.contains('+') || *id != item.id)
                                .map(str::to_owned)
                                .collect();
                            for target in &refs {
                                index.referrers.entry(target.clone()).or_default().push(pos);
                            }
                            index.refs.push(refs);
                        }
                        index
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let mut out = RelationIndex::default();
        #[allow(
            clippy::iter_over_hash_type,
            reason = "merge order across keys does not matter; per-key order is chunk order"
        )]
        for part in parts {
            for (id, positions) in part.by_id {
                out.by_id.entry(id).or_default().extend(positions);
            }
            for (id, positions) in part.referrers {
                out.referrers.entry(id).or_default().extend(positions);
            }
            for (key, pos) in part.position {
                out.position.entry(key).or_insert(pos);
            }
            out.refs.extend(part.refs);
        }
        out
    }

    /// Pool position of a row, if present.
    #[must_use]
    pub fn position_of(&self, class: &str, id: &str) -> Option<usize> {
        self.position.get(&(class, id.to_owned())).copied()
    }

    /// Positions of rows whose id is exactly `id` (clickable
    /// attribute values resolve through this).
    #[must_use]
    pub fn positions_with_id(&self, id: &str) -> &[usize] {
        self.by_id.get(id).map_or(&[], Vec::as_slice)
    }

    fn neighbours(&self, pos: usize, id: &str) -> impl Iterator<Item = usize> + '_ {
        let forward = self
            .refs
            .get(pos)
            .into_iter()
            .flatten()
            .flat_map(|target| self.by_id.get(target).into_iter().flatten().copied());
        let backward = self.referrers.get(id).into_iter().flatten().copied();
        forward.chain(backward)
    }

    /// One layer around `start`: itself plus rows it directly
    /// references and rows directly referencing it.
    #[must_use]
    pub fn direct_positions(&self, start: usize, start_id: &str) -> Vec<usize> {
        let mut out = vec![start];
        let mut seen = HashSet::from([start]);
        for pos in self.neighbours(start, start_id) {
            if seen.insert(pos) {
                out.push(pos);
            }
        }
        out
    }

    /// Whole connected bundle around `start` (BFS both directions,
    /// capped to avoid pathological graphs).
    #[must_use]
    pub fn bundle_positions(
        &self,
        start: usize,
        start_id: &str,
        id_of: impl Fn(usize) -> String,
    ) -> Vec<usize> {
        let mut out = vec![start];
        let mut seen = HashSet::from([start]);
        let mut frontier = vec![(start, start_id.to_owned())];
        while let Some((pos, id)) = frontier.pop() {
            if out.len() >= 50 {
                break;
            }
            for cand in self.neighbours(pos, &id) {
                if seen.insert(cand) {
                    out.push(cand);
                    frontier.push((cand, id_of(cand)));
                    if out.len() >= 50 {
                        break;
                    }
                }
            }
        }
        out
    }
}

/// Borrowed bundle: no item clones. Builds a throwaway index; the
/// GUI caches [`RelationIndex`] instead.
#[must_use]
pub fn bundle_refs<'a>(start: &'a ModItem, pool: &[&'a ModItem]) -> Vec<&'a ModItem> {
    let index = RelationIndex::build(pool.iter().copied());
    let Some(start_pos) = index.position_of(start.entry.class, &start.id) else {
        return vec![start];
    };
    index
        .bundle_positions(start_pos, &start.id, |pos| pool[pos].id.clone())
        .into_iter()
        .map(|pos| pool[pos])
        .collect()
}

/// Clone a bundle with fresh ids that collide with nothing in `taken`:
/// UUID ids get new UUIDs, other ids get a `_copy` suffix. Every
/// attribute value referencing an old id is rewritten, as are
/// `perk_name`/`buff_name`-style name attributes (suffixed `_copy`).
#[must_use]
pub fn clone_bundle(items: &[ModItem], taken: &HashSet<String>) -> Vec<ModItem> {
    let mut used: HashSet<String> = taken.clone();
    let mut remap: HashMap<String, String> = HashMap::new();
    for item in items {
        // Composite-key join rows have no id of their own: their
        // identity is the referenced ids, rewritten below.
        if remap.contains_key(&item.id) || item.entry.id_key.contains('+') {
            continue;
        }
        let new_id = if is_uuid(&item.id) {
            loop {
                let candidate = uuid::Uuid::new_v4().to_string();
                if !used.contains(&candidate) {
                    break candidate;
                }
            }
        } else {
            let mut candidate = format!("{}_copy", item.id);
            let mut n = 2;
            while used.contains(&candidate) {
                candidate = format!("{}_copy{n}", item.id);
                n += 1;
            }
            candidate
        };
        used.insert(new_id.clone());
        remap.insert(item.id.clone(), new_id);
    }

    items
        .iter()
        .map(|item| {
            let mut copy = item.clone();
            if let Some(new_id) = remap.get(&item.id) {
                copy.id.clone_from(new_id);
            }
            for attr in copy.attributes_mut().into_iter().flatten() {
                if let AttrValue::XmlNode(node) = &mut attr.value {
                    rewrite_node_refs(node, &remap);
                    continue;
                }
                let value = attr.serialize();
                // rewrite id references (exact token match)
                let mut changed = false;
                let rewritten: Vec<String> = tokens(&value)
                    .map(|t| match remap.get(t) {
                        Some(new) => {
                            changed = true;
                            (*new).clone()
                        }
                        None => t.to_owned(),
                    })
                    .collect();
                if changed {
                    let sep = if value.contains(',') { "," } else { " " };
                    attr.value = AttrValue::Str(rewritten.join(sep));
                    continue;
                }
                // human name attributes get a _copy suffix so the clone
                // is distinguishable (and name-keyed lookups stay unique)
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
                            .map_or_else(String::new, |a| a.serialize())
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
        let taken: HashSet<String> = pool.iter().map(|i| i.id.clone()).collect();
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
        let taken: HashSet<String> = pool.iter().map(|i| i.id.clone()).collect();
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
}
