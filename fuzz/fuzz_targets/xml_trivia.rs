#![no_main]
//! Fuzz the trivia-preserving XML tree: any accepted input
//! must render byte-identical, reparse to the same tree,
//! and survive a no-op projection sync unchanged.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(mut doc) = modforge_core::xml::trivia::TriviaDoc::parse_bytes(data) else {
        return;
    };
    assert_eq!(doc.render_bytes(), data);
    let again = modforge_core::xml::trivia::TriviaDoc::parse_bytes(&doc.render_bytes())
        .expect("rendered trivia reparses");
    assert_eq!(again, doc);
    if let Some(root) = doc.root() {
        let baseline = root.to_xml_node();
        let current = baseline.clone();
        assert!(doc.sync_from_projection(&baseline, &current));
        assert_eq!(doc.render_bytes(), data);
    }
});
