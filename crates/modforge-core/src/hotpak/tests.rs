//! Tests for `hotpak`.

use super::*;
use crate::util::temp_dir as temp;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn detect_finds_asi_ini_log_and_disabled() {
    let dir = temp("hotpak-detect");
    let bin = dir.join("Bin/Win64MasterMasterSteamPGO");
    write(&bin.join(HOTPAK_ASI), "asi");
    write(&bin.join(HOTPAK_INI), "; mine\nPaks=C:/builds/a.pak\n");
    write(&bin.join(HOTPAK_LOG), "one\ntwo\nthree\n");
    write(
        &dir.join("plugins").join(format!("{HOTPAK_ASI}.disabled")),
        "x",
    );
    write(&dir.join("Mods/some_mod").join(HOTPAK_ASI), "inert copy");
    let found = detect_hotpak(&dir);
    assert_eq!(found.len(), 2, "{found:?}");
    let live = found.iter().find(|f| !f.disabled).unwrap();
    assert_eq!(live.paks_value.as_deref(), Some("C:/builds/a.pak"));
    assert!(live.ini.is_some() && live.log.is_some());
    assert_eq!(
        log_tail(live.log.as_ref().unwrap(), 2).unwrap(),
        ["two", "three"]
    );
    let off = found.iter().find(|f| f.disabled).unwrap();
    assert!(off.ini.is_none() && off.paks_value.is_none());
    assert!(detect_hotpak(&temp("hotpak-none")).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn point_paks_replaces_whole_value_and_backs_up() {
    let dir = temp("hotpak-point");
    let ini = dir.join(HOTPAK_INI);
    write(
        &ini,
        "; keep me\r\n[HotPak]\r\nPaks=old1.pak,old2.pak\r\nOther=1\r\n",
    );
    let pak = dir.join("Mods/mine/Data/mine.pak");
    let (previous, backup) = point_paks(&ini, &pak).unwrap();
    assert_eq!(previous.as_deref(), Some("old1.pak,old2.pak"));
    assert!(backup.unwrap().exists());
    let text = std::fs::read_to_string(&ini).unwrap();
    assert!(text.contains("; keep me\r\n"), "{text:?}");
    assert!(
        text.contains(&format!("Paks={}\r\n", pak.display())),
        "{text:?}"
    );
    assert!(text.contains("Other=1\r\n"), "{text:?}");
    assert!(!text.contains("old1.pak"), "whole value replaced: {text:?}");
    // Missing key appends; missing file is created.
    write(&ini, "Other=1\n");
    let (previous, _) = point_paks(&ini, &pak).unwrap();
    assert_eq!(previous, None);
    assert!(std::fs::read_to_string(&ini).unwrap().contains("Paks="));
    let fresh = dir.join("sub").join(HOTPAK_INI);
    let (previous, backup) = point_paks(&fresh, &pak).unwrap();
    assert!(previous.is_none() && backup.is_none());
    assert_eq!(
        paks_value(&std::fs::read_to_string(&fresh).unwrap()).unwrap(),
        pak.display().to_string()
    );
    // Non-UTF8 INI is refused, not truncated.
    std::fs::write(&ini, [0xE9, b'\n']).unwrap();
    point_paks(&ini, &pak).unwrap_err();
    assert_eq!(std::fs::read(&ini).unwrap(), [0xE9, b'\n']);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paks_value_skips_comments() {
    assert_eq!(
        paks_value("; Paks=no\n#Paks=no\npaks = yes \n"),
        Some("yes".into())
    );
    assert_eq!(paks_value("Other=1\n"), None);
}
