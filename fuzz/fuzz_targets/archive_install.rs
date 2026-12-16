#![no_main]
//! Fuzz archive install (zip/7z/tar/rar dispatch): arbitrary
//! bytes must error or install inside the mods dir, never
//! write outside it.
use libfuzzer_sys::fuzz_target;
use std::io::Write;

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    // First byte picks the extension so every extractor is hit.
    let ext = ["zip", "7z", "tar", "tar.gz", "rar"][usize::from(data[0]) % 5];
    let root = std::env::temp_dir().join(format!("mf-fuzz-arch-{}", std::process::id()));
    let mods = root.join("mods");
    let _ = std::fs::remove_dir_all(&root);
    if std::fs::create_dir_all(&mods).is_err() {
        return;
    }
    let archive = root.join(format!("fuzz.{ext}"));
    if std::fs::File::create(&archive)
        .and_then(|mut f| f.write_all(&data[1..]))
        .is_err()
    {
        return;
    }
    let _ = modforge_core::archive::install_archive(&archive, &mods);
    // Nothing may appear next to mods/ except the archive itself.
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            assert!(
                name == "mods" || name.to_string_lossy().starts_with("fuzz."),
                "install escaped the mods dir: {name:?}"
            );
        }
    }
});
