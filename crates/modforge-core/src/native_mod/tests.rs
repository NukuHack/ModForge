//! Tests for `native_mod`.

use super::*;
use crate::util::temp_dir as temp;

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn classify_layouts() {
    use NativeKind as K;
    let cases = [
        ("Bin/Win64MasterMasterSteamPGO/Foo.asi", Some(K::Asi)),
        ("Bin/Win64/plugins/Foo.asi", Some(K::Asi)),
        ("Bin/Win64/scripts/Foo.asi", Some(K::Asi)),
        ("Foo.asi", Some(K::Asi)),
        ("Bin/Win64/dinput8.dll", Some(K::LoaderDll)),
        ("version.dll", Some(K::LoaderDll)),
        ("Mods/fw/KCSE/Plugins/fw.dll", Some(K::KcsePlugin)),
        ("Mods/fw/Foo.asi", Some(K::InertBinary)),
        ("Data/Foo.asi", Some(K::InertBinary)),
        ("Libs/Foo.dll", Some(K::InertBinary)),
        ("Bin/Win64/Foo.asi.disabled", Some(K::Disabled)),
        ("Bin/Win64/Foo.ini", None),
        ("Data/x.pak", None),
    ];
    for (rel, want) in cases {
        assert_eq!(classify_native_path(rel), want, "{rel}");
    }
}

#[test]
fn scan_pairs_ini_and_warns() {
    let game = temp("native-scan");
    let bin = game.join("Bin/Win64MasterMasterSteamPGO");
    write(&bin.join("WHGame.dll"), b"game");
    write(&bin.join("dinput8.dll"), b"loader");
    write(&bin.join("Sound.asi"), b"asi");
    write(&bin.join("Sound.ini"), b"[General]\nVolume = 1 ; loud\n");
    write(&bin.join("plugins/Extra.asi"), b"asi2");
    write(&bin.join("Old.asi.disabled"), b"off");
    write(&game.join("Mods/fw/KCSE/Plugins/fw.dll"), b"kcse");
    write(&game.join("Mods/plain/Stray.asi"), b"inert");
    let report = scan_game_native(&game);
    let rels: Vec<&str> = report.entries.iter().map(|e| e.rel.as_str()).collect();
    assert!(
        rels.contains(&"Bin/Win64MasterMasterSteamPGO/Sound.asi"),
        "{rels:?}"
    );
    assert!(rels.contains(&"Mods/fw/KCSE/Plugins/fw.dll"), "{rels:?}");
    let sound = report
        .entries
        .iter()
        .find(|e| e.rel.ends_with("Sound.asi"))
        .unwrap();
    assert!(sound.ini.as_ref().unwrap().ends_with("Sound.ini"));
    assert!(
        report.warnings.iter().any(|w| w.contains("Stray.asi")),
        "{:?}",
        report.warnings
    );
    assert!(
        !report.warnings.iter().any(|w| w.contains("no ASI loader")),
        "{:?}",
        report.warnings
    );
    // WHGame.dll itself is the game, not a mod: it is a
    // DLL in Bin/, classified inert... except it must not
    // be reported as a stray mod binary.
    assert!(
        !report.warnings.iter().any(|w| w.contains("WHGame")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn ini_set_preserves_comments_and_crlf() {
    let text = "; header\r\n[General]\r\nVolume = 1 ; loud\r\n# note\r\nEnabled=true\r\n\r\n[Other]\r\nX = 2\r\n";
    let out = set_ini_value(text, "general", "volume", "0.5");
    assert!(out.contains("Volume = 0.5 ; loud\r\n"), "{out:?}");
    assert!(out.contains("; header\r\n"), "{out:?}");
    assert!(out.contains("# note\r\n"), "{out:?}");
    // Missing key appends inside its section.
    let out = set_ini_value(&out, "General", "NewKey", "7");
    assert!(out.contains("NewKey = 7"), "{out:?}");
    assert!(
        out.find("NewKey").unwrap() < out.find("[Other]").unwrap(),
        "{out:?}"
    );
    // Missing section appends whole.
    let out = set_ini_value(&out, "Fresh", "K", "v");
    assert!(out.contains("[Fresh]"), "{out:?}");
    let entries = parse_ini(&out);
    assert!(entries
        .iter()
        .any(|e| e.section == "Fresh" && e.key == "K" && e.value == "v"));
    assert!(entries
        .iter()
        .any(|e| e.key == "Volume" && e.value == "0.5"));
}

#[test]
fn toggle_rename_round_trip_and_refusals() {
    let dir = temp("native-toggle");
    let asi = dir.join("Foo.asi");
    write(&asi, b"x");
    let off = apply_toggle(&asi, false).unwrap();
    assert!(off.ends_with("Foo.asi.disabled"));
    assert!(!asi.exists());
    let on = apply_toggle(&off, true).unwrap();
    assert_eq!(on, asi);
    // Destination exists: refuse, touch nothing.
    write(&dir.join("Foo.asi.disabled"), b"y");
    plan_toggle(&asi, false).unwrap_err();
    assert!(asi.exists());
    // Not a native binary.
    plan_toggle(&dir.join("readme.txt"), false).unwrap_err();
}

#[test]
fn archive_plan_unambiguous_only() {
    let game = temp("native-plan");
    write(&game.join("Bin/Win64/WHGame.dll"), b"game");
    // Root layout -> unique bin dir.
    let steps = plan_native_archive(
        &["Foo.asi".into(), "Foo.ini".into(), "dinput8.dll".into()],
        &game,
    )
    .unwrap();
    assert_eq!(steps.len(), 3);
    assert!(
        steps
            .iter()
            .all(|s| s.dest.starts_with(game.join("Bin/Win64"))),
        "{steps:?}"
    );
    // Wrapper folder stripped; Bin layout kept.
    let steps = plan_native_archive(
        &[
            "FooMod/Bin/Win64/Foo.asi".into(),
            "FooMod/Bin/Win64/Foo.ini".into(),
        ],
        &game,
    )
    .unwrap();
    assert!(steps[0].dest.ends_with("Bin/Win64/Foo.asi"));
    // KCSE layout.
    let steps = plan_native_archive(&["Mods/fw/KCSE/Plugins/fw.dll".into()], &game).unwrap();
    assert_eq!(steps[0].kind, NativeKind::KcsePlugin);
    // Ambiguous/unknown entries refuse whole, named.
    let err = plan_native_archive(&["Foo.asi".into(), "setup.exe".into()], &game).unwrap_err();
    assert!(err.iter().any(|p| p.contains("setup.exe")), "{err:?}");
    let err = plan_native_archive(&["../evil.asi".into()], &game).unwrap_err();
    assert!(!err.is_empty());
    // Lone loader is not a mod.
    plan_native_archive(&["dinput8.dll".into()], &game).unwrap_err();
}

#[test]
fn archive_apply_never_clobbers() {
    let game = temp("native-apply");
    write(&game.join("Bin/Win64/WHGame.dll"), b"game");
    let archive = game.join("foo.zip");
    crate::pak::write_pak(
        &archive,
        &[
            ("Foo.asi".to_owned(), b"asi-bytes".to_vec()),
            ("Foo.ini".to_owned(), b"[A]\nK=1\n".to_vec()),
        ],
    )
    .unwrap();
    let names = zip_entry_names(&archive).unwrap();
    let steps = plan_native_archive(&names, &game).unwrap();
    let written = apply_native_archive(&archive, &steps).unwrap();
    assert_eq!(written.len(), 2);
    // Re-apply identical: skips, writes nothing.
    assert!(apply_native_archive(&archive, &steps).unwrap().is_empty());
    // Differing existing file refuses.
    std::fs::write(game.join("Bin/Win64/Foo.ini"), b"mine").unwrap();
    let err = apply_native_archive(&archive, &steps).unwrap_err();
    assert!(err.to_string().contains("never clobber"), "{err}");
}
