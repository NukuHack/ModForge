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
            "Localization/Dialog/music.bank",
            "Localization/Dialog/packed.ogg",
            "Localization/Dialog/tone.WAV",
        ]
    );
    // .bank lists but does not play; bytes read byte-exact
    // for clone/extract. is_playable_audio semantics are
    // unchanged (relation classifier relies on them).
    let bank = entries
        .iter()
        .find(|e| e.extension().eq_ignore_ascii_case("bank"))
        .unwrap();
    assert!(!bank.playable());
    assert!(!is_playable_audio(&bank.inner));
    assert!(is_listed_audio(&bank.inner));
    assert_eq!(read_audio(bank).unwrap(), b"bank");
    assert!(bank.matches_search(".bank"));
    let packed = entries
        .iter()
        .find(|e| e.inner.ends_with("packed.ogg"))
        .unwrap();
    assert_eq!(packed.size, 11);
    assert_eq!(packed.extension(), "ogg");
    assert!(packed.playable());
    // Authored Localization/ entry in a root pak is not
    // ours: no prefix stripping on read.
    assert!(!packed.localization);
    assert_eq!(read_audio(packed).unwrap(), b"OggS-packed");
    let loose = entries.iter().find(|e| e.loose.is_some()).unwrap();
    assert_eq!(read_audio(loose).unwrap(), b"OggS-loose");
    assert!(packed.matches_search("PACKED"));
    assert!(!packed.matches_search("loose"));

    let (one, skipped) = collect_audio(&dir.join("Localization/Dialog/loose.ogg"));
    assert_eq!((one.len(), skipped), (1, 0));
    let (one, skipped) = collect_audio(&dir.join("English.pak"));
    assert_eq!((one.len(), skipped), (3, 0));
    // Nonexistent root: skipped, not empty success. The
    // shared collector gives .adb/.mtl the same contract.
    let (none, skipped) = collect_audio(&dir.join("no-such-place"));
    assert_eq!((none.len(), skipped), (0, 1));
    assert_eq!(crate::adb::collect_adbs(&dir.join("nope")).1, 1);
    assert_eq!(crate::material::collect_materials(&dir.join("nope")).1, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn collect_game_covers_data_and_localization_not_mods() {
    let dir = std::env::temp_dir().join(format!("modforge-audio-game-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    std::fs::create_dir_all(dir.join("Localization")).unwrap();
    std::fs::create_dir_all(dir.join("Mods/some_mod/Data")).unwrap();
    crate::pak::write_pak(
        &dir.join("Data/Sounds.pak"),
        &[
            ("Sounds/ui.bank".to_owned(), b"bank-bytes".to_vec()),
            ("Sounds/click.ogg".to_owned(), b"OggS-click".to_vec()),
        ],
    )
    .unwrap();
    crate::pak::write_pak(
        &dir.join("Localization/english_xml.pak"),
        &[(
            "dialog/open_world/henry.ogg".to_owned(),
            b"OggS-henry".to_vec(),
        )],
    )
    .unwrap();
    std::fs::write(dir.join("Localization/loose_line.ogg"), b"OggS-loose").unwrap();
    crate::pak::write_pak(
        &dir.join("Mods/some_mod/Data/mod.pak"),
        &[("Sounds/mod.ogg".to_owned(), b"OggS-mod".to_vec())],
    )
    .unwrap();

    let (entries, skipped) = collect_audio_game(&dir);
    assert_eq!(skipped, 0);
    let inners: Vec<&str> = entries.iter().map(|e| e.inner.as_str()).collect();
    assert!(
        inners.contains(&"Sounds/ui.bank"),
        "bank listed: {inners:?}"
    );
    assert!(inners.contains(&"Sounds/click.ogg"));
    assert!(
        inners.contains(&"Localization/dialog/open_world/henry.ogg"),
        "voiceover prefixed: {inners:?}"
    );
    assert!(inners.contains(&"Localization/loose_line.ogg"));
    assert!(
        !inners.iter().any(|i| i.contains("mod.ogg")),
        "Mods/ is not base game: {inners:?}"
    );

    // Clone routing per origin; voiceover bytes read through
    // the added prefix back to the bare pak entry.
    let voice = entries
        .iter()
        .find(|e| e.inner.ends_with("henry.ogg"))
        .unwrap();
    assert!(voice.localization);
    assert_eq!(voice.pak_entry_inner(), "dialog/open_world/henry.ogg");
    assert_eq!(
        voice.mod_clone_rel(),
        "Localization/dialog/open_world/henry.ogg"
    );
    assert_eq!(
        voice.extract_rel(),
        "Localization/dialog/open_world/henry.ogg"
    );
    assert_eq!(read_audio(voice).unwrap(), b"OggS-henry");
    let bank = entries
        .iter()
        .find(|e| e.extension().eq_ignore_ascii_case("bank"))
        .unwrap();
    assert_eq!(bank.mod_clone_rel(), "Data/Sounds/ui.bank");
    assert_eq!(bank.extract_rel(), "Sounds/ui.bank");
    assert_eq!(read_audio(bank).unwrap(), b"bank-bytes");
    let click = entries
        .iter()
        .find(|e| e.inner.ends_with("click.ogg"))
        .unwrap();
    assert_eq!(click.mod_clone_rel(), "Data/Sounds/click.ogg");

    // Mod-folder source: Localization pak voiceover gets the
    // same prefix + routing without the game collector.
    let (mod_entries, skipped) = collect_audio(&dir.join("Localization"));
    assert_eq!(skipped, 0);
    assert_eq!(mod_entries.len(), 2);
    // Root is the Localization folder itself: loose voiceover
    // is localization too, prefixed for clone routing.
    assert!(mod_entries.iter().all(|e| e.localization));
    assert!(mod_entries
        .iter()
        .any(|e| e.inner == "Localization/loose_line.ogg"));
    let (folder_entries, _) = collect_audio(&dir);
    let nested = folder_entries
        .iter()
        .find(|e| e.inner.ends_with("henry.ogg"))
        .unwrap();
    assert_eq!(nested.inner, "Localization/dialog/open_world/henry.ogg");
    assert!(nested.localization);
    assert_eq!(read_audio(nested).unwrap(), b"OggS-henry");
    let _ = std::fs::remove_dir_all(&dir);
}

fn row(inner: &str, source: &str, localization: bool) -> CollectedAudio {
    CollectedAudio {
        inner: inner.to_owned(),
        source: source.to_owned(),
        pak: None,
        loose: None,
        size: 1,
        localization,
    }
}

#[test]
fn language_derives_from_pak_and_path() {
    let english = Language::from_name("English").unwrap();
    let czech = Language::from_name("Czech").unwrap();
    let chinese = Language::from_name("Chinese (Simplified)").unwrap();
    // Voiceover pak, text-style pak, loose language folder.
    assert_eq!(
        row("Localization/dialog/a.ogg", "english.pak", true).language(),
        Some(english)
    );
    assert_eq!(
        row("Localization/dialog/a.ogg", "Czech_xml.pak", true).language(),
        Some(czech)
    );
    assert_eq!(
        row("Localization/dialog/a.ogg", "Chineses.pak", true).language(),
        Some(chinese)
    );
    assert_eq!(
        row("Localization/German/Dialog/a.ogg", "", true).language(),
        Some(Language::from_name("German").unwrap())
    );
    // Mod-added Vietnamese voiceover pak, any casing.
    assert_eq!(
        row("Localization/dialog/a.ogg", "vietnamese.PAK", true)
            .language()
            .unwrap()
            .pak_stem(),
        "Vietnamese"
    );
    // Any authored casing resolves to the canonical language.
    for source in ["ENGLISH.PaK", "english_XML.PAK", "English.pak"] {
        assert_eq!(
            row("Localization/dialog/a.ogg", source, true).language(),
            Some(english),
            "{source}"
        );
    }
    assert_eq!(
        row(r"localization\CZECH\dialog\a.ogg", "", true).language(),
        Some(czech)
    );
    assert_eq!(
        row("LOCALIZATION/dialog/a.ogg", "english.pak", true).mod_clone_rel(),
        "Localization/dialog/a.ogg"
    );
    // No marker, and non-localization rows never claim one.
    assert_eq!(
        row("Localization/Dialog/a.ogg", "voice.pak", true).language(),
        None
    );
    assert_eq!(
        row("Localization/dialog/a.ogg", "english.pak", false).language(),
        None
    );
    assert_eq!(
        row("Sounds/click.ogg", "Sounds.pak", false).language(),
        None
    );
}

#[test]
fn filter_composes_language_source_and_search() {
    let english = Language::from_name("English").unwrap();
    let rows = vec![
        row("Localization/dialog/henry.ogg", "english.pak", true),
        row("Localization/dialog/henry.ogg", "czech.pak", true),
        row("Localization/dialog/loose.ogg", "voice.pak", true),
        row("Sounds/click.ogg", "Sounds.pak", false),
        row("Sounds/ui.bank", "Sounds.pak", false),
    ];
    let shown = |filter: AudioFilter, search: &str| {
        rows.iter()
            .filter(|entry| filter.matches(entry, search))
            .map(|entry| entry.source.as_str())
            .collect::<Vec<_>>()
    };
    // All + All: everything.
    assert_eq!(shown(AudioFilter::default(), "").len(), 5);
    // Source scope alone.
    assert_eq!(
        shown(
            AudioFilter {
                language: None,
                source: AudioSourceFilter::Localization,
            },
            ""
        )
        .len(),
        3
    );
    assert_eq!(
        shown(
            AudioFilter {
                language: None,
                source: AudioSourceFilter::NonLocalization,
            },
            ""
        )
        .len(),
        2
    );
    // Language filters localization rows only: English + All
    // keeps Data sounds, drops Czech + unmarked voiceover.
    assert_eq!(
        shown(
            AudioFilter {
                language: Some(english),
                source: AudioSourceFilter::All,
            },
            ""
        ),
        ["english.pak", "Sounds.pak", "Sounds.pak"]
    );
    // English + only localization: just the voiceover.
    assert_eq!(
        shown(
            AudioFilter {
                language: Some(english),
                source: AudioSourceFilter::Localization,
            },
            ""
        ),
        ["english.pak"]
    );
    // English + only non-localization: language is moot.
    assert_eq!(
        shown(
            AudioFilter {
                language: Some(english),
                source: AudioSourceFilter::NonLocalization,
            },
            ""
        )
        .len(),
        2
    );
    // Search composes on top of both pickers.
    assert_eq!(
        shown(
            AudioFilter {
                language: Some(english),
                source: AudioSourceFilter::All,
            },
            "henry"
        ),
        ["english.pak"]
    );
    assert_eq!(shown(AudioFilter::default(), ".bank"), ["Sounds.pak"]);

    // Picker languages derive from the load, table order,
    // unmarked/non-localization rows contribute none.
    assert_eq!(
        audio_languages(&rows),
        [Language::from_name("Czech").unwrap(), english]
    );
    assert!(audio_languages(&rows[3..]).is_empty());
}
