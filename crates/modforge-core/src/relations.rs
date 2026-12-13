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
    uuid::Uuid::parse_str(s).is_ok() && s.len() == 36
}

fn tokens(value: &str) -> Vec<&str> {
    value
        .split([',', ';', ' '])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect()
}

/// Does `attr` of `item` reference `target_id`?
fn references(item: &ModItem, target_id: &str) -> bool {
    // note: a PerkBuff's own id *is* its perk_id, so no self-id shortcut
    // id_key attributes count too: PerkBuff's id_key is perk_id, which is
    // exactly the reference to the Perk. Self-matches are filtered by the
    // caller's seen-set.
    item.attributes().iter().any(|a| {
        if !(REF_ATTRS.contains(&a.name) || is_uuid(target_id)) {
            return false;
        }
        // match on the typed value directly; serialize() would allocate
        // per attribute per candidate in the bundle scan
        match &a.value {
            AttrValue::Str(v) | AttrValue::Uuid(v) => tokens(v).contains(&target_id),
            _ => false,
        }
    })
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
#[must_use]
pub fn bundle_refs<'a>(start: &'a ModItem, pool: &[&'a ModItem]) -> Vec<&'a ModItem> {
    let mut out: Vec<&ModItem> = vec![start];
    let mut seen: HashSet<(&'static str, &str)> =
        HashSet::from([(start.entry.class, start.id.as_str())]);
    let mut frontier: Vec<&ModItem> = vec![start];
    while let Some(cur) = frontier.pop() {
        for cand in pool {
            let key = (cand.entry.class, cand.id.as_str());
            if seen.contains(&key) || out.len() >= 50 {
                continue;
            }
            if references(cur, &cand.id) || references(cand, &cur.id) {
                seen.insert(key);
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
        if remap.contains_key(&item.id) {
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
                let value = attr.serialize();
                // rewrite id references (exact token match)
                let mut changed = false;
                let rewritten: Vec<String> = tokens(&value)
                    .iter()
                    .map(|t| match remap.get(*t) {
                        Some(new) => {
                            changed = true;
                            (*new).clone()
                        }
                        None => (*t).to_owned(),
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
}
