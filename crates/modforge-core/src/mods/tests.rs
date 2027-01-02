//! Tests for `mods` (split out of `mods.rs` for readability).

use super::*;

use crate::util::temp_dir as temp;

#[test]
fn ids() {
    assert!(mod_id_valid("my_mod"));
    // Shipped mods carry digits (zfast_forward_r3):
    // allowed, but classified for the warning.
    assert!(mod_id_valid("my_mod2"));
    assert_eq!(classify_mod_id("my_mod"), ModIdShape::Preferred);
    assert_eq!(classify_mod_id("zfast_forward_r3"), ModIdShape::Digits);
    assert_eq!(classify_mod_id("2mod"), ModIdShape::Invalid);
    assert_eq!(classify_mod_id("My_mod"), ModIdShape::Invalid);
    assert!(!mod_id_valid("2mod"));
    assert!(!mod_id_valid("My_mod"));
    assert!(!mod_id_valid("_mod"));
    assert_eq!(slugify("My Cool Mod!"), "my_cool_mod");
    assert_eq!(slugify("123"), "my_mod");
    for _ in 0..200 {
        assert!(mod_id_valid(&generate_mod_id("new_mod", 8)));
    }
}

#[test]
fn supports_version_shapes() {
    use SupportsVersion::{Broad, Invalid, Pinned};
    for (v, want) in [
        ("1.5", Pinned),
        ("1.5.6", Pinned),
        ("1.5.*", Pinned),
        ("1.5*", Pinned),
        (" 1.5* ", Pinned),
        ("1.*", Broad),
        ("1*", Broad),
        ("*", Broad),
        ("bogus", Invalid),
        ("1", Invalid),
        ("1.x", Invalid),
        ("1..5", Invalid),
        ("1.5.6.7", Invalid),
        ("", Invalid),
        (".*", Invalid),
    ] {
        assert_eq!(classify_supports_version(v), want, "{v:?}");
    }
    for v in [">=1.5", "<1.6", "1.4-1.5.*", "1.4 - 1.5"] {
        assert_eq!(classify_supports_version(v), Pinned, "{v:?}");
    }
}

#[test]
fn supports_matching_and_mod_check() {
    let game = parse_game_version("1.5.6").unwrap();
    for (entry, want) in [
        ("*", Some(true)),
        ("1.*", Some(true)),
        ("1*", Some(true)),
        ("1.5*", Some(true)),
        ("1.5.*", Some(true)),
        ("1.5", Some(true)),
        ("1.5.6", Some(true)),
        ("1.5.5", Some(false)),
        ("1.4.*", Some(false)),
        ("2.*", Some(false)),
        (">=1.5", Some(true)),
        (">1.5.6", Some(false)),
        ("<1.6", Some(true)),
        ("1.4-1.5", Some(true)),
        ("1.4-1.4.*", Some(false)),
        ("1.4, 1.5.*", Some(true)),
        ("bogus", None),
        ("1.5.*, bogus", None),
        ("", None),
    ] {
        assert_eq!(supports_version_matches(entry, &game), want, "{entry:?}");
    }
    assert_eq!(parse_game_version("v1.5"), Some(vec![1, 5]));
    assert_eq!(parse_game_version("1.5*"), None);
    let ok = vec!["1.5*".to_owned()];
    let old = vec!["1.4.*".to_owned()];
    let bad = vec!["soon".to_owned()];
    let report = check_mods_support(
        [
            ("Good", "good", ok.as_slice()),
            ("Old", "old", old.as_slice()),
            ("Bad", "bad", bad.as_slice()),
            ("None", "none", [].as_slice()),
        ],
        &game,
    );
    assert_eq!(report.ok, ["Good (good)"]);
    assert_eq!(report.unsupported.len(), 1);
    assert_eq!(report.unparseable.len(), 2);
}

#[test]
fn mod_order_non_utf8_is_not_truncated() {
    let dir = temp("mod-order-utf8");
    std::fs::write(dir.join("mod_order.txt"), [0xE9, b'\n']).unwrap();
    enable_in_mod_order(&dir, "new_mod").unwrap_err();
    write_mod_order(&dir, &["new_mod".into()]).unwrap_err();
    assert_eq!(
        std::fs::read(dir.join("mod_order.txt")).unwrap(),
        [0xE9, b'\n']
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loadouts_round_trip() {
    let dir = temp("loadouts");
    let path = dir.join("loadouts.properties");
    let mut l = Loadouts::new();
    assert!(l.add(LoadoutSlot::Save1, "mod one"));
    assert!(!l.add(LoadoutSlot::Save1, "mod one"));
    l.add(LoadoutSlot::Save1, "mod_two");
    assert!(l.move_by(LoadoutSlot::Save1, "mod_two", -1));
    l.save(&path).unwrap();
    let back = Loadouts::load(&path);
    assert_eq!(back.get(LoadoutSlot::Save1), ["mod_two", "mod one"]);
    let write = write_mod_order(&dir, &["a".into(), "b".into()]).unwrap();
    let order = write.path.clone();
    assert!(write.removed.is_empty() && write.backup.is_none());
    assert_eq!(std::fs::read_to_string(&order).unwrap(), "a\nb\n");
    // Whitelist semantics: entries outside the loadout are
    // removed (named), comments survive, previous file backed up.
    std::fs::write(&order, "# my order\nworkshop_mod\na # keep me\n").unwrap();
    let write = write_mod_order(&dir, &["b".into(), "a".into()]).unwrap();
    assert_eq!(write.removed, ["workshop_mod"]);
    assert_eq!(
        std::fs::read_to_string(&order).unwrap(),
        "# my order\nb\na # keep me\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("mod_order.txt.bak")).unwrap(),
        "# my order\nworkshop_mod\na # keep me\n"
    );
    assert!(write.backup.is_some());
    // Case-insensitive identity: "A" in the file is the loadout's
    // "a", not a removal; duplicate loadout ids write once.
    std::fs::write(&order, "A\nghost\n").unwrap();
    let write = write_mod_order(&dir, &["a".into(), "a".into()]).unwrap();
    assert_eq!(write.removed, ["ghost"]);
    assert_eq!(std::fs::read_to_string(&order).unwrap(), "a\n");
    // install enables only when the file exists
    enable_in_mod_order(&dir, "new_mod").unwrap();
    assert!(std::fs::read_to_string(&order)
        .unwrap()
        .ends_with("new_mod\n"));
    // Empty loadout = empty whitelist (nothing enabled), not
    // deletion (alphabetical = everything enabled).
    let write = write_mod_order(&dir, &[]).unwrap();
    assert_eq!(write.removed, ["a", "new_mod"]);
    assert_eq!(std::fs::read_to_string(&order).unwrap(), "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trash_and_backup_and_starting() {
    let dir = temp("trash");
    let mods = dir.join("Mods");
    let mod_dir = mods.join("my_mod");
    std::fs::create_dir_all(mod_dir.join("Data/_stage")).unwrap();
    std::fs::write(mod_dir.join("mod.manifest"), "<kcd_mod/>").unwrap();
    std::fs::write(mod_dir.join("Data/my_mod.pak"), "pak").unwrap();
    std::fs::write(mod_dir.join("Data/_stage/x.pak"), "stage").unwrap();
    std::fs::create_dir_all(mod_dir.join("Data/_STAGE")).unwrap();
    std::fs::write(mod_dir.join("Data/_STAGE/y.pak"), "stage").unwrap();
    // Shipped pak whose name merely contains _stage.
    std::fs::write(mod_dir.join("Data/x_stage.pak"), "pak").unwrap();
    let backups = dir.join("Backups");
    let made = export_backup(&mod_dir, &backups, "../../evil", 5)
        .unwrap()
        .unwrap();
    assert!(made.join("mod.manifest").exists());
    assert!(made.join("Data/my_mod.pak").exists());
    assert!(!made.join("Data/_stage/x.pak").exists());
    assert!(!made.join("Data/_STAGE/y.pak").exists());
    assert!(made.join("Data/x_stage.pak").exists());
    assert!(made.starts_with(&backups));
    starting_inventory_write(&mod_dir, &["sword".into(), "apple".into(), "sword".into()]).unwrap();
    assert_eq!(starting_inventory_read(&mod_dir), ["apple", "sword"]);
    let xml = starting_inventory_xml(&["b".into(), "a".into()]).unwrap();
    assert!(xml.contains("inventory_player_henry"));
    let trash = dir.join("Trash");
    let moved = trash_move(&mods, &mod_dir, &trash).unwrap();
    assert!(!mod_dir.exists());
    assert_eq!(trash_original_name(&moved), "my_mod");
    trash_restore(&moved, &mods).unwrap();
    assert!(mod_dir.exists());
    // refuses nested / outside
    trash_move(&mods, &mod_dir.join("Data"), &trash).unwrap_err();
    trash_move(&mods, &dir, &trash).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn trash_symlink_refused() {
    use std::os::unix::fs::symlink;
    let dir = temp("trash-symlink");
    let mods = dir.join("Mods");
    let outside = dir.join("outside");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    // A symlinked mod folder cannot be trashed, and a
    // symlinked Trash entry cannot be restored into Mods/.
    symlink(&outside, mods.join("evil_mod")).unwrap();
    let trash = dir.join("Trash");
    trash_move(&mods, &mods.join("evil_mod"), &trash).unwrap_err();
    std::fs::create_dir_all(&trash).unwrap();
    symlink(&outside, trash.join("evil_mod_20260101-000000")).unwrap();
    trash_restore(&trash.join("evil_mod_20260101-000000"), &mods).unwrap_err();
    assert!(trash_list(&trash).is_empty(), "link not listed as a folder");
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "secret"
    );
    // Inner symlink: rename-based trash keeps the link as a
    // link inside Trash; deleting the trash entry unlinks it
    // without touching the target.
    let mod_dir = mods.join("my_mod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    symlink(outside.join("secret.txt"), mod_dir.join("link.txt")).unwrap();
    let moved = trash_move(&mods, &mod_dir, &trash).unwrap();
    assert!(moved
        .join("link.txt")
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
    crate::pak::delete_recursively(&moved).unwrap();
    assert!(outside.join("secret.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn backup_through_symlinked_root_refused() {
    use std::os::unix::fs::symlink;
    let dir = temp("backup-symlink");
    let mod_dir = dir.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(mod_dir.join("Data/data.pak"), b"pak").unwrap();
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let backups = dir.join("Backups");
    std::fs::create_dir_all(&backups).unwrap();
    symlink(&outside, backups.join("my_mod")).unwrap();
    export_backup(&mod_dir, &backups, "my_mod", 5).unwrap_err();
    // Nothing was copied through the link.
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validators() {
    let dir = temp("validators");
    assert_eq!(game_dir_problems(dir.to_str().unwrap()).len(), 3);
    std::fs::create_dir_all(dir.join("Data")).unwrap();
    std::fs::create_dir_all(dir.join("Localization")).unwrap();
    assert_eq!(
        game_dir_problems(dir.to_str().unwrap()),
        ["ui_gamedir_no_tables"]
    );
    std::fs::write(dir.join("Data/Tables.pak"), "x").unwrap();
    assert!(game_dir_problems(dir.to_str().unwrap()).is_empty());
    assert_eq!(
        author_name_problem(" Henry ").as_deref(),
        Some("ui_name_henry")
    );
    assert_eq!(
        author_name_problem("xRadzigx").as_deref(),
        Some("ui_name_radzig")
    );
    assert!(author_name_problem("nukuhack").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mod_order_preset_orders_ticked_and_names_the_rest() {
    let rows: Vec<(String, String)> = [
        ("mod_a", "mod_a"),
        ("mod_b", "B Folder"),
        ("mod_c", "mod_c"),
        ("mod_d", "mod_d"),
    ]
    .into_iter()
    .map(|(id, folder)| (id.to_owned(), folder.to_owned()))
    .collect();
    // File order wins for ticked mods (folder-name and
    // case-insensitive matches included); an unticked
    // listed mod is whitelist-disabled, not missing; a
    // listed name matching nothing is warned by name;
    // ticked-but-unlisted appends alphabetically.
    let parsed = parse_mod_order("b folder\nmod_d\nghost_mod\nmod_a\n");
    let selected = vec!["mod_c".to_owned(), "mod_a".to_owned(), "mod_b".to_owned()];
    let preset = mod_order_preset(&selected, &rows, &parsed);
    assert_eq!(preset.order, ["mod_b", "mod_a", "mod_c"]);
    assert_eq!(preset.listed, 2);
    assert!(
        preset
            .warnings
            .iter()
            .any(|w| w.contains("ghost_mod") && w.contains("no installed mod")),
        "{:?}",
        preset.warnings
    );
    assert!(
        preset
            .warnings
            .iter()
            .any(|w| w.contains("mod_c") && w.contains("appended")),
        "{:?}",
        preset.warnings
    );
    // Nothing ticked: order stays empty, missing still named.
    let empty = mod_order_preset(&[], &rows, &parsed);
    assert!(empty.order.is_empty());
    assert_eq!(empty.listed, 0);
    // Parser warnings (duplicate, ;;) ride through.
    let dup = parse_mod_order("mod_a\nmod_a\n;; note\n");
    let preset = mod_order_preset(&selected, &rows, &dup);
    assert_eq!(preset.order.first().map(String::as_str), Some("mod_a"));
    assert!(preset.warnings.iter().any(|w| w.contains("duplicate")));
    assert!(preset.warnings.iter().any(|w| w.contains(";;")));
}

#[test]
fn enabled_mod_warning_threshold_and_wording() {
    assert!(enabled_mod_warning(0).is_none());
    assert!(enabled_mod_warning(ENABLED_MOD_WARN_THRESHOLD - 1).is_none());
    let warning = enabled_mod_warning(ENABLED_MOD_WARN_THRESHOLD).unwrap();
    assert!(warning.contains("120 enabled mods"), "{warning}");
    assert!(warning.contains("128"), "{warning}");
    assert!(warning.contains("Nothing is blocked"), "{warning}");
    assert_eq!(ENABLED_MOD_WARN_THRESHOLD, 120);
}
