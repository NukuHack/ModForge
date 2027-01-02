//! Trivia tree vs canonical serializer bench (round-trip
//! stage 2): synthetic large table document, best-of
//! rounds. Run:
//! `cargo run --release -p modforge-core --example trivia_perf`

use modforge_core::adb::AnimDb;
use modforge_core::files::GenericXml;
use modforge_core::xml::trivia::TriviaDoc;
use std::fmt::Write as _;
use std::time::Instant;

fn bench(label: &str, iters: usize, mut run: impl FnMut() -> usize) {
    let mut best = f64::MAX;
    let mut sink = 0usize;
    for _round in 0..5 {
        let start = Instant::now();
        for _ in 0..iters {
            sink = sink.wrapping_add(run());
        }
        best = best.min(start.elapsed().as_secs_f64() * 1000.0 / iters as f64);
    }
    println!("{label:<52} {best:>9.3} ms/iter  (sink {sink})");
}

fn main() {
    let rows = 20_000usize;
    let mut source =
        String::from("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<database>\n\t<perks>\n");
    for row in 0..rows {
        if row % 10 == 0 {
            let _ = writeln!(source, "\t\t<!-- group {} -->", row / 10);
        }
        let _ = writeln!(
            source,
            "\t\t<perk perk_id=\"perk_{row}\" price=\"{}\" weight='1.5'>text {row}<unknown a=\"&amp;\"/></perk>",
            row % 97
        );
    }
    source.push_str("\t</perks>\n</database>\n");
    println!("synthetic doc: {rows} rows, {} bytes", source.len());

    bench("old parse (semantic + clean)", 20, || {
        let root = modforge_core::xml::parse_str(&source).expect("parse");
        modforge_core::xml::clean_node(&root).descendant_count()
    });
    bench("trivia parse_bytes + render_bytes", 20, || {
        let doc = TriviaDoc::parse_bytes(source.as_bytes()).expect("parse");
        doc.render_bytes().len()
    });
    bench("GenericXml::parse (semantic + trivia + check)", 20, || {
        GenericXml::parse(source.as_bytes())
            .expect("parse")
            .root
            .descendant_count()
    });

    let unedited = GenericXml::parse(source.as_bytes()).expect("parse");
    assert!(unedited.preserves_trivia());
    let mut edited = unedited.clone();
    edited.root.children[0].children[10_000].set_attr("price", "42");
    bench("unedited serialize (trivia render)", 50, || {
        unedited.serialize().len()
    });
    bench("edited serialize (trivia, cache hit)", 50, || {
        edited.serialize().len()
    });

    let trivia = TriviaDoc::parse_bytes(source.as_bytes()).expect("parse");
    bench("trivia clone alone", 50, || trivia.clone().render().len());
    let baseline = trivia.root().expect("root").to_xml_node();
    let mut current = baseline.clone();
    current.children[0].children[10_000].set_attr("price", "42");
    bench("sync_from_projection on pre-cloned doc", 50, || {
        let mut doc = trivia.clone();
        doc.sync_from_projection(&baseline, &current);
        doc.render().len()
    });

    bench("baseline == current deep-eq walk", 50, || {
        usize::from(std::hint::black_box(&baseline) == std::hint::black_box(&current))
    });
    bench("children prefix/suffix trim compares", 50, || {
        let base = std::hint::black_box(&baseline.children[0].children);
        let cur = std::hint::black_box(&current.children[0].children);
        let mut prefix = 0usize;
        while prefix < base.len() && base[prefix] == cur[prefix] {
            prefix += 1;
        }
        prefix
    });

    // Same document through the fallback path (invalid
    // comment refuses trivia): canonical reserialize.
    let fallback_source = source.replacen("<!-- group 0 -->", "<!-- group -- 0 -->", 1);
    let mut fallback = GenericXml::parse(fallback_source.as_bytes()).expect("parse");
    assert!(!fallback.preserves_trivia());
    fallback.root.children[0].children[10_000].set_attr("price", "42");
    bench("edited serialize (canonical fallback)", 50, || {
        fallback.serialize().len()
    });

    // Large .adb (stage 3): load + save, trivia vs the
    // canonical path a root-built model takes. Edited
    // serialize is measured cold-ish per iteration by
    // toggling one attribute so the render cache misses;
    // the steady-state dirty-check cost is the cache hit.
    let groups = 2_000usize;
    let mut adb_source =
        String::from("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<AnimDB FragDef=\"f\" TagDef=\"t\">\n\t<FragmentList>\n");
    for group in 0..groups {
        let _ = writeln!(adb_source, "\t\t<!-- group {group} -->");
        let _ = writeln!(adb_source, "\t\t<Group{group}>");
        for frag in 0..3 {
            let _ = writeln!(
                adb_source,
                "\t\t\t<Fragment GUID=\"g{group}-{frag}\" BlendOutDuration=\"0.2\" Tags=\"a+b\"><AnimLayer><Blend ExitTime=\"0\" StartTime=\"0\" Duration=\"0.35\" /><Animation name=\"anim_{group}_{frag}\" flags=\"Loop\" /></AnimLayer></Fragment>"
            );
        }
        adb_source.push_str("\t\t</Group");
        let _ = writeln!(adb_source, "{group}>");
    }
    adb_source.push_str("\t</FragmentList>\n</AnimDB>\n");
    println!(
        "synthetic .adb: {groups} groups, {} bytes",
        adb_source.len()
    );
    bench(".adb parse (semantic + trivia + gate)", 20, || {
        AnimDb::parse(adb_source.as_bytes())
            .expect("parse")
            .fragment_count()
    });
    let adb = AnimDb::parse(adb_source.as_bytes()).expect("parse");
    assert!(adb.preserves_trivia());
    bench(".adb unedited serialize (trivia render)", 50, || {
        adb.serialize().len()
    });
    let mut adb_edited = adb;
    let mut toggle = false;
    bench(
        ".adb edited serialize (sync + verify, cache miss)",
        20,
        || {
            toggle = !toggle;
            adb_edited.frag_def = Some(if toggle { "x" } else { "y" }.to_owned());
            adb_edited.serialize().len()
        },
    );
    bench(".adb edited serialize (cache hit)", 50, || {
        adb_edited.serialize().len()
    });
    // Canonical comparison: same model without backing.
    let root = modforge_core::xml::parse_str(&adb_source).expect("parse");
    let mut canonical = AnimDb::from_root_owned(root).expect("typed");
    assert!(!canonical.preserves_trivia());
    bench(".adb canonical serialize (no backing)", 50, || {
        canonical.serialize().len()
    });
    canonical.frag_def = Some("x".to_owned());
    bench(".adb canonical edited serialize", 50, || {
        canonical.serialize().len()
    });

    // Large table (stage 4): 20k-row perk table through
    // the real mod load/export staging, trivia vs
    // canonical (backing dropped). Load parses semantic
    // + trivia + projection gate; edited save patches
    // one row into the source document.
    let dir = modforge_core::util::temp_dir("trivia-perf-table");
    let game = dir.join("game");
    let mod_dir = game.join("Mods/perf_mod");
    let data = mod_dir.join("Data");
    std::fs::create_dir_all(&data).expect("bench dirs");
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><name>Perf</name><modid>perf_mod</modid><version>1.0</version></info><supports><version>1.*</version></supports></kcd_mod>",
    )
    .expect("bench manifest");
    let mut table = String::from(
        "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<database>\n\t<perks version=\"1\">\n",
    );
    for row in 0..rows {
        if row % 10 == 0 {
            let _ = writeln!(table, "\t\t<!-- group {} -->", row / 10);
        }
        let _ = writeln!(
            table,
            "\t\t<perk perk_id=\"perk_{row}\" perk_name=\"P{row}\" weight=\"1.50\"/>"
        );
    }
    table.push_str("\t</perks>\n</database>\n");
    modforge_core::pak::write_pak(
        &data.join("perf_mod.pak"),
        &[(
            "Libs/Tables/rpg/perk__perf_mod.xml".to_owned(),
            table.into_bytes(),
        )],
    )
    .expect("bench pak");
    println!("synthetic table: {rows} rows");
    bench("table mod load (items + trivia backing)", 10, || {
        modforge_core::services::load_mod(&mod_dir).items.len()
    });
    let mut table_mod = modforge_core::services::load_mod(&mod_dir);
    assert_eq!(table_mod.table_trivia.len(), 1);
    bench("table unedited staging write (trivia)", 20, || {
        modforge_core::services::write_mod_items(&table_mod, game.to_str().expect("game"))
            .expect("stage");
        rows
    });
    let mut toggle = false;
    bench("table edited staging write (trivia)", 20, || {
        toggle = !toggle;
        for attr in table_mod.items[10_000]
            .attributes_mut()
            .expect("attrs")
            .iter_mut()
        {
            if attr.name == "perk_name" {
                attr.value =
                    modforge_core::model::AttrValue::Str(if toggle { "X" } else { "Y" }.to_owned());
            }
        }
        modforge_core::services::write_mod_items(&table_mod, game.to_str().expect("game"))
            .expect("stage");
        rows
    });
    table_mod.table_trivia.clear();
    bench("table edited staging write (canonical)", 20, || {
        modforge_core::services::write_mod_items(&table_mod, game.to_str().expect("game"))
            .expect("stage");
        rows
    });
    let _ = std::fs::remove_dir_all(&dir);

    // Large localization (stage 4): 20k rows, single
    // source table with comments; load attaches the
    // backing, edited render patches one row.
    let loc_dir = modforge_core::util::temp_dir("trivia-perf-loc");
    let loc = loc_dir.join("Localization");
    std::fs::create_dir_all(&loc).expect("bench loc dirs");
    let mut table = String::from("<Table>\n");
    for row in 0..rows {
        if row % 10 == 0 {
            let _ = writeln!(table, "<!-- group {} -->", row / 10);
        }
        let _ = writeln!(
            table,
            "<Row><Cell>key_{row}</Cell><Cell>unused</Cell><Cell>Value {row}</Cell></Row>"
        );
    }
    table.push_str("</Table>\n");
    modforge_core::pak::write_pak(
        &loc.join("English_xml.pak"),
        &[("text__perf.xml".to_owned(), table.into_bytes())],
    )
    .expect("bench loc pak");
    println!("synthetic localization: {rows} rows");
    bench("loc load one language (map + backing)", 10, || {
        modforge_core::localization::load_one_language_with_trivia(
            loc_dir.to_str().expect("loc dir"),
            modforge_core::language::Language::ENGLISH,
        )
        .expect("loc load")
        .0
        .len()
    });
    let (mut entries, trivia) = modforge_core::localization::load_one_language_with_trivia(
        loc_dir.to_str().expect("loc dir"),
        modforge_core::language::Language::ENGLISH,
    )
    .expect("loc load");
    let trivia = trivia.expect("single-source backing");
    bench("loc unedited render (trivia)", 20, || {
        modforge_core::localization::render_table_trivia(&trivia, &entries)
            .expect("render")
            .len()
    });
    let mut toggle = false;
    bench("loc edited render (trivia, one row)", 20, || {
        toggle = !toggle;
        entries.insert(
            "key_10000".to_owned(),
            if toggle { "X" } else { "Y" }.to_owned(),
        );
        modforge_core::localization::render_table_trivia(&trivia, &entries)
            .expect("render")
            .len()
    });
    bench("loc edited render (canonical)", 20, || {
        modforge_core::localization::render_table(&entries).len()
    });
    let _ = std::fs::remove_dir_all(&loc_dir);

    // Large Skald + GameXml (stage 4): 20k entries,
    // trivia-first parse (model = document projection,
    // no baseline clone), unedited/edited serialize.
    let mut skald = String::from("<Database Name=\"perf\">\n<Skald>\n");
    for row in 0..rows {
        if row % 10 == 0 {
            let _ = writeln!(skald, "<!-- group {} -->", row / 10);
        }
        let _ = writeln!(
            skald,
            "<Quest name=\"q{row}\"><Nodes><Node id=\"{row}\" /></Nodes></Quest>"
        );
    }
    skald.push_str("</Skald>\n</Database>\n");
    println!("synthetic skald: {rows} entries, {} bytes", skald.len());
    bench("skald parse (trivia-first)", 10, || {
        modforge_core::formats::SkaldDatabase::parse(skald.as_bytes())
            .expect("skald parse")
            .entries
            .len()
    });
    let mut db = modforge_core::formats::SkaldDatabase::parse(skald.as_bytes()).expect("skald");
    assert!(db.preserves_trivia());
    bench("skald unedited serialize (trivia)", 20, || {
        db.serialize().len()
    });
    let mut toggle = false;
    bench("skald edited serialize (trivia, one entry)", 20, || {
        toggle = !toggle;
        db.entries[10_000].set_attr("name", if toggle { "x" } else { "y" });
        db.serialize().len()
    });
    let canonical = modforge_core::formats::SkaldDatabase::from_root(
        &modforge_core::xml::parse_str(&skald).expect("skald root"),
        false,
    )
    .expect("skald canonical");
    bench("skald serialize (canonical)", 20, || {
        canonical.serialize().len()
    });

    let mut game_xml = String::from("<BehaviorTrees>\n");
    for row in 0..rows {
        let _ = writeln!(
            game_xml,
            "<BehaviorTree name=\"t{row}\"><Root id=\"{row}\" /></BehaviorTree>"
        );
    }
    game_xml.push_str("</BehaviorTrees>\n");
    println!("synthetic gamexml: {rows} rows, {} bytes", game_xml.len());
    bench("gamexml parse (trivia-first)", 10, || {
        modforge_core::formats::GameXml::parse(game_xml.as_bytes())
            .expect("gamexml parse")
            .root
            .children
            .len()
    });
    let mut doc = modforge_core::formats::GameXml::parse(game_xml.as_bytes()).expect("gamexml");
    assert!(doc.preserves_trivia());
    bench("gamexml unedited serialize (trivia)", 20, || {
        doc.serialize().len()
    });
    let mut toggle = false;
    bench("gamexml edited serialize (trivia, one row)", 20, || {
        toggle = !toggle;
        doc.root.children[10_000].set_attr("name", if toggle { "x" } else { "y" });
        doc.serialize().len()
    });
    let canonical = modforge_core::formats::GameXml::from_root(
        &modforge_core::xml::parse_str(&game_xml).expect("gamexml root"),
        false,
    )
    .expect("gamexml canonical");
    bench("gamexml serialize (canonical)", 20, || {
        canonical.serialize().len()
    });
}
