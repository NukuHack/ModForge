//! Tests for `archive` (split out of `archive.rs` for readability).

use super::*;
use std::io::Write as _;

use crate::util::temp_dir as temp;

#[test]
fn rar_subprocess_failure_is_clean_error() {
    let dir = temp("rar-subprocess");
    let archive = dir.join("x.rar");
    std::fs::write(&archive, b"Rar!\x1a\x07\x01\x00junk").unwrap();
    // Missing extractor binary: clean error, no panic.
    let err = extract_rar_subprocess(&dir.join("no-such-exe"), &archive, &dir)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Cannot start RAR extractor"), "{err}");
    // In-process on a truncated RAR must not panic (UnRAR
    // treats it as an empty archive).
    let _ = extract_rar_to_staging(&archive, &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn archive_rar_seed_installs() {
    // The committed fuzz corpus RAR seed (hand-built stored
    // RAR4, scripts/make-fuzz-seeds.py) must be a valid RAR
    // our own extractor installs — otherwise the fuzz target
    // never reaches the unrar paths. First seed byte is the
    // fuzz target's format selector.
    let seed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/archive_install/seed-rar");
    let bytes = std::fs::read(&seed).expect("committed RAR seed");
    assert_eq!(bytes.first(), Some(&4), "rar selector byte");
    let dir = temp("archive-rar-seed");
    let mods = dir.join("Mods");
    let rar = dir.join("seed.rar");
    std::fs::write(&rar, &bytes[1..]).unwrap();
    let outcome = install_archive(&rar, &mods).expect("seed RAR installs");
    assert_eq!(outcome.placed, ["seed_mod"]);
    assert!(mods
        .join("seed_mod/Data/Scripts/Mods/seed_mod.lua")
        .is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

fn make_zip(path: &Path, entries: &[(&str, &str)]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

const MANIFEST: &str = "<kcd_mod><info><modid>cool_mod</modid><name>Cool</name></info></kcd_mod>";

#[test]
fn install_zip_wrapper_and_root() {
    let dir = temp("archive");
    let mods = dir.join("Mods");
    let zip = dir.join("cool.zip");
    make_zip(
        &zip,
        &[
            ("wrapper/mod.manifest", MANIFEST),
            ("wrapper/Data/x.pak", "pak"),
        ],
    );
    // folder is the modid, not the wrapper folder name
    assert_eq!(install_archive(&zip, &mods).unwrap().placed, ["cool_mod"]);
    assert!(mods.join("cool_mod/Data/x.pak").exists());
    // reinstall replaces instead of merging: stale files disappear
    let zip2 = dir.join("whatever.zip");
    make_zip(&zip2, &[("Mod.manifest", MANIFEST)]);
    assert_eq!(install_archive(&zip2, &mods).unwrap().placed, ["cool_mod"]);
    assert!(!mods.join("cool_mod/Data/x.pak").exists());
    assert!(mods.join("cool_mod/mod.manifest").exists());
    // staging cleaned
    assert!(!std::fs::read_dir(&mods).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".install")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_swap_rollback_at_every_rename() {
    // Fault injection through the rename seam: two mods,
    // both replacing existing installs. Rename sequence:
    // dest_a->backup, staged_a->dest_a, dest_b->backup,
    // staged_b->dest_b, then rollback renames. Failing any
    // swap rename must restore both previous installs and
    // leave no staged/backup dirs behind.
    for fail_at in 1..=4usize {
        let dir = temp(&format!("archive-swap-fail-{fail_at}"));
        let mods = dir.join("Mods");
        let mut plans = Vec::new();
        let mut staged = Vec::new();
        for name in ["mod_a", "mod_b"] {
            std::fs::create_dir_all(mods.join(name)).unwrap();
            std::fs::write(mods.join(name).join("version.txt"), "old").unwrap();
            let fresh = mods.join(format!(".install-new-{name}"));
            std::fs::create_dir_all(&fresh).unwrap();
            std::fs::write(fresh.join("version.txt"), "new").unwrap();
            plans.push(PlannedInstall {
                root: fresh.clone(),
                folder: name.to_owned(),
                dest: mods.join(name),
                manifest_path: None,
            });
            staged.push(fresh);
        }
        let mut calls = 0usize;
        let err = swap_planned(&plans, &staged, &mods, &mut |from, to| {
            calls += 1;
            if calls == fail_at {
                return Err(std::io::Error::other("injected rename failure"));
            }
            std::fs::rename(from, to)
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("install failed while placing"), "{err}");
        for name in ["mod_a", "mod_b"] {
            assert_eq!(
                std::fs::read_to_string(mods.join(name).join("version.txt")).unwrap(),
                "old",
                "fail_at={fail_at}: {name} previous install restored"
            );
        }
        let leftovers: Vec<String> = std::fs::read_dir(&mods)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.starts_with(".install"))
            .collect();
        assert!(leftovers.is_empty(), "fail_at={fail_at}: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn install_swap_rollback_failure_names_backup() {
    // The swap fails AND the rollback rename fails: the
    // error must name where the previous install's backup
    // was left, and that backup must actually be there.
    let dir = temp("archive-swap-rollback-fail");
    let mods = dir.join("Mods");
    std::fs::create_dir_all(mods.join("mod_a")).unwrap();
    std::fs::write(mods.join("mod_a/version.txt"), "old").unwrap();
    let fresh = mods.join(".install-new-a");
    std::fs::create_dir_all(&fresh).unwrap();
    std::fs::write(fresh.join("version.txt"), "new").unwrap();
    let plans = vec![PlannedInstall {
        root: fresh.clone(),
        folder: "mod_a".to_owned(),
        dest: mods.join("mod_a"),
        manifest_path: None,
    }];
    let mut calls = 0usize;
    let err = swap_planned(&plans, &[fresh], &mods, &mut |from, to| {
        calls += 1;
        // 1: dest->backup ok, 2: staged->dest fails,
        // 3: rollback backup->dest fails too.
        if calls >= 2 {
            return Err(std::io::Error::other("injected rename failure"));
        }
        std::fs::rename(from, to)
    })
    .unwrap_err()
    .to_string();
    assert!(err.contains("could not restore previous mod_a"), "{err}");
    assert!(err.contains("backup left at"), "{err}");
    let backups: Vec<_> = std::fs::read_dir(&mods)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".install-old-"))
        })
        .collect();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(
        std::fs::read_to_string(backups[0].join("version.txt")).unwrap(),
        "old",
        "backup holds the previous install"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_same_modid_roots_refused_before_placing() {
    let dir = temp("archive-same-modid");
    let mods = dir.join("Mods");
    // A previous install that must survive the refusal.
    std::fs::create_dir_all(mods.join("cool_mod")).unwrap();
    std::fs::write(mods.join("cool_mod/keep.txt"), "old").unwrap();
    let zip = dir.join("two.zip");
    make_zip(
        &zip,
        &[
            ("one/mod.manifest", MANIFEST),
            ("one/Data/a.txt", "a"),
            ("two/mod.manifest", MANIFEST),
            ("two/Data/b.txt", "b"),
        ],
    );
    let err = install_archive(&zip, &mods).unwrap_err().to_string();
    assert!(err.contains("same destination"), "{err}");
    assert_eq!(
        std::fs::read_to_string(mods.join("cool_mod/keep.txt")).unwrap(),
        "old",
        "neither root placed over the previous install"
    );
    assert!(!mods.join("cool_mod/Data").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_multi_mod_places_and_enables_all() {
    let dir = temp("archive-multi");
    let mods = dir.join("Mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("mod_order.txt"), "existing_mod\n").unwrap();
    let other = "<kcd_mod><info><modid>other_mod</modid></info></kcd_mod>";
    let zip = dir.join("multi.zip");
    make_zip(
        &zip,
        &[
            ("cool/mod.manifest", MANIFEST),
            ("other/mod.manifest", other),
        ],
    );
    let outcome = install_archive(&zip, &mods).unwrap();
    assert_eq!(outcome.placed, ["cool_mod", "other_mod"]);
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    let order = std::fs::read_to_string(mods.join("mod_order.txt")).unwrap();
    assert_eq!(order, "existing_mod\ncool_mod\nother_mod\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_enable_failure_is_warning_not_silent() {
    let dir = temp("archive-enable-fail");
    let mods = dir.join("Mods");
    // mod_order.txt as a directory: enable must fail.
    std::fs::create_dir_all(mods.join("mod_order.txt")).unwrap();
    let zip = dir.join("cool.zip");
    make_zip(&zip, &[("cool_mod/mod.manifest", MANIFEST)]);
    let outcome = install_archive(&zip, &mods).unwrap();
    assert_eq!(outcome.placed, ["cool_mod"]);
    assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
    assert!(
        outcome.warnings[0].contains("installed but not enabled"),
        "{}",
        outcome.warnings[0]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn install_symlink_dest_blocks_whole_archive() {
    let dir = temp("archive-symlink-dest");
    let mods = dir.join("Mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), mods.join("other_mod")).unwrap();
    let other = "<kcd_mod><info><modid>other_mod</modid></info></kcd_mod>";
    let zip = dir.join("multi.zip");
    make_zip(
        &zip,
        &[
            ("cool/mod.manifest", MANIFEST),
            ("other/mod.manifest", other),
        ],
    );
    let err = install_archive(&zip, &mods).unwrap_err().to_string();
    assert!(err.contains("symlink"), "{err}");
    assert!(
        !mods.join("cool_mod").exists(),
        "first root must not be placed when a later dest is invalid"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_rejects() {
    let dir = temp("archive-reject");
    let mods = dir.join("Mods");
    let zip = dir.join("nomod.zip");
    make_zip(&zip, &[("readme.txt", "hi")]);
    assert!(install_archive(&zip, &mods)
        .unwrap_err()
        .to_string()
        .contains("mod.manifest"));
    let slip = dir.join("slip.zip");
    make_zip(&slip, &[("../evil/mod.manifest", MANIFEST)]);
    let err = install_archive(&slip, &mods).unwrap_err().to_string();
    assert!(err.contains("unsafe"), "{err}");
    assert!(!dir.join("evil").exists());
    let garbage = dir.join("g.zip");
    std::fs::write(&garbage, "not an archive").unwrap();
    install_archive(&garbage, &mods).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_tar_gz() {
    let dir = temp("archive-tar");
    let mods = dir.join("Mods");
    let path = dir.join("cool.tar.gz");
    {
        let file = std::fs::File::create(&path).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(MANIFEST.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, "cool_mod/mod.manifest", MANIFEST.as_bytes())
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    };
    assert_eq!(install_archive(&path, &mods).unwrap().placed, ["cool_mod"]);
    assert_eq!(archive_stem(Path::new("a.tar.gz")), "a");
    assert_eq!(archive_stem(Path::new("a.TGZ")), "a");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adversarial_zip_entries_rejected() {
    let dir = temp("archive-adv");
    let mods = dir.join("Mods");
    for (label, entries) in [
        ("backslash slip", vec![("..\\evil/mod.manifest", MANIFEST)]),
        ("absolute", vec![("/abs/mod.manifest", MANIFEST)]),
        ("drive", vec![("C:\\evil/mod.manifest", MANIFEST)]),
        ("drive relative", vec![("C:evil/mod.manifest", MANIFEST)]),
        (
            "case collision",
            vec![
                ("cool_mod/mod.manifest", MANIFEST),
                ("cool_mod/Data/A.txt", "a"),
                ("cool_mod/Data/a.txt", "b"),
            ],
        ),
        (
            "file dir collision",
            vec![
                ("cool_mod/mod.manifest", MANIFEST),
                ("cool_mod/Data", "file"),
                ("cool_mod/data/x.txt", "x"),
            ],
        ),
    ] {
        let zip = dir.join(format!("{label}.zip"));
        make_zip(&zip, &entries);
        let err = install_archive(&zip, &mods).expect_err(label).to_string();
        assert!(
            err.contains("unsafe") || err.contains("colliding") || err.contains("mod.manifest"),
            "{label}: {err}"
        );
        assert!(!dir.join("evil").exists(), "{label} escaped");
        assert!(!mods.join("cool_mod").exists(), "{label} installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zip_symlink_entry_skipped_not_linked() {
    let dir = temp("archive-symlink");
    let mods = dir.join("Mods");
    let zip_path = dir.join("link.zip");
    let _zip_file = {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("cool_mod/mod.manifest", opts).unwrap();
        zip.write_all(MANIFEST.as_bytes()).unwrap();
        zip.add_symlink("cool_mod/Data/evil", "/etc/passwd", opts)
            .unwrap();
        zip.finish().unwrap()
    };
    assert_eq!(
        install_archive(&zip_path, &mods).unwrap().placed,
        ["cool_mod"]
    );
    // Platform-independent: `add_symlink` only sets the unix
    // mode bits in the zip header (no OS link is created), and
    // the assertion is absence — neither a link nor a regular
    // file with the target path as content, on any OS.
    let link = mods.join("cool_mod/Data/evil");
    assert!(
        link.symlink_metadata().is_err(),
        "symlink entry must not be materialized at all"
    );
    assert!(!link.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tar_link_entries_skipped_and_slip_rejected() {
    let dir = temp("archive-tar-adv");
    let mods = dir.join("Mods");
    let make_tar = |path: &Path, entries: &[(&str, tar::EntryType, &str)]| {
        let file = std::fs::File::create(path).unwrap();
        let mut tar = tar::Builder::new(file);
        for (name, kind, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            if *kind == tar::EntryType::Symlink || *kind == tar::EntryType::Link {
                header.set_link_name("/etc/passwd").unwrap();
                header.set_size(0);
                tar.append_data(&mut header, name, std::io::empty())
                    .unwrap();
            } else if name.contains("..") {
                // Builder::append_data refuses `..` paths; write
                // the raw header name like a hostile archive would.
                header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
                header.set_cksum();
                tar.append(&header, data.as_bytes()).unwrap();
            } else {
                tar.append_data(&mut header, name, data.as_bytes()).unwrap();
            }
        }
        tar.finish().unwrap();
    };
    let links = dir.join("links.tar");
    make_tar(
        &links,
        &[
            ("cool_mod/mod.manifest", tar::EntryType::Regular, MANIFEST),
            ("cool_mod/Data/sym", tar::EntryType::Symlink, ""),
            ("cool_mod/Data/hard", tar::EntryType::Link, ""),
        ],
    );
    assert_eq!(install_archive(&links, &mods).unwrap().placed, ["cool_mod"]);
    mods.join("cool_mod/Data/sym")
        .symlink_metadata()
        .unwrap_err();
    mods.join("cool_mod/Data/hard")
        .symlink_metadata()
        .unwrap_err();
    // Exact duplicate entries (zip reader dedupes names, tar
    // does not): second claim must be rejected, not overwrite.
    let dup = dir.join("dup.tar");
    make_tar(
        &dup,
        &[
            ("cool_mod/mod.manifest", tar::EntryType::Regular, MANIFEST),
            ("cool_mod/Data/A.txt", tar::EntryType::Regular, "a"),
            ("cool_mod/Data/a.txt", tar::EntryType::Regular, "b"),
        ],
    );
    let err = install_archive(&dup, &mods).unwrap_err().to_string();
    assert!(err.contains("colliding"), "{err}");
    let slip = dir.join("slip.tar");
    make_tar(
        &slip,
        &[("../evil/mod.manifest", tar::EntryType::Regular, MANIFEST)],
    );
    install_archive(&slip, &mods).unwrap_err();
    assert!(!dir.join("evil").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guard_declared_size_precheck() {
    let mut guard = Guard::default();
    guard.check_declared(MAX_ENTRY_EXPANDED).unwrap();
    // Per-entry cap fires even with the whole budget free.
    assert!(guard.check_declared(MAX_ENTRY_EXPANDED + 1).is_err());
    guard.bytes = MAX_EXPANDED - 10;
    guard.check_declared(10).unwrap();
    assert!(guard.check_declared(11).is_err());
    assert!(guard.check_declared(u64::MAX).is_err());
}

#[test]
fn guard_record_actual_deletes_on_overflow() {
    let dir = temp("archive-record-actual");
    let target = dir.join("big.pak");
    std::fs::write(&target, "small on disk, lying header").unwrap();
    let mut guard = Guard::default();
    guard.record_actual(&target, 5).unwrap();
    assert!(target.exists());
    // Actual size past the per-entry cap: file deleted.
    let err = guard
        .record_actual(&target, MAX_ENTRY_EXPANDED + 1)
        .unwrap_err()
        .to_string();
    assert!(err.contains("entry"), "{err}");
    assert!(!target.exists());
    // Total budget overflow also deletes.
    std::fs::write(&target, "x").unwrap();
    guard.bytes = MAX_EXPANDED;
    assert!(guard.record_actual(&target, 1).is_err());
    assert!(!target.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guard_write_reader_aborts_and_removes_partial() {
    let dir = temp("archive-write-reader");
    let target = dir.join("out.bin");
    let mut guard = Guard {
        bytes: MAX_EXPANDED - 4,
        ..Guard::default()
    };
    let data = vec![7u8; 1024];
    let err = guard
        .write_reader(&target, &mut data.as_slice())
        .unwrap_err()
        .to_string();
    assert!(err.contains("allowed size"), "{err}");
    assert!(!target.exists(), "partial file must be removed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn symlink_predicates() {
    // Unix modes: symlink / regular / dir / setgid regular.
    assert!(mode_is_symlink(0o120_777));
    assert!(!mode_is_symlink(0o100_644));
    assert!(!mode_is_symlink(0o040_755));
    assert!(!mode_is_symlink(0o102_644)); // setgid regular file
                                          // 7z: mode in high half, reparse bit in low half.
    assert!(sevenz_is_symlink((0o120_777 << 16) | 0x8000));
    assert!(sevenz_is_symlink(REPARSE_POINT | 0x20));
    assert!(!sevenz_is_symlink((0o100_644 << 16) | 0x8000 | 0x20));
    assert!(!sevenz_is_symlink(0x20)); // plain DOS archive bit
    assert!(!sevenz_is_symlink(0));
    // RAR: unix mode, DOS attrs, and the setgid trap — bit
    // 0x400 in a unix mode is setgid, not a reparse point.
    assert!(rar_is_symlink(0o120_777));
    assert!(rar_is_symlink(REPARSE_POINT | 0x20));
    assert!(!rar_is_symlink(0o102_644));
    assert!(!rar_is_symlink(0o100_644));
    assert!(!rar_is_symlink(0x20));
    assert!(!rar_is_symlink(0));
}

#[test]
fn collision_key_normalizes_windows_aliases() {
    assert_eq!(collision_key("Data/A.txt"), "data/a.txt");
    assert_eq!(collision_key("Data/a.txt/"), "data/a.txt");
    assert_eq!(collision_key("a./b"), collision_key("a/b"));
    assert_eq!(collision_key("a /b "), collision_key("A/B"));
    assert_eq!(collision_key("x.../y.."), "x/y");
    assert_ne!(collision_key("a/b"), collision_key("a/c"));
    // A part trimming to empty still occupies a component
    // (ASCII fast path must match the general path here).
    assert_eq!(collision_key(".../b"), "/b");
    assert_eq!(collision_key("a/.../b"), "a//b");
    assert_eq!(collision_key(".../../b"), "b");
}

#[test]
fn collision_key_resolves_dot_components() {
    assert_eq!(
        collision_key("mod/Data/./a.txt"),
        collision_key("mod/Data/a.txt")
    );
    assert_eq!(
        collision_key("mod/Data//a.txt"),
        collision_key("mod/Data/a.txt")
    );
    assert_eq!(
        collision_key("mod/x/../Data/a.txt"),
        collision_key("mod/Data/a.txt")
    );
}

#[test]
fn collision_key_nfc_nfd() {
    // Precomposed é (NFC) vs e + combining acute (NFD): same
    // file on APFS, must collide. Same for Å and a Hangul
    // syllable vs its jamo decomposition.
    assert_eq!(
        collision_key("Data/caf\u{e9}.txt"),
        collision_key("Data/cafe\u{301}.txt")
    );
    assert_eq!(collision_key("\u{c5}.txt"), collision_key("A\u{30a}.txt"));
    assert_eq!(
        collision_key("\u{ac00}.txt"),
        collision_key("\u{1100}\u{1161}.txt")
    );
    // Case folding still applies after normalization.
    assert_eq!(
        collision_key("CAF\u{c9}.TXT"),
        collision_key("cafe\u{301}.txt")
    );
    assert_ne!(collision_key("caf\u{e9}.txt"), collision_key("cafe.txt"));
}

#[test]
fn install_zip_nfc_collision_rejected() {
    let dir = temp("archive-nfc-collision");
    let mods = dir.join("Mods");
    let zip = dir.join("nfc.zip");
    make_zip(
        &zip,
        &[
            ("cool_mod/mod.manifest", MANIFEST),
            ("cool_mod/Data/caf\u{e9}.txt", "nfc"),
            ("cool_mod/Data/cafe\u{301}.txt", "nfd"),
        ],
    );
    let err = install_archive(&zip, &mods).unwrap_err().to_string();
    assert!(err.contains("colliding"), "{err}");
    assert!(!mods.join("cool_mod").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guard_rejects_windows_names() {
    let dir = temp("archive-win-names");
    for name in [
        "cool_mod/CON",
        "cool_mod/con.txt",
        "cool_mod/NUL.pak",
        "cool_mod/com1",
        "cool_mod/LPT9.txt",
        "cool_mod/aux/Data/x.txt",
        "cool_mod/Data/trailing.",
        "cool_mod/Data/trailing ",
        "cool_mod/Data./x.txt",
    ] {
        let mut guard = Guard::default();
        let err = guard.entry(name, &dir).unwrap_err().to_string();
        assert!(err.contains("unsafe"), "{name}: {err}");
    }
    // Lookalikes that are fine on Windows stay allowed.
    let mut guard = Guard::default();
    assert!(guard.entry("cool_mod/console.txt", &dir).unwrap().is_some());
    assert!(guard.entry("cool_mod/com10.txt", &dir).unwrap().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

fn make_7z(path: &Path, entries: &[(&str, &str, Option<u32>)]) {
    let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
    writer.set_encrypt_header(false);
    for (name, data, attrs) in entries {
        let mut entry = sevenz_rust2::ArchiveEntry::new_file(name);
        if let Some(attrs) = attrs {
            entry.has_windows_attributes = true;
            entry.windows_attributes = *attrs;
        }
        writer
            .push_archive_entry(entry, Some(std::io::Cursor::new(data.as_bytes())))
            .unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn install_7z_and_symlink_skipped() {
    let dir = temp("archive-7z");
    let mods = dir.join("Mods");
    let path = dir.join("cool.7z");
    make_7z(
        &path,
        &[
            ("cool_mod/mod.manifest", MANIFEST, None),
            ("cool_mod/Data/x.pak", "pak", None),
            // Unix symlink mode in the high half of the attrs.
            (
                "cool_mod/Data/evil",
                "/etc/passwd",
                Some((0o120_777 << 16) | 0x8000),
            ),
            // Windows reparse point.
            (
                "cool_mod/Data/evil2",
                "C:\\Windows",
                Some(REPARSE_POINT | 0x20),
            ),
        ],
    );
    assert_eq!(install_archive(&path, &mods).unwrap().placed, ["cool_mod"]);
    assert!(mods.join("cool_mod/Data/x.pak").exists());
    mods.join("cool_mod/Data/evil")
        .symlink_metadata()
        .unwrap_err();
    mods.join("cool_mod/Data/evil2")
        .symlink_metadata()
        .unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_7z_case_collision_rejected() {
    let dir = temp("archive-7z-collision");
    let mods = dir.join("Mods");
    let path = dir.join("collision.7z");
    make_7z(
        &path,
        &[
            ("cool_mod/mod.manifest", MANIFEST, None),
            ("cool_mod/Data/A.txt", "a", None),
            ("cool_mod/Data/a.txt", "b", None),
        ],
    );
    let err = install_archive(&path, &mods).unwrap_err().to_string();
    assert!(err.contains("colliding"), "{err}");
    assert!(!mods.join("cool_mod").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ratio_guard_boundaries_and_zip_bomb_rejected() {
    assert!(!ratio_exceeded(RATIO_MIN_EXPANDED, 1), "at floor: allowed");
    assert!(ratio_exceeded(RATIO_MIN_EXPANDED + 1, 1));
    assert!(
        !ratio_exceeded(100 * 1024 * 1024, 2 * 1024 * 1024),
        "50:1 legit"
    );
    assert!(ratio_exceeded(100 * 1024 * 1024, 512 * 1024), "200:1 bomb");
    // Real zip: 70 MiB of zeros deflates to ~70 KiB.
    let dir = temp("archive-bomb");
    let mods = dir.join("Mods");
    let zip_path = dir.join("bomb.zip");
    let _zip_file = {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("cool_mod/mod.manifest", opts).unwrap();
        zip.write_all(MANIFEST.as_bytes()).unwrap();
        zip.start_file("cool_mod/Data/big.bin", opts).unwrap();
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..70 {
            zip.write_all(&zeros).unwrap();
        }
        zip.finish().unwrap()
    };
    let err = install_archive(&zip_path, &mods).unwrap_err().to_string();
    assert!(err.contains("zip-bomb"), "{err}");
    assert!(!mods.join("cool_mod").exists(), "nothing placed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn symlink_dir_then_file_stays_contained() {
    // A symlink dir entry followed by a file under it: the
    // link is skipped, the file lands in a real directory.
    let dir = temp("archive-linkdir");
    let mods = dir.join("Mods");
    let zip_path = dir.join("link.zip");
    let _zip_file = {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.add_symlink("cool_mod/Data/link", "/etc", opts).unwrap();
        zip.start_file("cool_mod/mod.manifest", opts).unwrap();
        zip.write_all(MANIFEST.as_bytes()).unwrap();
        zip.start_file("cool_mod/Data/link/evil.txt", opts).unwrap();
        zip.write_all(b"contained").unwrap();
        zip.finish().unwrap()
    };
    assert_eq!(
        install_archive(&zip_path, &mods).unwrap().placed,
        ["cool_mod"]
    );
    let link = mods.join("cool_mod/Data/link");
    assert!(!link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(
        std::fs::read_to_string(link.join("evil.txt")).unwrap(),
        "contained"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_reader_is_atomic_on_failure() {
    struct FailAfter(usize);
    impl Read for FailAfter {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Err(std::io::Error::other("boom"));
            }
            let n = self.0.min(buf.len());
            buf[..n].fill(b'x');
            self.0 -= n;
            Ok(n)
        }
    }
    let dir = temp("archive-atomic");
    let target = dir.join("sub/file.bin");
    let mut guard = Guard::default();
    guard.write_reader(&target, &mut FailAfter(10)).unwrap_err();
    assert!(!target.exists(), "no partial target");
    assert!(
        !std::fs::read_dir(dir.join("sub")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("modforge-part")),
        "no temp leftover"
    );
    guard
        .write_reader(&target, &mut std::io::Cursor::new(b"done".to_vec()))
        .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"done");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_install_dirs_cleaned_backups_kept() {
    let dir = temp("archive-orphans");
    for name in [
        ".install-0123456789ab",
        ".install-new-0123456789ab",
        ".install-old-0123456789ab",
        ".install-notes",
        "cool_mod",
    ] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    // Fresh dirs survive a day threshold; a zero threshold
    // (everything stale) still keeps backups and real mods.
    cleanup_stale_install_dirs(&dir, std::time::Duration::from_secs(24 * 60 * 60));
    assert!(dir.join(".install-0123456789ab").exists());
    cleanup_stale_install_dirs(&dir, std::time::Duration::ZERO);
    assert!(!dir.join(".install-0123456789ab").exists());
    assert!(!dir.join(".install-new-0123456789ab").exists());
    assert!(
        dir.join(".install-old-0123456789ab").exists(),
        "backup kept"
    );
    assert!(dir.join(".install-notes").exists(), "user folder kept");
    assert!(dir.join("cool_mod").exists());
    assert!(mode_is_nonregular(0o010_644), "FIFO");
    assert!(mode_is_nonregular(0o020_644), "char device");
    assert!(!mode_is_nonregular(0o100_644), "regular");
    assert!(!mode_is_nonregular(0o040_755), "dir");
    assert!(!mode_is_nonregular(0), "unknown stays regular");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `(inner path, contents)` of a written pak, in pak order.
fn pak_contents(path: &Path) -> Vec<(String, Vec<u8>)> {
    crate::pak::read_entries(path)
        .unwrap()
        .into_iter()
        .map(|e| (e.name, e.data))
        .collect()
}

fn no_repack_leftovers(dir: &Path) {
    assert!(
        !std::fs::read_dir(dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".modforge-repack")),
        "staging/temp left behind in {}",
        dir.display()
    );
}

#[test]
fn repack_zip_to_pak_verbatim_paths_and_stored_ogg() {
    let dir = temp("repack-zip");
    let zip = dir.join("mod.zip");
    // Lowercase libs/tables: canonical pak writing would
    // rewrite the casing, re-pack must preserve it exactly.
    make_zip(
        &zip,
        &[
            ("libs/tables/item__x.xml", "<x>1</x>"),
            ("Sounds/voice.ogg", "OggS-fake-audio"),
            ("readme.txt", "hi"),
        ],
    );
    let input_before = std::fs::read(&zip).unwrap();
    let plan = repack_plan(&zip).unwrap();
    assert!(!plan.input_is_pak && !plan.needs_choice);
    assert_eq!(plan.output, dir.join("mod.pak"));

    let report = repack_archive(&zip, None, &RarExtractor::InProcess).unwrap();
    assert_eq!(report.output, dir.join("mod.pak"));
    assert_eq!(report.backup, None);
    assert_eq!(report.entries, 3);
    assert_eq!(report.input_bytes, input_before.len() as u64);
    assert_eq!(
        report.output_bytes,
        std::fs::metadata(&report.output).unwrap().len()
    );
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(
        std::fs::read(&zip).unwrap(),
        input_before,
        "input untouched"
    );
    assert_eq!(
        pak_contents(&report.output),
        [
            ("Sounds/voice.ogg".to_owned(), b"OggS-fake-audio".to_vec()),
            ("libs/tables/item__x.xml".to_owned(), b"<x>1</x>".to_vec()),
            ("readme.txt".to_owned(), b"hi".to_vec()),
        ],
        "sorted, inner paths and contents byte-identical"
    );
    // Compression guidelines: streaming media stored, the
    // rest deflated.
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&report.output).unwrap()).unwrap();
    assert_eq!(
        archive.by_name("Sounds/voice.ogg").unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    assert_eq!(
        archive
            .by_name("libs/tables/item__x.xml")
            .unwrap()
            .compression(),
        zip::CompressionMethod::Deflated
    );
    no_repack_leftovers(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repack_pak_backup_replace_and_suffixed_flows() {
    let dir = temp("repack-pak");
    let pak = dir.join("x.pak");
    make_zip(&pak, &[("Libs/Tables/a.xml", "<a/>"), ("b.txt", "b")]);
    let original = std::fs::read(&pak).unwrap();

    let plan = repack_plan(&pak).unwrap();
    assert!(plan.input_is_pak && plan.needs_choice);
    assert_eq!(plan.output, pak);
    assert_eq!(plan.backup, dir.join("x.pak.bak"));
    assert_eq!(plan.suffixed_output, dir.join("x_repacked.pak"));

    // No choice: refused, original untouched.
    let err = repack_archive(&pak, None, &RarExtractor::InProcess)
        .unwrap_err()
        .to_string();
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(std::fs::read(&pak).unwrap(), original);

    // Backup: old pak renamed to .pak.bak byte-identically,
    // new pak in its place with the same contents.
    let report = repack_archive(
        &pak,
        Some(RepackChoice::BackupExisting),
        &RarExtractor::InProcess,
    )
    .unwrap();
    assert_eq!(report.output, pak);
    assert_eq!(report.backup, Some(dir.join("x.pak.bak")));
    assert_eq!(std::fs::read(dir.join("x.pak.bak")).unwrap(), original);
    assert_eq!(
        pak_contents(&pak),
        [
            ("Libs/Tables/a.xml".to_owned(), b"<a/>".to_vec()),
            ("b.txt".to_owned(), b"b".to_vec()),
        ]
    );
    let repacked = std::fs::read(&pak).unwrap();

    // Backup again would overwrite the .bak: refused.
    let err = repack_archive(
        &pak,
        Some(RepackChoice::BackupExisting),
        &RarExtractor::InProcess,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(std::fs::read(&pak).unwrap(), repacked);
    assert_eq!(std::fs::read(dir.join("x.pak.bak")).unwrap(), original);

    // Replace in place: .bak untouched.
    let report = repack_archive(
        &pak,
        Some(RepackChoice::ReplaceExisting),
        &RarExtractor::InProcess,
    )
    .unwrap();
    assert_eq!(report.backup, None);
    assert_eq!(std::fs::read(dir.join("x.pak.bak")).unwrap(), original);

    // Suffixed: original left alone, _repacked written;
    // a second suffixed run refuses to overwrite it.
    let before = std::fs::read(&pak).unwrap();
    let report =
        repack_archive(&pak, Some(RepackChoice::Suffixed), &RarExtractor::InProcess).unwrap();
    assert_eq!(report.output, dir.join("x_repacked.pak"));
    assert_eq!(std::fs::read(&pak).unwrap(), before);
    assert_eq!(pak_contents(&report.output).len(), 2);
    repack_archive(&pak, Some(RepackChoice::Suffixed), &RarExtractor::InProcess).unwrap_err();
    no_repack_leftovers(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repack_nonpak_collision_and_suffixed_without_collision() {
    let dir = temp("repack-collision");
    let zip = dir.join("a.zip");
    make_zip(&zip, &[("f.txt", "new")]);
    std::fs::write(dir.join("a.pak"), b"old-pak").unwrap();

    let plan = repack_plan(&zip).unwrap();
    assert!(!plan.input_is_pak && plan.needs_choice);
    repack_archive(&zip, None, &RarExtractor::InProcess).unwrap_err();
    assert_eq!(std::fs::read(dir.join("a.pak")).unwrap(), b"old-pak");

    // Backup renames the colliding pak, not the input.
    let report = repack_archive(
        &zip,
        Some(RepackChoice::BackupExisting),
        &RarExtractor::InProcess,
    )
    .unwrap();
    assert_eq!(std::fs::read(dir.join("a.pak.bak")).unwrap(), b"old-pak");
    assert_eq!(
        pak_contents(&report.output),
        [("f.txt".to_owned(), b"new".to_vec())]
    );
    assert!(zip.exists(), "input zip kept");

    // Suffixed is honored even without a collision.
    let zip2 = dir.join("b.zip");
    make_zip(&zip2, &[("g.txt", "g")]);
    let report = repack_archive(
        &zip2,
        Some(RepackChoice::Suffixed),
        &RarExtractor::InProcess,
    )
    .unwrap();
    assert_eq!(report.output, dir.join("b_repacked.pak"));
    assert!(!dir.join("b.pak").exists());
    no_repack_leftovers(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repack_unsafe_unsupported_and_colliding_rejected() {
    let dir = temp("repack-reject");
    // Zip-slip: rejected by the archive guard, nothing written.
    let slip = dir.join("slip.zip");
    make_zip(&slip, &[("../evil.txt", "x"), ("ok.txt", "y")]);
    let err = repack_archive(&slip, None, &RarExtractor::InProcess)
        .unwrap_err()
        .to_string();
    assert!(err.contains("unsafe"), "{err}");
    assert!(!dir.join("slip.pak").exists());
    assert!(!dir.join("evil.txt").exists());

    // Case-colliding entries would overwrite each other on
    // Windows/macOS: rejected, not silently merged.
    let collide = dir.join("collide.zip");
    make_zip(&collide, &[("A.txt", "a"), ("a.txt", "b")]);
    let err = repack_archive(&collide, None, &RarExtractor::InProcess)
        .unwrap_err()
        .to_string();
    assert!(err.contains("colliding"), "{err}");
    assert!(!dir.join("collide.pak").exists());

    // Unsupported/corrupt, including a .pak that is not a zip.
    for name in ["junk.7z", "fake.pak", "notes.txt"] {
        let path = dir.join(name);
        std::fs::write(&path, b"not an archive").unwrap();
        let err = repack_plan(&path).unwrap_err().to_string();
        assert!(err.contains("Unsupported"), "{name}: {err}");
    }
    let err = repack_plan(&dir.join("missing.zip"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("not found"), "{err}");
    no_repack_leftovers(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repack_7z_and_tar_gz_and_symlink_warning() {
    let dir = temp("repack-formats");
    let seven = dir.join("mod.7z");
    make_7z(
        &seven,
        &[
            ("Data/x.xml", "<x/>", None),
            ("Data/evil", "/etc/passwd", Some((0o120_777 << 16) | 0x8000)),
        ],
    );
    let report = repack_archive(&seven, None, &RarExtractor::InProcess).unwrap();
    assert_eq!(report.output, dir.join("mod.pak"));
    assert_eq!(
        pak_contents(&report.output),
        [("Data/x.xml".to_owned(), b"<x/>".to_vec())],
        "symlink entry not carried"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("skipped") && w.contains("evil")),
        "skipped symlink reported, not silent: {:?}",
        report.warnings
    );

    let targz = dir.join("bundle.tar.gz");
    {
        let file = std::fs::File::create(&targz).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o644);
        tar.append_data(&mut header, "inner/y.txt", &b"yy"[..])
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    };
    let report = repack_archive(&targz, None, &RarExtractor::InProcess).unwrap();
    assert_eq!(report.output, dir.join("bundle.pak"));
    assert_eq!(
        pak_contents(&report.output),
        [("inner/y.txt".to_owned(), b"yy".to_vec())]
    );
    no_repack_leftovers(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}
