#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may panic"
)]
//! `--list-mods` / `--conflicts` CLI against a synthetic game dir.
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mfmodscli-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn list_mods_and_conflicts_cli() {
    let exe = env!("CARGO_BIN_EXE_ModForge");
    let root = tmp("game");
    let game = root.join("game");
    for (folder, name) in [("mod_a", "Alpha"), ("mod_b", "Beta")] {
        let dir = game.join("Mods").join(folder);
        fs::create_dir_all(dir.join("Data")).unwrap();
        fs::write(
            dir.join("mod.manifest"),
            format!(
                "<kcd_mod><info><name>{name}</name><modid>{folder}</modid>\
                 <version>1.0</version><author>tester</author></info></kcd_mod>"
            ),
        )
        .unwrap();
        // Both mods ship the same loose file: one conflict.
        fs::write(dir.join("Data/shared.xml"), "<x/>").unwrap();
    }
    // Config in every platform location config_dir() may pick.
    let config = format!("{{\"gameDir\":{:?}}}", game.to_string_lossy());
    for rel in [
        "xdg/modforge",
        "appdata/ModForge",
        "home/Library/Application Support/ModForge",
        "home/.config/modforge",
    ] {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("userconfig.json"), &config).unwrap();
    }
    let run = |args: &[&str]| {
        Command::new(exe)
            .args(args)
            .env("XDG_CONFIG_HOME", root.join("xdg"))
            .env("APPDATA", root.join("appdata"))
            .env("HOME", root.join("home"))
            .output()
            .unwrap()
    };

    let list = run(&["--list-mods"]);
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stderr)
    );
    let out = String::from_utf8_lossy(&list.stdout);
    assert!(out.contains("mod_a") && out.contains("Alpha"), "{out}");
    assert!(out.contains("2 mod(s)"), "{out}");

    let list_json = run(&["--list-mods", "--json"]);
    assert!(list_json.status.success());
    let out = String::from_utf8_lossy(&list_json.stdout);
    assert!(out.contains("\"id\":\"mod_b\""), "{out}");

    let conflicts = run(&["--conflicts"]);
    assert_eq!(conflicts.status.code(), Some(1), "conflict must fail CI");
    let out = String::from_utf8_lossy(&conflicts.stdout);
    assert!(out.contains("shared.xml"), "{out}");

    let conflicts_json = run(&["--conflicts", "--json"]);
    assert_eq!(conflicts_json.status.code(), Some(1));
    let out = String::from_utf8_lossy(&conflicts_json.stdout);
    assert!(out.contains("\"conflictingFiles\":1"), "{out}");

    let bad = run(&["--conflicts", "--bogus"]);
    assert_eq!(bad.status.code(), Some(2));

    // Extra args are usage errors, never silently ignored:
    // a typo'd flag in CI must not look like success.
    for args in [
        vec!["--version", "junk"],
        vec!["--help", "junk"],
        vec!["--settings", "junk"],
        vec!["--export-plan", "mod_a", "junk"],
        vec!["--export-plan"],
        vec!["--scan-paks", "--audit-unused", "--grep", "x"],
        vec!["--scan-paks", "--audit-unused", "--summary"],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}
