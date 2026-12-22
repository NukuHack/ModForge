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
