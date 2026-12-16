//! Criterion baseline for the base-game-scale hot paths.
//! Run: cargo bench -p modforge-core --bench hot_paths
//! (examples/perf.rs stays as the quick one-shot version.)
#![allow(clippy::unwrap_used, reason = "benchmark, known classes")]

use criterion::{criterion_group, criterion_main, Criterion};
use modforge_core::model::{Attribute, ItemEntry, ModData, ModItem};
use std::fmt::Write as _;
use std::hint::black_box;

fn synthetic_items() -> Vec<ModItem> {
    let perk = ItemEntry::by_class("Perk").unwrap();
    let buff = ItemEntry::by_class("Buff").unwrap();
    let link = ItemEntry::by_class("PerkBuff").unwrap_or(perk);
    let mut items = Vec::new();
    for i in 0..30_000 {
        let mut item = ModItem::new(
            perk,
            format!("perk_{i:05}"),
            "Tables.pak:Libs/Tables/rpg/perk.xml",
        );
        if let Some(attrs) = item.attributes_mut() {
            attrs.push(Attribute::string("perk_name", format!("Perk Number {i}")));
            attrs.push(Attribute::string("buff_params", "strength+5,agility*1.5"));
        }
        items.push(item);
    }
    for i in 0..100 {
        let mut b = ModItem::new(
            buff,
            format!("buff_{i}"),
            "Tables.pak:Libs/Tables/rpg/buff.xml",
        );
        if let Some(attrs) = b.attributes_mut() {
            attrs.push(Attribute::string("buff_name", format!("Buff {i}")));
        }
        items.push(b);
        let mut l = ModItem::new(
            link,
            format!("perk_{i:05}"),
            "Tables.pak:Libs/Tables/rpg/perk_buff.xml",
        );
        if let Some(attrs) = l.attributes_mut() {
            attrs.push(Attribute::string("perk_id", format!("perk_{i:05}")));
            attrs.push(Attribute::string("buff_id", format!("buff_{i}")));
        }
        items.push(l);
    }
    items
}

fn benches(c: &mut Criterion) {
    let items = synthetic_items();
    let needle = "number 299";
    c.bench_function("filter_30k", |b| {
        b.iter(|| {
            items
                .iter()
                .filter(|i| {
                    modforge_core::util::contains_ignore_case(&i.id, needle)
                        || modforge_core::util::contains_ignore_case(i.display_label_ref(), needle)
                })
                .count()
        });
    });

    // Lang page search: old rebuilt+cloned every row and
    // lowercased key+value per keystroke; new filters indices
    // over cached base rows with alloc-free matching.
    let lang_rows: Vec<(String, String)> = (0..30_000)
        .map(|i| {
            (
                format!("perk_name_{i:05}"),
                format!("Perk Number {i} description text"),
            )
        })
        .collect();
    c.bench_function("lang_filter_old_rebuild_30k", |b| {
        b.iter(|| {
            let needle = "number 299".to_lowercase();
            lang_rows
                .iter()
                .filter(|(k, v)| {
                    k.to_lowercase().contains(&needle) || v.to_lowercase().contains(&needle)
                })
                .cloned()
                .collect::<Vec<_>>()
        });
    });
    c.bench_function("lang_filter_new_indices_30k", |b| {
        b.iter(|| {
            lang_rows
                .iter()
                .enumerate()
                .filter(|(_, (k, v))| {
                    modforge_core::util::contains_ignore_case(k, "number 299")
                        || modforge_core::util::contains_ignore_case(v, "number 299")
                })
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        });
    });

    let pool: Vec<&ModItem> = items.iter().collect();
    c.bench_function("relation_index_build_30k", |b| {
        b.iter(|| modforge_core::relations::RelationIndex::build_parallel(black_box(&pool)));
    });
    let index = modforge_core::relations::RelationIndex::build_parallel(&pool);
    c.bench_function("bundle_positions_cached", |b| {
        b.iter(|| index.bundle_positions(black_box(42)));
    });

    c.bench_function("add_items_5k_into_5k", |b| {
        b.iter_batched(
            || {
                let mut m = ModData::default();
                m.add_items(items.iter().take(5_000).cloned());
                m
            },
            |mut m| {
                m.add_items(items.iter().skip(5_000).take(5_000).cloned());
                m
            },
            criterion::BatchSize::SmallInput,
        );
    });

    let mut xml = String::from("<database><perks version=\"1\">");
    for i in 0..10_000 {
        let _ = write!(
            xml,
            "<perk perk_id=\"p{i}\" perk_name=\"Perk {i}\" buff_params=\"strength+5\" level=\"3\"/>"
        );
    }
    xml.push_str("</perks></database>");
    c.bench_function("parse_table_10k_rows", |b| {
        b.iter(|| {
            let mut sink = Vec::new();
            modforge_core::services::read_items_from_xml(
                black_box(xml.as_bytes()),
                "Tables.pak:Libs/Tables/rpg/perk.xml",
                &mut sink,
            );
            sink
        });
    });
}

criterion_group!(hot_paths, benches);
criterion_main!(hot_paths);
