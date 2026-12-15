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
        let known = REF_ATTRS.contains(&a.name);
        match &a.value {
            // unknown attributes only matter if they can hold a UUID token
            AttrValue::Str(v) | AttrValue::Uuid(v) if known || v.len() >= 36 => {
                out.extend(tokens(v).filter(|t| known || is_uuid(t)));
            }
            AttrValue::XmlNode(node) => collect_node_refs(node, &mut out),
            _ => {}
        }
    }
    out
}

fn collect_node_refs<'a>(node: &'a crate::xml::XmlNode, out: &mut Vec<&'a str>) {
    for (name, value) in &node.attrs {
        if matches!(name.as_str(), "Name" | "Id" | "id") && !value.trim().is_empty() {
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

/// Borrowed bundle: no item clones, for per-frame GUI use.
///
/// One pass builds id -> items and referenced-id -> referrers indexes,
/// then BFS over the bundle only. The naive version rescanned the whole
/// pool (base game = tens of thousands of rows) for every frontier item
/// and re-parsed UUIDs per attribute — that ran every GUI frame.
#[must_use]
pub fn bundle_refs<'a>(start: &'a ModItem, pool: &[&'a ModItem]) -> Vec<&'a ModItem> {
    let mut by_id: HashMap<&str, Vec<&ModItem>> = HashMap::new();
    let mut referrers: HashMap<&str, Vec<&ModItem>> = HashMap::new();
    for item in pool {
        by_id.entry(item.id.as_str()).or_default().push(item);
        for target in referenced_ids(item) {
            referrers.entry(target).or_default().push(item);
        }
    }
    let mut out: Vec<&ModItem> = vec![start];
    let mut seen: HashSet<(&'static str, &str)> =
        HashSet::from([(start.entry.class, start.id.as_str())]);
    let mut frontier: Vec<&ModItem> = vec![start];
    while let Some(cur) = frontier.pop() {
        if out.len() >= 50 {
            break;
        }
        // forward: rows cur references; backward: rows referencing cur
        let forward = referenced_ids(cur)
            .into_iter()
            .flat_map(|id| by_id.get(id).into_iter().flatten());
        let backward = referrers.get(cur.id.as_str()).into_iter().flatten();
        for cand in forward.chain(backward) {
            if out.len() >= 50 {
                break;
            }
            if seen.insert((cand.entry.class, cand.id.as_str())) {
                out.push(cand);
                frontier.push(cand);
            }
        }
    }
    out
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
            item("PerkBuff", PERK, &[("perk_id", PERK), ("buff_id", BUFF)]),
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
