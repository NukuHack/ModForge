#![allow(clippy::unwrap_used, reason = "benchmark example, synthetic fixture")]
//! Synthetic merge scale benchmark: N mods (default 128, the
//! enabled-mod cap the merge page exists for) on disk under a
//! throwaway game folder, measured in the shapes the GUI runs:
//!
//! - metadata scan (what the mods scan holds),
//! - cold Analyze: full-load every selected mod, then plan
//!   (the worker job behind **Find conflicts**),
//! - warm Analyze: plan again on the full-loaded mods,
//! - Build: build with every conflict picked (the merge run).
//!
//! Each mod ships a Data pak (40 perk rows — 8 ids shared by
//! every mod with a differing name, so item-attribute
//! conflicts are real — 6 Lua, 6 materials, 4 icon DDS), a
//! localization pak (20 keys, 2 shared-differing), a config
//! (6 keys, 1 shared-differing) and loose files. That is a
//! small real mod, not a stress shape: the point is the
//! per-mod fixed costs (full load, inventory, icon top-up,
//! candidate walk) at 128 sources.
//!
//! Run: cargo run --release -p modforge-core --example merge_perf [mods]
use modforge_core::mod_merge::{Choice, LooseStrategy, MergeMeta};
use modforge_core::model::ModData;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

fn perk_xml(mod_index: usize) -> Vec<u8> {
    let mut xml = String::from("<database><perks version=\"1\">");
    for j in 0..32 {
        let _ = write!(
            xml,
            "<perk perk_id=\"perk_{mod_index}_{j}\" perk_name=\"Perk {mod_index} {j}\" buff_params=\"strength+5\" level=\"3\"/>"
        );
    }
    for j in 0..8 {
        let _ = write!(
            xml,
            "<perk perk_id=\"shared_{j}\" perk_name=\"Shared {j} by mod {mod_index}\" buff_params=\"strength+5\" level=\"3\"/>"
        );
    }
    xml.push_str("</perks></database>");
    xml.into_bytes()
}

fn loc_xml(mod_index: usize) -> Vec<u8> {
    let mut xml = String::from("<Table>");
    for j in 0..18 {
        let _ = write!(
            xml,
            "<Row><Cell>ui_mod{mod_index}_key{j}</Cell><Cell/><Cell>Text {mod_index} {j}</Cell></Row>"
        );
    }
    for j in 0..2 {
        let _ = write!(
            xml,
            "<Row><Cell>ui_shared_{j}</Cell><Cell/><Cell>Shared {j} by mod {mod_index}</Cell></Row>"
        );
    }
    xml.push_str("</Table>");
    xml.into_bytes()
}

fn generate(game: &std::path::Path, mods: usize) {
    for i in 0..mods {
        let id = format!("mod{i:03}");
        let folder = game.join(format!("Mods/{id}"));
        std::fs::create_dir_all(folder.join("Data/Scripts")).unwrap();
        std::fs::create_dir_all(folder.join("Localization")).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<mod><modid>{id}</modid><name>Mod {i}</name><version>1.0</version></mod>"),
        )
        .unwrap();
        let mut cfg = format!("shared_key = {i}\n");
        for j in 0..5 {
            let _ = writeln!(cfg, "key_{i}_{j} = {j}");
        }
        std::fs::write(folder.join("mod.cfg"), cfg).unwrap();
        let mut entries: Vec<(String, Vec<u8>)> =
            vec![(format!("Libs/Tables/rpg/perk__{id}.xml"), perk_xml(i))];
        for j in 0..6 {
            entries.push((
                format!("Scripts/Mods/{id}_part{j}.lua"),
                format!("-- {id} part {j}\nlocal x = {j}\n").into_bytes(),
            ));
            entries.push((
                format!("Objects/{id}/mat{j}.mtl"),
                format!("<Material Name=\"{id}_{j}\"/>").into_bytes(),
            ));
        }
        for j in 0..4 {
            entries.push((
                format!("Libs/UI/Textures/Icons/Perks/{id}_{j}.dds"),
                vec![(i % 251) as u8; 8192],
            ));
        }
        modforge_core::pak::write_pak(&folder.join(format!("Data/{id}.pak")), &entries).unwrap();
        modforge_core::pak::write_pak(
            &folder.join("Localization/English_xml.pak"),
            &[(format!("text__{id}.xml"), loc_xml(i))],
        )
        .unwrap();
        for j in 0..3 {
            std::fs::write(
                folder.join(format!("Data/Scripts/{id}_loose{j}.lua")),
                format!("-- loose {id} {j}\n"),
            )
            .unwrap();
        }
        std::fs::write(folder.join("readme.txt"), format!("{id}\n")).unwrap();
    }
}

fn report(label: &str, elapsed: Duration, detail: &str) {
    println!("{label}: {elapsed:?} ({detail})");
}

fn main() {
    let mods: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(128);
    let game = modforge_core::util::temp_dir("merge-perf");
    let t = Instant::now();
    generate(&game, mods);
    report(
        "generate fixture (excluded)",
        t.elapsed(),
        &format!("{mods} mods"),
    );
    let game_dir = game.to_string_lossy().into_owned();

    let t = Instant::now();
    let metadata: Vec<ModData> = (0..mods)
        .map(|i| modforge_core::services::load_mod_metadata(&game.join(format!("Mods/mod{i:03}"))))
        .collect();
    report(
        "metadata scan",
        t.elapsed(),
        &format!("{} mods", metadata.len()),
    );

    // Cold Analyze, the GUI worker's shape: clones of the
    // selected mods full-load, then the plan computes.
    let t = Instant::now();
    let mut loaded = metadata;
    for m in &mut loaded {
        m.ensure_content_loaded(modforge_core::services::IconLoading::All);
    }
    let full_load = t.elapsed();
    let refs: Vec<&ModData> = loaded.iter().collect();
    let t = Instant::now();
    let plan = modforge_core::mod_merge::plan_with(&refs, &game_dir, LooseStrategy::Manual);
    let cold_plan = t.elapsed();
    report(
        "cold analyze (full load + plan)",
        full_load + cold_plan,
        &format!(
            "full load {full_load:?}, plan {cold_plan:?}; {} conflicts, {} items, {} files, {} packed",
            plan.conflicts.len(),
            plan.stats.items,
            plan.stats.files,
            plan.stats.packed
        ),
    );

    for rep in 0..3 {
        let t = Instant::now();
        let plan = modforge_core::mod_merge::plan_with(&refs, &game_dir, LooseStrategy::Manual);
        report(
            &format!("warm analyze #{rep}"),
            t.elapsed(),
            &format!("{} conflicts", plan.conflicts.len()),
        );
    }

    // Build with every conflict picked to its last candidate
    // (the *whatever* winner), as a resolved merge page runs.
    let choices: HashMap<_, _> = plan
        .conflicts
        .iter()
        .filter_map(|conflict| {
            conflict
                .candidates
                .last()
                .map(|candidate| (conflict.key.clone(), Choice::Mod(candidate.mod_index)))
        })
        .collect();
    let meta = MergeMeta {
        id: "merged_all".into(),
        name: "Merged All".into(),
        description: String::new(),
        author: "bench".into(),
        version: "1.0".into(),
        created: "2026".into(),
    };
    for rep in 0..3 {
        let t = Instant::now();
        let out = modforge_core::mod_merge::build_with(
            &refs,
            &game_dir,
            &choices,
            LooseStrategy::Manual,
            &meta,
        )
        .unwrap();
        report(
            &format!("build #{rep}"),
            t.elapsed(),
            &format!(
                "{} items, {} copies, provenance {} bytes",
                out.data.items.len(),
                out.copies.len(),
                out.provenance.len()
            ),
        );
    }

    let _ = std::fs::remove_dir_all(&game);
}
