//! Tests for `pak` (split out of `pak.rs` for readability).

use super::*;

#[test]
fn merge_conflicts_need_resolution() {
    let dir = crate::util::temp_dir("merge");
    let a = dir.join("a.pak");
    let b = dir.join("b.pak");
    write_pak(
        &a,
        &[
            ("Libs/Tables/perk.xml".into(), b"from-a".to_vec()),
            ("shared.txt".into(), b"same".to_vec()),
            ("only-a.txt".into(), b"a".to_vec()),
        ],
    )
    .unwrap();
    write_pak(
        &b,
        &[
            ("libs/tables/PERK.xml".into(), b"from-b".to_vec()),
            ("shared.txt".into(), b"same".to_vec()),
            ("only-b.txt".into(), b"b".to_vec()),
        ],
    )
    .unwrap();
    let plan = plan_merge(&[a, b]).unwrap();
    assert_eq!(plan.conflicts().len(), 1);
    assert_eq!(plan.identical_duplicates(), 1);
    let dest = dir.join("merged.pak");
    // unresolved -> error, no silent pick
    let _ = execute_merge(&plan, &std::collections::HashMap::new(), &dest).unwrap_err();
    assert!(!dest.exists());
    let mut choices = std::collections::HashMap::new();
    choices.insert("libs/tables/perk.xml".to_owned(), 1usize);
    let report = execute_merge(&plan, &choices, &dest).unwrap();
    assert_eq!(report.entries, 4);
    assert_eq!(report.conflicts_resolved, 1);
    let entries = read_entries(&dest).unwrap();
    let perk = entries
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("libs/tables/perk.xml"))
        .unwrap();
    assert_eq!(perk.data, b"from-b");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_execute_revalidates_plan() {
    let dir = crate::util::temp_dir("merge-revalidate");
    let a = dir.join("a.pak");
    let b = dir.join("b.pak");
    write_pak(&a, &[("x.txt".into(), b"from-a".to_vec())]).unwrap();
    write_pak(&b, &[("x.txt".into(), b"from-b".to_vec())]).unwrap();
    let plan = plan_merge(&[a, b.clone()]).unwrap();
    let dest = dir.join("merged.pak");
    // Winner that is not a candidate: error, not panic/drop.
    let bad = std::collections::HashMap::from([("x.txt".to_owned(), 9usize)]);
    let _ = execute_merge(&plan, &bad, &dest).unwrap_err();
    assert!(!dest.exists());
    // Source mutated after planning: error, no dest.
    write_pak(&b, &[("x.txt".into(), b"tampered!".to_vec())]).unwrap();
    let choice = std::collections::HashMap::from([("x.txt".to_owned(), 1usize)]);
    let _ = execute_merge(&plan, &choice, &dest).unwrap_err();
    assert!(!dest.exists());
    // Entry vanished after planning: error, no dest.
    write_pak(&b, &[("y.txt".into(), b"other".to_vec())]).unwrap();
    let _ = execute_merge(&plan, &choice, &dest).unwrap_err();
    assert!(!dest.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_custom_text_ships_verbatim() {
    let dir = crate::util::temp_dir("merge-custom");
    let a = dir.join("a.pak");
    let b = dir.join("b.pak");
    write_pak(&a, &[("Scripts/x.lua".into(), b"from-a".to_vec())]).unwrap();
    write_pak(&b, &[("scripts/X.lua".into(), b"from-b".to_vec())]).unwrap();
    let plan = plan_merge(&[a, b]).unwrap();
    let dest = dir.join("merged.pak");
    // Manual text resolves the conflict without a pick.
    let custom = std::collections::HashMap::from([(
        "scripts/x.lua".to_owned(),
        "-- glue\nfrom-a + from-b\n".to_owned(),
    )]);
    let report =
        execute_merge_custom(&plan, &std::collections::HashMap::new(), &custom, &dest).unwrap();
    assert_eq!(report.entries, 1);
    assert_eq!(report.conflicts_resolved, 1);
    let entries = read_entries(&dest).unwrap();
    assert_eq!(entries[0].name, "Scripts/x.lua");
    assert_eq!(entries[0].data, b"-- glue\nfrom-a + from-b\n");
    // Custom text for an unknown entry errors, not dropped.
    let bad = std::collections::HashMap::from([("nope.lua".to_owned(), "x".to_owned())]);
    let _ =
        execute_merge_custom(&plan, &std::collections::HashMap::new(), &bad, &dest).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plan_merge_streaming_verdicts_match_strict_read() {
    let dir = crate::util::temp_dir("merge-streaming");
    // Zero-size and duplicate-name entries: both candidates
    // recorded, identical content is not a conflict.
    let dup = dir.join("dup.pak");
    {
        let file = std::fs::File::create(&dup).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        use std::io::Write as _;
        zip.start_file("empty.txt", opts).unwrap();
        zip.start_file("same.txt", opts).unwrap();
        zip.write_all(b"same").unwrap();
        zip.start_file("SAME.txt", opts).unwrap();
        zip.write_all(b"same").unwrap();
        zip.finish().unwrap()
    };
    let plan = plan_merge(std::slice::from_ref(&dup)).unwrap();
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(plan.entries["same.txt"].len(), 2);
    assert!(plan.conflicts().is_empty());
    assert_eq!(plan.identical_duplicates(), 1);
    // A corrupt entry fails planning with the strict read's
    // verdict instead of being skipped or hashed partially.
    let corrupt = dir.join("corrupt.pak");
    write_pak(
        &corrupt,
        &[("audio/voice.ogg".into(), b"VOICEDATA-0123456789".to_vec())],
    )
    .unwrap();
    let mut bytes = std::fs::read(&corrupt).unwrap();
    let at = bytes
        .windows(9)
        .position(|w| w == b"VOICEDATA")
        .expect("stored payload present verbatim");
    bytes[at] ^= 0xFF;
    std::fs::write(&corrupt, &bytes).unwrap();
    let strict = read_entries(&corrupt).unwrap_err().to_string();
    let planned = plan_merge(&[corrupt]).unwrap_err().to_string();
    assert_eq!(planned, strict);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_progress_and_cancel() {
    let dir = crate::util::temp_dir("merge-progress");
    let a = dir.join("a.pak");
    let b = dir.join("b.pak");
    write_pak(&a, &[("x.txt".into(), b"a".to_vec())]).unwrap();
    write_pak(&b, &[("y.txt".into(), b"b".to_vec())]).unwrap();
    // Cancel during analyze: named, nothing written.
    let cancel: PakProgressSink = std::sync::Arc::new(|_, _, _| false);
    let err = plan_merge_progress(&[a.clone(), b.clone()], Some(&cancel)).unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    // Progress reports phases; cancel during execute
    // leaves no destination pak.
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen2 = std::sync::Arc::clone(&seen);
    let sink: PakProgressSink = std::sync::Arc::new(move |phase, done, total| {
        seen2.lock().unwrap().push((phase, done, total));
        true
    });
    let plan = plan_merge_progress(&[a, b], Some(&sink)).unwrap();
    let dest = dir.join("merged.pak");
    let err = execute_merge_custom_progress(
        &plan,
        &std::collections::HashMap::new(),
        &std::collections::HashMap::new(),
        &dest,
        Some(&cancel),
    )
    .unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert!(!dest.exists(), "cancelled merge writes no pak");
    let report = execute_merge_custom_progress(
        &plan,
        &std::collections::HashMap::new(),
        &std::collections::HashMap::new(),
        &dest,
        Some(&sink),
    )
    .unwrap();
    assert_eq!(report.entries, 2);
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|(p, _, _)| *p == "Writing merged pak"));
    let _ = std::fs::remove_dir_all(&dir);
}
