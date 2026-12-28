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

    // Texture back-links: one parallel extraction + index
    // build per data generation, then bucket lookups.
    let mut icon_items = items.clone();
    for (i, item) in icon_items.iter_mut().enumerate() {
        if let Some(attrs) = item.attributes_mut() {
            attrs.push(Attribute::string("icon_id", format!("icon_{}", i % 5000)));
        }
    }
    c.bench_function("texture_ref_extract_build_30k", |b| {
        b.iter(|| {
            let rows =
                modforge_core::texture_refs::extract_item_texture_refs(black_box(&icon_items))
                    .into_iter()
                    .map(|(index, _attr, key)| (key, index));
            modforge_core::texture_refs::TextureRefIndex::build(rows)
        });
    });
    let texture_index = modforge_core::texture_refs::TextureRefIndex::build(
        modforge_core::texture_refs::extract_item_texture_refs(&icon_items)
            .into_iter()
            .map(|(index, _attr, key)| (key, index)),
    );
    c.bench_function("texture_ref_lookup_cached", |b| {
        b.iter(|| texture_index.referrers(black_box("Libs/UI/Textures/Icons/icon_42.dds")));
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
    // Real pak path: deflated entries, filter before decompress,
    // fused decompress+parse in parallel. 200 entries x 500 rows.
    let pak_path = std::env::temp_dir().join("modforge-bench-tables.pak");
    let write_bench_pak = |pak_path: &std::path::Path| {
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for f in 0..200 {
            let mut doc = String::from("<database><perks>");
            for i in 0..500 {
                let _ = write!(
                    doc,
                    "<perk perk_id=\"f{f}p{i}\" perk_name=\"Perk {i}\" level=\"3\"/>"
                );
            }
            doc.push_str("</perks></database>");
            entries.push((format!("Libs/Tables/rpg/perk{f}.xml"), doc.into_bytes()));
        }
        // Filtered-out bulk, like a real pak's non-table entries.
        for f in 0..200 {
            entries.push((format!("Objects/blob{f}.bin"), vec![7u8; 8192]));
        }
        modforge_core::pak::write_pak(pak_path, &entries).unwrap();
    };
    write_bench_pak(&pak_path);
    c.bench_function("pak_map_parallel_200x500_rows", |b| {
        b.iter(|| {
            modforge_core::pak::map_entries_parallel(
                black_box(&pak_path),
                |n| modforge_core::util::ends_with_ignore_case(n, ".xml"),
                |name, data| {
                    let mut sink = Vec::new();
                    modforge_core::services::read_items_from_xml(data, name, &mut sink);
                    sink.len()
                },
            )
            .0
            .iter()
            .sum::<usize>()
        });
    });

    // Validate runs framework detection over every shipped
    // path (loose + pak central directory); most entries are
    // textures/scripts that must exit on the extension gate.
    let shipped: Vec<String> = (0..50_000)
        .map(|i| match i % 5 {
            0 => format!("Libs/UI/Textures/Icons/icon_{i}.dds"),
            1 => format!("Scripts/Mods/mod_{i}/main.lua"),
            2 => format!("Libs/Tables/rpg/table_{i}.xml"),
            3 => format!("Libs/Animations/human__mod_{i}.adb"),
            _ => format!("Sounds/voice_{i}.ogg"),
        })
        .collect();
    c.bench_function("detect_framework_50k_paths", |b| {
        b.iter(|| {
            shipped
                .iter()
                .filter(|p| modforge_core::validate::detect_framework_path(black_box(p)).is_some())
                .count()
        });
    });

    // Browser goto suffix scan over the file index.
    c.bench_function("path_suffix_scan_50k", |b| {
        b.iter(|| {
            shipped
                .iter()
                .filter(|p| {
                    modforge_core::util::ends_with_path_suffix_ignore_case(
                        black_box(p),
                        "tables/rpg/table_49997.xml",
                    )
                })
                .count()
        });
    });

    // Validate header-checks every shipped main .dds from a
    // 148-byte prefix; a valid header must stay alloc-free.
    let mut dds = vec![0u8; 148];
    dds[..4].copy_from_slice(b"DDS ");
    for (off, v) in [
        (4, 124u32),
        (8, 0x2_0000),
        (12, 512),
        (16, 512),
        (28, 10),
        (76, 32),
        (80, 4),
    ] {
        dds[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    dds[84..88].copy_from_slice(b"DXT5");
    c.bench_function("dds_header_check_50k", |b| {
        b.iter(|| {
            (0..50_000)
                .filter(|_| {
                    modforge_core::validate::dds_header_problems(
                        black_box(&dds),
                        black_box(1 << 20),
                    )
                    .is_some()
                })
                .count()
        });
    });

    // Split-DDS membership: clone_set over a same-source index
    // and extension classification at index time.
    c.bench_function("split_dds_membership_50k", |b| {
        b.iter(|| {
            shipped
                .iter()
                .filter(|p| {
                    modforge_core::files::split_dds_base_ref(black_box(p)).is_some_and(|base| {
                        base.eq_ignore_ascii_case("Libs/UI/Textures/Icons/icon_0.dds")
                    })
                })
                .count()
        });
    });

    // Lua unknown-receiver completion, one-letter prefix:
    // ranks most of the API table per keystroke.
    let lua_src = "function M.OnUse(entity)\n    entity:G";
    c.bench_function("lua_unknown_receiver_completion", |b| {
        b.iter(|| {
            modforge_core::lua::completions(black_box(lua_src), black_box(lua_src.len()))
                .map(|c| c.items.len())
        });
    });

    // Lua bare completion in a file defining thousands of
    // identifiers: the defined-identifier scan runs per
    // keystroke over the whole source.
    let mut lua_many = String::new();
    for i in 0..5_000 {
        let _ = writeln!(lua_many, "local ident_{i} = {i}");
    }
    lua_many.push_str("ident_49");
    c.bench_function("lua_bare_completion_5k_defined", |b| {
        b.iter(|| {
            modforge_core::lua::completions(black_box(&lua_many), black_box(lua_many.len()))
                .map(|c| c.items.len())
        });
    });

    // Pak scan over mostly-binary entries: filtered-out
    // entries must cost a central-directory name, not a
    // local-header seek per entry.
    let scan_pak = std::env::temp_dir().join("modforge-bench-scan.pak");
    let mut scan_entries: Vec<(String, Vec<u8>)> = (0..20_000)
        .map(|i| (format!("Objects/blob{i}.bin"), vec![7u8; 64]))
        .collect();
    for f in 0..100 {
        scan_entries.push((
            format!("Libs/Tables/rpg/table{f}.xml"),
            b"<database/>".to_vec(),
        ));
    }
    modforge_core::pak::write_pak(&scan_pak, &scan_entries).unwrap();
    c.bench_function("pak_scan_each_20k_binary", |b| {
        b.iter(|| {
            let mut seen = 0usize;
            modforge_core::pak::read_entries_each(
                black_box(&scan_pak),
                |n| modforge_core::util::ends_with_ignore_case(n, ".xml"),
                |_, data| {
                    if data.is_some() {
                        seen += 1;
                    }
                },
            )
            .unwrap();
            seen
        });
    });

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
