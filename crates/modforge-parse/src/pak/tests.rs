//! Tests for `pak` (split out of `pak.rs` for readability).

use super::*;

#[test]
fn map_entries_counts_skipped_and_budget_parity() {
    let dir = crate::util::temp_dir("pak-map-counted");
    let pak = dir.join("x.pak");
    let entries: Vec<(String, Vec<u8>)> = (0..20)
        .map(|i| {
            (
                format!("Libs/Tables/t{i}.xml"),
                format!("<x>{i}</x>").into_bytes(),
            )
        })
        .collect();
    write_pak(&pak, &entries).unwrap();
    let (all, skipped) = map_entries_parallel(&pak, |_| true, |name, _| name.to_owned());
    assert_eq!((all.len(), skipped), (20, 0));
    // Sequential (budget 1) and parallel agree.
    let (one, skipped_one) =
        map_entries_parallel_budget(&pak, |_| true, |name, _| name.to_owned(), 1);
    assert_eq!(one, all);
    assert_eq!(skipped_one, 0);
    // Unopenable pak is one skipped, not a clean empty.
    let (none, skipped) = map_entries_parallel(
        &dir.join("missing.pak"),
        |_| true,
        |name, _| name.to_owned(),
    );
    assert!(none.is_empty());
    assert_eq!(skipped, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pack_unpack_round_trip() {
    let dir = crate::util::temp_dir("pak");
    let src = dir.join("src");
    std::fs::create_dir_all(src.join("Libs/Tables")).unwrap();
    std::fs::write(src.join("Libs/Tables/item__x.xml"), "<a/>").unwrap();
    std::fs::write(src.join("readme.txt"), "hi").unwrap();
    let pak = dir.join("out.pak");
    pack_folder(&src, &pak, |_| true).unwrap();
    assert!(is_zip_like(&pak));
    let names = entry_names(&pak).unwrap();
    assert_eq!(names, vec!["Libs/Tables/item__x.xml", "readme.txt"]);
    let dest = dir.join("dest");
    assert!(unpack_archive(&pak, &dest, |_| true, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(dest.join("readme.txt")).unwrap(),
        "hi"
    );
    assert!(safe_join(&dest, "../evil").is_none());
    assert!(safe_join(&dest, "/abs").is_some()); // leading slash stripped into dest
    let _ = std::fs::remove_dir_all(&dir);
}

/// Symlinks inside a mod folder must not let collect/copy/
/// delete/pack/unpack escape it, and a link loop must not
/// hang the walk.
#[cfg(unix)]
#[test]
fn symlinks_never_escape() {
    use std::os::unix::fs::symlink;
    let dir = crate::util::temp_dir("pak-symlinks");
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    let mod_dir = dir.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(mod_dir.join("mod.manifest"), "<kcd_mod/>").unwrap();
    std::fs::write(mod_dir.join("Data/real.txt"), "real").unwrap();
    symlink(outside.join("secret.txt"), mod_dir.join("Data/link.txt")).unwrap();
    symlink(&outside, mod_dir.join("Data/linkdir")).unwrap();
    symlink(&mod_dir, mod_dir.join("Data/loop")).unwrap();
    symlink(dir.join("missing"), mod_dir.join("Data/dangling")).unwrap();

    // collect: only real files, loop does not hang.
    let mut files = Vec::new();
    collect_files(&mod_dir, &mut files);
    let names: Vec<String> = files
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["real.txt", "mod.manifest"], "{files:?}");

    // copy: links skipped, outside content not pulled in.
    let dest = dir.join("copy");
    copy_tree(&mod_dir, &dest).unwrap();
    assert!(dest.join("Data/real.txt").exists());
    dest.join("Data/link.txt").symlink_metadata().unwrap_err();
    dest.join("Data/linkdir").symlink_metadata().unwrap_err();

    // copy into/through a symlinked dest is refused.
    let link_dest = dir.join("link-dest");
    symlink(&outside, &link_dest).unwrap();
    copy_tree(&mod_dir, &link_dest).unwrap_err();
    let dest2 = dir.join("copy2");
    std::fs::create_dir_all(&dest2).unwrap();
    symlink(&outside, dest2.join("Data")).unwrap();
    copy_tree(&mod_dir, &dest2).unwrap_err();
    assert!(!outside.join("real.txt").exists());

    // pack: no secret in the pak.
    let pak = dir.join("out.pak");
    pack_folder(&mod_dir, &pak, |_| true).unwrap();
    assert_eq!(
        entry_names(&pak).unwrap(),
        ["Data/real.txt", "mod.manifest"]
    );

    // unpack: a pre-existing symlinked dir in dest is not
    // written through.
    let unpack_dest = dir.join("unpack");
    std::fs::create_dir_all(&unpack_dest).unwrap();
    symlink(&outside, unpack_dest.join("Data")).unwrap();
    assert!(unpack_archive(&pak, &unpack_dest, |_| true, true).unwrap());
    assert!(!outside.join("real.txt").exists());
    assert!(unpack_dest.join("mod.manifest").exists());

    // delete: tree with links deletes links, outside intact;
    // deleting a link itself unlinks only the link.
    delete_recursively(&mod_dir).unwrap();
    assert!(!mod_dir.exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "secret"
    );
    let lone = dir.join("lone-link");
    symlink(&outside, &lone).unwrap();
    delete_recursively(&lone).unwrap();
    assert!(outside.join("secret.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Windows junction (no elevation needed, unlike dir
/// symlinks): collect must skip it, is_plain_dir must refuse
/// it, and delete_recursively must unlink the junction itself
/// without touching the target. Runs in the Windows CI job.
#[cfg(windows)]
#[test]
fn junction_never_escapes() {
    let dir = crate::util::temp_dir("pak-junction");
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    let mod_dir = dir.join("Mods/my_mod");
    std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
    std::fs::write(mod_dir.join("Data/real.txt"), "real").unwrap();
    let junction = mod_dir.join("Data/linkdir");
    // ComSpec is the documented cmd.exe path; bare "cmd"
    // failed to spawn on the Windows CI runner.
    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_owned());
    // cmd /C takes the rest of the command line verbatim;
    // separately-quoted args make mklink see literal quotes
    // and fail. raw_arg passes one exact command string.
    use std::os::windows::process::CommandExt as _;
    let output = std::process::Command::new(&comspec)
        .raw_arg(format!(
            "/C mklink /J \"{}\" \"{}\"",
            junction.display(),
            outside.display()
        ))
        .output()
        .unwrap_or_else(|e| panic!("spawning {comspec} for mklink /J: {e}"));
    assert!(
        output.status.success(),
        "mklink /J failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!is_plain_dir(&junction));
    assert!(is_plain_dir(&mod_dir));
    let mut files = Vec::new();
    collect_files(&mod_dir, &mut files);
    assert_eq!(files.len(), 1, "{files:?}");
    delete_recursively(&junction).unwrap();
    assert!(junction.symlink_metadata().is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "secret"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn safe_join_windows_names() {
    let base = Path::new("base");
    for bad in [
        "CON",
        "con.txt",
        "NUL.pak",
        "PRN",
        "AUX/Data/x.txt",
        "COM0",
        "com9.txt",
        "LPT0",
        "lpt1.txt",
        "CONIN$",
        "conout$.txt",
        "con .txt",
        "Data/trailing.",
        "Data/trailing ",
        "Data./x.txt",
        "Data /x.txt",
        "C:evil",
        "file:stream",
        // Superscript reserved variants and the dotless-ı
        // uppercase-to-I alias stay rejected.
        "com\u{b9}.txt",
        "lpt\u{b3}",
        "con\u{131}n$",
    ] {
        assert!(safe_join(base, bad).is_none(), "{bad} must be rejected");
    }
    for good in [
        "console.txt",
        "com10.txt",
        "lpt.txt",
        "Data/x.pak",
        "a.b/c",
        "con\u{17f}.txt",
    ] {
        assert!(safe_join(base, good).is_some(), "{good} must be allowed");
    }
}
#[test]
fn write_pak_is_deterministic() {
    let dir = crate::util::temp_dir("pak-determinism");
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("Libs/Tables/perk.xml".into(), b"<perk/>".repeat(500)),
        (
            "audio/voice.ogg".into(),
            (0u8..=255).cycle().take(4096).collect(),
        ),
        ("Scripts/main.lua".into(), b"print('hi')".to_vec()),
        ("empty.txt".into(), Vec::new()),
    ];
    let a = dir.join("a.pak");
    let b = dir.join("b.pak");
    let c = dir.join("c.pak");
    write_pak(&a, &entries).unwrap();
    // Shuffled input order and backslash separators: same bytes.
    let shuffled: Vec<(String, Vec<u8>)> = vec![
        entries[2].clone(),
        ("audio\\voice.ogg".into(), entries[1].1.clone()),
        entries[3].clone(),
        entries[0].clone(),
    ];
    write_pak(&b, &shuffled).unwrap();
    write_pak(&c, &entries).unwrap();
    let bytes_a = std::fs::read(&a).unwrap();
    assert_eq!(bytes_a, std::fs::read(&b).unwrap(), "order/separators");
    assert_eq!(bytes_a, std::fs::read(&c).unwrap(), "repeat write");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn partial_filtered_read_keeps_good_entries() {
    let dir = crate::util::temp_dir("pak-partial");
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("a.txt".into(), b"alpha".to_vec()),
        ("audio/voice.ogg".into(), b"VOICEDATA-0123456789".to_vec()),
    ];
    let pak = dir.join("out.pak");
    write_pak(&pak, &entries).unwrap();
    let mut bytes = std::fs::read(&pak).unwrap();
    let at = bytes
        .windows(9)
        .position(|w| w == b"VOICEDATA")
        .expect("stored payload present verbatim");
    bytes[at] ^= 0xFF;
    std::fs::write(&pak, &bytes).unwrap();
    // Strict read fails whole-pak; partial keeps a.txt and
    // names the corrupt entry.
    read_entries_filtered(&pak, |_| true).unwrap_err();
    let (kept, failures) = read_entries_filtered_partial(&pak, |_| true, |_| None).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "a.txt");
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0, "audio/voice.ogg");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verify_pak_catches_mismatch_and_corruption() {
    let dir = crate::util::temp_dir("pak-verify");
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("a.txt".into(), b"alpha".to_vec()),
        // Stored (uncompressed) so a flipped byte is a content
        // change, not a decompression error.
        ("audio/voice.ogg".into(), b"VOICEDATA-0123456789".to_vec()),
    ];
    let pak = dir.join("out.pak");
    write_pak(&pak, &entries).unwrap();
    verify_pak(&pak, &entries).unwrap();

    // Staged content differs from what is in the pak.
    let mut altered = entries.clone();
    altered[0].1 = b"omega".to_vec();
    assert!(verify_pak(&pak, &altered).is_err(), "content mismatch");
    assert!(verify_pak(&pak, &entries[..1]).is_err(), "missing entry");
    let mut extra = entries.clone();
    extra.push(("z.txt".into(), b"z".to_vec()));
    assert!(verify_pak(&pak, &extra).is_err(), "extra entry");

    // Flip a byte inside the stored entry's payload.
    let mut bytes = std::fs::read(&pak).unwrap();
    let at = bytes
        .windows(9)
        .position(|w| w == b"VOICEDATA")
        .expect("stored payload present verbatim");
    bytes[at] ^= 0xFF;
    let corrupt = dir.join("corrupt.pak");
    std::fs::write(&corrupt, &bytes).unwrap();
    assert!(verify_pak(&corrupt, &entries).is_err(), "flipped byte");

    // Truncated pak cannot verify.
    let truncated = dir.join("truncated.pak");
    std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    assert!(verify_pak(&truncated, &entries).is_err(), "truncated");

    // A failed write leaves the previous pak untouched.
    let before = std::fs::read(&pak).unwrap();
    let dup = vec![
        ("a.txt".into(), b"1".to_vec()),
        ("A.TXT".into(), b"2".to_vec()),
    ];
    assert!(write_pak(&pak, &dup).is_err());
    assert_eq!(std::fs::read(&pak).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_pak_verbatim_files_preserves_names_and_stores_ogg() {
    let dir = crate::util::temp_dir("pak-verbatim");
    let xml = dir.join("item.xml");
    let ogg = dir.join("voice.ogg");
    std::fs::write(&xml, "<x/>").unwrap();
    std::fs::write(&ogg, "OggS").unwrap();
    let pak = dir.join("out.pak");
    // Lowercase libs/tables stays lowercase (write_pak would
    // canonicalize it to Libs/Tables); entries come out sorted.
    write_pak_verbatim_files(
        &pak,
        &[
            ("libs/tables/item__x.xml".to_owned(), xml),
            ("Sounds/voice.ogg".to_owned(), ogg),
        ],
    )
    .unwrap();
    assert_eq!(
        entry_names(&pak).unwrap(),
        ["Sounds/voice.ogg", "libs/tables/item__x.xml"]
    );
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&pak).unwrap()).unwrap();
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
    // Unsafe and case-duplicate names are still rejected.
    let src = dir.join("src.txt");
    std::fs::write(&src, "s").unwrap();
    assert!(write_pak_verbatim_files(&pak, &[("../evil.txt".to_owned(), src.clone())]).is_err());
    assert!(write_pak_verbatim_files(
        &pak,
        &[("A.txt".to_owned(), src.clone()), ("a.txt".to_owned(), src),],
    )
    .is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parallel_pack_is_byte_identical_to_sequential() {
    // Above the parallel threshold (8+ entries, 8+ MiB):
    // per-entry parallel deflate + raw_copy must produce
    // exactly the sequential writer's bytes, stored media
    // included.
    let dir = crate::util::temp_dir("pak-parallel");
    let mut entries: Vec<(String, Vec<u8>)> = (0..9)
        .map(|i| {
            let mut data = Vec::with_capacity(1024 * 1024);
            let mut state = 0x1234_5678u32.wrapping_add(i);
            while data.len() < 1024 * 1024 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                data.extend_from_slice(format!("<perk perk_id=\"p{state}\"/>").as_bytes());
            }
            (format!("Libs/Tables/perk_{i}.xml"), data)
        })
        .collect();
    entries.push(("Sounds/line.ogg".to_owned(), vec![7u8; 4096]));
    let dest = dir.join("parallel.pak");
    write_pak(&dest, &entries).unwrap();
    let actual = std::fs::read(&dest).unwrap();

    let staged: Vec<(&str, PakWriteData<'_>)> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), PakWriteData::Bytes(data)))
        .collect();
    let order = write_order(&staged, false);
    let mut cursor = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut cursor);
    for (name, data) in &order {
        zip.start_file(name, zip_options_for(name)).unwrap();
        data.write_to(&mut zip).unwrap();
    }
    zip.finish().unwrap();
    assert_eq!(actual, cursor.into_inner());
    let _ = std::fs::remove_dir_all(&dir);
}
