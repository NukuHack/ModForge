//! Tests for `mod` (split out of `mod.rs` for readability).

use super::{EntrySave, EntryState, PageSource};
use std::path::PathBuf;

#[test]
fn entry_save_failure_keeps_dirty_and_baseline() {
    // Fault injection: loose path's parent is a file, so
    // the atomic write fails. The entry must stay dirty
    // with its baseline untouched (never marked saved),
    // and the error must surface with the path.
    let dir = std::env::temp_dir().join(format!("modforge-entry-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("blocker"), b"file").unwrap();
    let collected = modforge_core::material::CollectedMaterial {
        inner: "Materials/x.mtl".to_owned(),
        source: String::new(),
        loose: Some(dir.join("blocker/x.mtl")),
        pak: None,
        held: None,
        size: 0,
        file: modforge_core::material::MaterialFile::parse_str(
            "<Material Name=\"x\" Shader=\"Illum\"/>",
        )
        .unwrap(),
        lossy: Vec::new(),
    };
    let mut entry = EntryState::new(collected);
    entry.cached_dirty = true;
    let baseline = entry.saved_text.clone();
    match entry.save_loose() {
        EntrySave::Failed(path, e) => {
            assert!(path.ends_with("blocker/x.mtl"), "{}", path.display());
            assert!(!e.is_empty());
        }
        _ => panic!("expected Failed"),
    }
    assert!(entry.cached_dirty, "failed save stays dirty");
    assert_eq!(entry.saved_text, baseline, "baseline untouched");
    // Save-as onto a folder fails the same way and does
    // not adopt the destination.
    match entry.save_as(dir.clone()) {
        EntrySave::Failed(_, _) => {}
        _ => panic!("expected Failed"),
    }
    assert!(entry.cached_dirty);
    assert_eq!(
        entry.collected.loose.as_deref(),
        Some(dir.join("blocker/x.mtl").as_path()),
        "failed save-as must not adopt the destination"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn custom_source_is_not_base_game() {
    let custom = PageSource::Custom(PathBuf::from("/tmp/some.pak"));
    assert_ne!(custom, PageSource::BaseGame);
    assert_eq!(custom.mod_index(), None);
    assert_eq!(custom.custom_label().as_deref(), Some("/tmp/some.pak"));
    assert_eq!(PageSource::BaseGame.custom_label(), None);
    // A mods rescan must not move a custom source.
    assert_eq!(custom.clone().remapped(|_| None), custom);
    assert_eq!(PageSource::Mod(2).remapped(|_| None), PageSource::BaseGame);
}
