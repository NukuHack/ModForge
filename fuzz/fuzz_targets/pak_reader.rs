#![no_main]
//! Fuzz the PAK (zip) reader: arbitrary bytes must error, never
//! panic, hang, or allocate unboundedly.
use libfuzzer_sys::fuzz_target;
use std::io::Write;

fuzz_target!(|data: &[u8]| {
    let dir = std::env::temp_dir().join(format!("mf-fuzz-pak-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("fuzz.pak");
    if std::fs::File::create(&path)
        .and_then(|mut f| f.write_all(data))
        .is_err()
    {
        return;
    }
    let _ = modforge_core::pak::entry_names(&path);
    let _ = modforge_core::pak::read_entries(&path);
});
