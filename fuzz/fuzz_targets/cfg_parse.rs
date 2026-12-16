#![no_main]
//! Fuzz the cfg document parser + round-trip: parse, render,
//! re-parse must not panic and rendering must be a fixed point.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let doc = modforge_core::cfg::CfgDocument::parse(text);
    let rendered = doc.to_string();
    let again = modforge_core::cfg::CfgDocument::parse(&rendered);
    assert_eq!(rendered, again.to_string());
    let _ = modforge_core::cfg::parse_config(text);
});
