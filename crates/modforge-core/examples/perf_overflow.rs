#![allow(clippy::unwrap_used, reason = "benchmark example, known inputs")]
//! Tier-6 optimize-overflow measurements (2026-12-30): one
//! synthetic shape per roadmap candidate, timed through the
//! public API so before/after numbers come from the same run
//! shape. Run: cargo run --release -p modforge-core --example perf_overflow
use std::fmt::Write as _;
use std::hint::black_box;
use std::time::Instant;

fn bench<T>(label: &str, runs: usize, mut f: impl FnMut() -> T) {
    // One warmup, then best-of-`runs` (sandbox noise is one-sided).
    black_box(f());
    let mut best = std::time::Duration::MAX;
    for _ in 0..runs {
        let t = Instant::now();
        black_box(f());
        best = best.min(t.elapsed());
    }
    println!("{label}: {best:?} (best of {runs})");
}

fn pseudo_random(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

fn main() {
    let dir = std::env::temp_dir().join("modforge-perf-overflow");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // canonical_inner_path over a pak-index-sized path set.
    let paths: Vec<String> = (0..50_000)
        .map(|i| match i % 5 {
            0 => format!("libs/ui/textures/icons/icon_{i}.dds"),
            1 => format!("LIBS/TABLES/rpg/table_{i}.xml"),
            2 => format!("scripts/mods/mod_{i}/main.lua"),
            3 => format!("localization/english_xml/dialog/line_{i}.ogg"),
            _ => format!("Objects/characters/hero_{i}/mesh.cgf"),
        })
        .collect();
    bench("canonical_inner_path 50k", 10, || {
        paths
            .iter()
            .map(|p| modforge_core::paths::canonical_inner_path(p).len())
            .sum::<usize>()
    });

    // safe_join (archive Guard's per-entry path check).
    bench("safe_join 50k", 10, || {
        paths
            .iter()
            .filter(|p| modforge_core::pak::safe_join(&dir, p).is_some())
            .count()
    });

    // plan_merge: two 200-entry paks, 256 KiB incompressible
    // entries (50 MiB per pak held whole by the old read).
    let mut pak_paths = Vec::new();
    for side in 0..2u64 {
        let entries: Vec<(String, Vec<u8>)> = (0..200u64)
            .map(|i| {
                (
                    format!("Objects/blob{i}.bin"),
                    pseudo_random(side * 1000 + i + 1, 256 * 1024),
                )
            })
            .collect();
        let path = dir.join(format!("plan{side}.pak"));
        modforge_core::pak::write_pak(&path, &entries).unwrap();
        pak_paths.push(path);
    }
    bench("plan_merge 2x200x256KiB", 5, || {
        let plan = modforge_core::pak::plan_merge(&pak_paths).unwrap();
        plan.entries.len() + plan.conflicts().len()
    });

    // pack_folder: 200 stored-media files, 256 KiB each.
    let src = dir.join("pack-src");
    std::fs::create_dir_all(src.join("Sounds")).unwrap();
    for i in 0..200u64 {
        std::fs::write(
            src.join(format!("Sounds/voice_{i}.ogg")),
            pseudo_random(i + 7, 256 * 1024),
        )
        .unwrap();
    }
    let dest = dir.join("packed.pak");
    bench("pack_folder 200x256KiB stored", 5, || {
        modforge_core::pak::pack_folder(&src, &dest, |_| true).unwrap();
        std::fs::metadata(&dest).unwrap().len()
    });

    // write_pak: 20k small stored entries (write_order +
    // verify dominate once deflate is out of the way).
    let small: Vec<(String, Vec<u8>)> = (0..20_000)
        .map(|i| (format!("Sounds/v{i}.ogg"), vec![7u8; 64]))
        .collect();
    let dest2 = dir.join("small.pak");
    bench("write_pak 20k stored small", 5, || {
        modforge_core::pak::write_pak(&dest2, &small).unwrap();
        std::fs::metadata(&dest2).unwrap().len()
    });

    // manifest_unknowns_equal on differing trees (dirty form).
    let mut manifest_a = String::from("<kcd_mod><info><name>x</name></info>");
    let mut manifest_b = String::from("<kcd_mod><info><name>y</name></info>");
    for i in 0..50 {
        let _ = write!(manifest_a, "<unknown{i} a=\"{i}\">text {i}</unknown{i}>");
        let _ = write!(manifest_b, "<unknown{i} a=\"{i}\">text {i}</unknown{i}>");
    }
    manifest_b.push_str("<extra/>");
    manifest_a.push_str("</kcd_mod>");
    manifest_b.push_str("</kcd_mod>");
    let tree_a = modforge_core::xml::parse_str(&manifest_a).unwrap();
    let tree_b = modforge_core::xml::parse_str(&manifest_b).unwrap();
    bench("manifest_unknowns_equal 50 unknowns differ", 20, || {
        (0..10_000)
            .filter(|_| {
                modforge_core::services::manifest_unknowns_equal(Some(&tree_a), Some(&tree_b))
            })
            .count()
    });

    // Lua completions: 5k defined identifiers, narrow prefix;
    // and 5k members on one receiver.
    let mut lua_many = String::new();
    for i in 0..5_000 {
        let _ = writeln!(lua_many, "local ident_{i} = {i}");
    }
    lua_many.push_str("ident_49");
    bench("lua bare completion 5k defined x100", 5, || {
        (0..100)
            .map(|_| {
                modforge_core::lua::completions(&lua_many, lua_many.len())
                    .map_or(0, |c| c.items.len())
            })
            .sum::<usize>()
    });
    let mut lua_members = String::from("local t = {}\n");
    for i in 0..5_000 {
        let _ = writeln!(lua_members, "t.member_{i} = {i}");
    }
    lua_members.push_str("t.member_49");
    bench("lua member completion 5k defined x100", 5, || {
        (0..100)
            .map(|_| {
                modforge_core::lua::completions(&lua_members, lua_members.len())
                    .map_or(0, |c| c.items.len())
            })
            .sum::<usize>()
    });

    // Typed detailed parse (parse + lossy-shape scan) on a
    // fragment-heavy .adb, plus the two passes separately.
    let mut adb = String::from("<AnimDB><FragmentList><group>");
    for i in 0..5_000 {
        let _ = write!(
            adb,
            "<Fragment GUID=\"g{i}\"><AnimLayer><Animation name=\"anim_{i}\"/></AnimLayer></Fragment>"
        );
    }
    adb.push_str("</group></FragmentList></AnimDB>");
    bench("adb parse_str_detailed 5k fragments x50", 5, || {
        (0..50)
            .map(|_| {
                modforge_core::adb::AnimDb::parse_str_detailed(&adb)
                    .map_or(0, |(db, w)| db.fragment_count() + w.len())
            })
            .sum::<usize>()
    });
    bench("adb parse (typed, from_root clone) x50", 5, || {
        (0..50)
            .map(|_| {
                modforge_core::adb::AnimDb::parse(adb.as_bytes())
                    .map_or(0, |db| db.fragment_count())
            })
            .sum::<usize>()
    });
    bench("xml parse_str adb doc x50", 5, || {
        (0..50)
            .map(|_| modforge_core::xml::parse_str(&adb).map_or(0, |root| root.children.len()))
            .sum::<usize>()
    });
    bench("xml lossy_shapes adb doc x50", 5, || {
        (0..50)
            .map(|_| modforge_core::xml::lossy_shapes(adb.as_bytes()).len())
            .sum::<usize>()
    });

    // Material + STORM typed parse (from_root clone share).
    let mut mtl = String::from("<Material Name=\"root\"><SubMaterials>");
    for i in 0..1_000 {
        let _ = write!(
            mtl,
            "<Material Name=\"sub{i}\"><Textures><Texture Map=\"Diffuse\" File=\"tex_{i}.dds\"/></Textures></Material>"
        );
    }
    mtl.push_str("</SubMaterials></Material>");
    bench("material parse 1k subs x50", 5, || {
        (0..50)
            .map(|_| {
                modforge_core::material::MaterialFile::parse(mtl.as_bytes())
                    .map_or(0, |f| f.material_count())
            })
            .sum::<usize>()
    });
    let mut storm = String::from("<storm category=\"x\"><rules>");
    for i in 0..5_000 {
        let _ = write!(
            storm,
            "<rule name=\"r{i}\"><selector type=\"s{i}\"/><operation type=\"o{i}\"/></rule>"
        );
    }
    storm.push_str("</rules></storm>");
    bench("storm parse 5k rules x50", 5, || {
        (0..50)
            .map(|_| {
                modforge_core::storm::Storm::parse_bytes(storm.as_bytes())
                    .rules
                    .len()
            })
            .sum::<usize>()
    });

    // Scan count: one pak, 10k-row table + typed documents.
    let mut table = String::from("<database><perks>");
    for i in 0..10_000 {
        let _ = write!(
            table,
            "<perk perk_id=\"p{i}\" perk_name=\"Perk {i}\" level=\"3\"/>"
        );
    }
    table.push_str("</perks></database>");
    let mut prefab = String::from("<Prefab Id=\"x\"><Objects>");
    for i in 0..5_000 {
        let _ = write!(prefab, "<Object Name=\"o{i}\" Pos=\"1,2,3\"/>");
    }
    prefab.push_str("</Objects></Prefab>");
    let scan_dir = dir.join("scan");
    std::fs::create_dir_all(&scan_dir).unwrap();
    modforge_core::pak::write_pak(
        &scan_dir.join("scan.pak"),
        &[
            ("Libs/Tables/rpg/perk.xml".to_owned(), table.into_bytes()),
            ("Objects/prefab.xml".to_owned(), prefab.into_bytes()),
            ("Animations/human.adb".to_owned(), adb.clone().into_bytes()),
            ("Objects/hero.mtl".to_owned(), mtl.into_bytes()),
        ],
    )
    .unwrap();
    bench("scan_all_paks table+prefab+adb+mtl x20", 5, || {
        (0..20)
            .map(|_| modforge_core::services::scan_all_paks(&scan_dir, &mut |_| {}).items)
            .sum::<usize>()
    });

    // Tex assemble: 16 MiB split set from in-memory parts.
    let mut main = vec![0u8; 128 + 1024];
    main[..4].copy_from_slice(b"DDS ");
    main[4..8].copy_from_slice(&124u32.to_le_bytes());
    main[8..12].copy_from_slice(&0x2_0000u32.to_le_bytes());
    main[12..16].copy_from_slice(&2048u32.to_le_bytes());
    main[16..20].copy_from_slice(&2048u32.to_le_bytes());
    main[28..32].copy_from_slice(&12u32.to_le_bytes());
    main[76..80].copy_from_slice(&32u32.to_le_bytes());
    main[80..84].copy_from_slice(&4u32.to_le_bytes());
    main[84..88].copy_from_slice(b"DXT5");
    let chunks: Vec<Vec<u8>> = (0..4)
        .map(|i| pseudo_random(i + 3, 4 * 1024 * 1024))
        .collect();
    bench("tex assemble_parts 16MiB x20", 5, || {
        (0..20)
            .map(|_| {
                modforge_core::tex::kcd::assemble_parts(main.clone(), false, &chunks)
                    .map_or(0, |dds| dds.data.len())
            })
            .sum::<usize>()
    });

    // Merge effective-choices clone at conflict scale.
    let choices: std::collections::HashMap<
        modforge_core::mod_merge::ConflictKey,
        modforge_core::mod_merge::Choice,
    > = (0..10_000)
        .map(|i| {
            (
                modforge_core::mod_merge::ConflictKey::File(format!(
                    "data/libs/tables/rpg/table_{i}.xml"
                )),
                modforge_core::mod_merge::Choice::Mod(1),
            )
        })
        .collect();
    bench("effective choices clone 10k x100", 5, || {
        (0..100).map(|_| choices.clone().len()).sum::<usize>()
    });

    let _ = std::fs::remove_dir_all(&dir);
}
