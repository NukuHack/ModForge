#![no_main]
//! Fuzz the XML table reader with arbitrary bytes.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut sink = Vec::new();
    modforge_core::services::read_items_from_xml(
        data,
        "Tables.pak:Libs/Tables/rpg/perk.xml",
        &mut sink,
    );
    std::hint::black_box(sink.len());
});
