//! Tests for `audio` (split out of `audio.rs` for readability).

use super::*;

#[test]
fn collect_loose_and_pak_audio() {
    let dir = std::env::temp_dir().join(format!("modforge-audio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Localization/Dialog")).unwrap();
    std::fs::write(dir.join("Localization/Dialog/loose.ogg"), b"OggS-loose").unwrap();
    std::fs::write(dir.join("Localization/Dialog/notes.txt"), b"nope").unwrap();
    crate::pak::write_pak(
        &dir.join("English.pak"),
        &[
            (
                "Localization/Dialog/packed.ogg".to_owned(),
                b"OggS-packed".to_vec(),
            ),
            (
                "Localization/Dialog/music.bank".to_owned(),
                b"bank".to_vec(),
            ),
            ("Localization/Dialog/tone.WAV".to_owned(), b"RIFF".to_vec()),
        ],
    )
    .unwrap();
    std::fs::write(dir.join("broken.pak"), b"not a zip").unwrap();

    let (entries, skipped) = collect_audio(&dir);
    assert_eq!(skipped, 1, "broken.pak");
    let inners: Vec<&str> = entries.iter().map(|e| e.inner.as_str()).collect();
    assert_eq!(
        inners,
        [
            "Localization/Dialog/loose.ogg",
            "Localization/Dialog/packed.ogg",
            "Localization/Dialog/tone.WAV",
        ]
    );
    let packed = entries.iter().find(|e| e.source == "English.pak").unwrap();
    assert_eq!(packed.size, 11);
    assert_eq!(packed.extension(), "ogg");
    assert_eq!(read_audio(packed).unwrap(), b"OggS-packed");
    let loose = entries.iter().find(|e| e.loose.is_some()).unwrap();
    assert_eq!(read_audio(loose).unwrap(), b"OggS-loose");
    assert!(packed.matches_search("PACKED"));
    assert!(!packed.matches_search("loose"));

    let (one, skipped) = collect_audio(&dir.join("Localization/Dialog/loose.ogg"));
    assert_eq!((one.len(), skipped), (1, 0));
    let (one, skipped) = collect_audio(&dir.join("English.pak"));
    assert_eq!((one.len(), skipped), (2, 0));
    // Nonexistent root: skipped, not empty success. The
    // shared collector gives .adb/.mtl the same contract.
    let (none, skipped) = collect_audio(&dir.join("no-such-place"));
    assert_eq!((none.len(), skipped), (0, 1));
    assert_eq!(crate::adb::collect_adbs(&dir.join("nope")).1, 1);
    assert_eq!(crate::material::collect_materials(&dir.join("nope")).1, 1);
    let _ = std::fs::remove_dir_all(&dir);
}
