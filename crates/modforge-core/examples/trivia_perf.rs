//! Trivia tree vs canonical serializer bench (round-trip
//! stage 2): synthetic large table document, best-of
//! rounds. Run:
//! `cargo run --release -p modforge-core --example trivia_perf`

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
}
