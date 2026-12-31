//! Tests for `merge` (split out of `merge.rs` for readability).

use super::*;
use crate::pages::widgets::visible_range;
use modforge_core::mod_merge::{AdbEntryDiff, AdbFileDiff, AdbSide, ConflictKey};

fn entry(sides: Vec<(usize, AdbChange, &str)>) -> AdbEntryDiff {
    AdbEntryDiff {
        key: ConflictKey::Adb("test".into()),
        title: "fragment".into(),
        status: AdbEntryStatus::Conflict,
        vanilla: Some("guid=abc · speed=1".into()),
        sides: sides
            .into_iter()
            .map(|(mod_index, change, summary)| AdbSide {
                mod_index,
                summary: summary.into(),
                change,
            })
            .collect(),
    }
}

fn diff(entries: Vec<AdbEntryDiff>) -> AdbFileDiff {
    AdbFileDiff {
        dest: "Animations/Mannequin/ADB/test.adb".into(),
        vanilla_found: true,
        entries,
        deletions: Vec::new(),
        agreed: 0,
        identical_to_vanilla: false,
        preview: None,
        carried_comments: 0,
    }
}

#[test]
fn adb_columns_skip_absent_and_narrow_unchanged() {
    // Mod 0 changed, mod 1 identical to vanilla, mod 2
    // does not ship the file at all.
    let d = diff(vec![entry(vec![
        (0, AdbChange::Changed, "guid=abc · speed=2"),
        (1, AdbChange::Unchanged, "guid=abc · speed=1"),
    ])]);
    let columns = adb_columns(&d, 3);
    assert_eq!(
        columns.len(),
        2,
        "2 present mods, absent skipped, no vanilla column"
    );
    assert_eq!(columns[0].mod_index, 0);
    assert_eq!(columns[0].width, ADB_COL_W);
    assert_eq!(columns[1].mod_index, 1);
    assert_eq!(columns[1].width, ADB_COL_NARROW_W);
}

#[test]
fn adb_entry_height_grows_with_summary() {
    let short = entry(vec![(0, AdbChange::Changed, "speed=2")]);
    let long_summary = "token=value \u{b7} ".repeat(40);
    let long = entry(vec![(0, AdbChange::Changed, &long_summary)]);
    let columns = adb_columns(&diff(vec![short.clone()]), 1);
    let labels = vec!["mod_a".to_owned()];
    // Fake exact galley: 19px per wrapped token line.
    let mut token_height = |_vanilla: Option<&str>, side: &AdbSide, width: f32| {
        adb_wrapped_lines(&side.summary, width - 20.0, 7.9) as f32 * 19.0
    };
    let short_h = adb_entry_height(&short, &columns, &labels, &mut token_height);
    let long_h = adb_entry_height(&long, &columns, &labels, &mut token_height);
    assert!(long_h > short_h + 100.0, "long {long_h} vs short {short_h}");
    assert!(short_h >= 118.0);
    // Removed side still gets token height (deleted
    // vanilla tokens render in red).
    let removed = entry(vec![(0, AdbChange::Removed, "(absent)")]);
    assert!(adb_entry_height(&removed, &columns, &labels, &mut token_height) >= 118.0);
    // Absent side (column exists, no side) still gets
    // height for its explicit absence note.
    let absent = entry(vec![]);
    assert!(adb_entry_height(&absent, &columns, &labels, &mut token_height) >= 118.0);
}

#[test]
fn visible_range_flattened() {
    // 10 rows of 100px.
    let offsets: Vec<f32> = (0..=10).map(|i| i as f32 * 100.0).collect();
    assert_eq!(visible_range(&offsets, 0.0, 250.0), (0, 3));
    assert_eq!(visible_range(&offsets, 250.0, 550.0), (2, 6));
    // Scrolled past the end / before the start.
    assert_eq!(visible_range(&offsets, 2000.0, 2400.0), (10, 10));
    assert_eq!(visible_range(&offsets, -800.0, -100.0), (0, 0));
    // Empty list.
    assert_eq!(visible_range(&[0.0], 0.0, 100.0), (0, 0));
}

#[test]
fn conflict_hunk_height_grows_with_candidates() {
    use modforge_core::mod_merge::{Candidate, Conflict};
    let mk = |n: usize, value: &str| Conflict {
        key: ConflictKey::File("Data/x.lua".into()),
        title: "Data/x.lua".into(),
        context: "loose file".into(),
        candidates: (0..n)
            .map(|mod_index| Candidate {
                mod_index,
                value: value.into(),
            })
            .collect(),
        editable: false,
        variants: Vec::new(),
    };
    let labels = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
    let one = conflict_hunk_height(&mk(1, "1 KB"), &labels, 900.0, false, false, false);
    let three = conflict_hunk_height(&mk(3, "1 KB"), &labels, 900.0, false, false, false);
    assert!(three > one + 40.0, "{three} vs {one}");
    let long = conflict_hunk_height(
        &mk(1, &"x".repeat(600)),
        &labels,
        900.0,
        false,
        false,
        false,
    );
    assert!(long > one + 40.0, "{long} vs {one}");
    assert!(
        pak_conflict_height("a/b.dds", 3, 900.0) > pak_conflict_height("a/b.dds", 1, 300.0) - 30.0
    );
}

#[test]
fn adb_diff_segments_colours_vs_vanilla() {
    // nukuhack's example shape: Faster Trough changed a
    // blend duration and added a proc; Keep Your Head
    // deleted the trailing proc.
    let vanilla = "Tags= \u{b7} blend ExitTime=0 Duration=0.3 \u{b7} proc:CameraBoneAnimated";
    let kinds = |summary: &str, change: AdbChange| -> Vec<(String, AdbTokenKind)> {
        adb_diff_segments(Some(vanilla), summary, change)
            .into_iter()
            .flatten()
            .collect()
    };
    let faster = kinds(
        "Tags= \u{b7} blend ExitTime=0 Duration=0 \u{b7} proc:PositionAdjustAlignBone(UseZAxis=false) \u{b7} proc:CameraBoneAnimated",
        AdbChange::Changed,
    );
    assert!(faster.contains(&("Tags=".into(), AdbTokenKind::Same)));
    // Changed value: grey prefix, blue old\u{2192}new.
    assert!(
        faster.contains(&("blend ExitTime=0 Duration=".into(), AdbTokenKind::Same)),
        "{faster:?}"
    );
    assert!(faster.contains(&("0.3\u{2192}0".into(), AdbTokenKind::Changed)));
    assert!(faster.contains(&(
        "proc:PositionAdjustAlignBone(UseZAxis=false)".into(),
        AdbTokenKind::Added
    )));
    assert!(!faster.iter().any(|(_, k)| *k == AdbTokenKind::Deleted));
    // Deletion: deleted vanilla token shown, red, in place.
    let keep = kinds(
        "Tags= \u{b7} blend ExitTime=0 Duration=0.3",
        AdbChange::Changed,
    );
    assert_eq!(
        keep.last(),
        Some(&("proc:CameraBoneAnimated".into(), AdbTokenKind::Deleted))
    );
    // Removed attribute side: vanilla value in red.
    let removed = adb_diff_segments(Some("0.2"), "(absent)", AdbChange::Removed);
    assert_eq!(removed, vec![vec![("0.2".into(), AdbTokenKind::Deleted)]]);
    // Added entry: everything green. No vanilla: grey.
    let added = adb_diff_segments(None, "a=1 \u{b7} b=2", AdbChange::Added);
    assert!(added
        .iter()
        .flatten()
        .all(|(_, k)| *k == AdbTokenKind::Added));
    let unknown = adb_diff_segments(None, "a=1", AdbChange::Unknown);
    assert!(unknown
        .iter()
        .flatten()
        .all(|(_, k)| *k == AdbTokenKind::Same));
}

#[test]
fn adb_wrap_breaks_only_long_words() {
    assert_eq!(adb_wrap_breaks("blend Duration=0.3"), "blend Duration=0.3");
    let guid = "guid:157e1385-b7d2-c099-8ec5-84d27746b924";
    let broken = adb_wrap_breaks(guid);
    assert_eq!(broken.matches('\u{200b}').count(), 1, "{broken}");
    assert_eq!(broken.replace('\u{200b}', ""), guid);
    // Proc params break after '(' / ',', never mid-word.
    let proc = "proc:MovementControlMethod(Horizontal=2, Vertical=0, XyMove=0)";
    let broken = adb_wrap_breaks(proc);
    assert_eq!(broken.replace('\u{200b}', ""), proc);
    for (i, _) in broken.match_indices('\u{200b}') {
        assert!(matches!(broken[..i].chars().last(), Some('(' | ',')));
    }
}

#[test]
fn merge_reorder_buttons_survive_unticking_the_last_mod() {
    // Regression: unticking the only selected mod emptied
    // the selection while `pos` still held the pre-click
    // snapshot, and `sel_len - 1` underflowed (panic).
    assert_eq!(merge_reorder_buttons(Some(0), false, 0), None);
    assert_eq!(merge_reorder_buttons(None, true, 1), None, "just ticked");
    assert_eq!(
        merge_reorder_buttons(Some(0), true, 1),
        Some((false, false))
    );
    assert_eq!(merge_reorder_buttons(Some(0), true, 3), Some((false, true)));
    assert_eq!(merge_reorder_buttons(Some(1), true, 3), Some((true, true)));
    assert_eq!(merge_reorder_buttons(Some(2), true, 3), Some((true, false)));
}

#[test]
fn merge_selection_order_is_explicit() {
    let mut sel: Vec<String> = Vec::new();
    toggle_merge_selection(&mut sel, "b", true);
    toggle_merge_selection(&mut sel, "a", true);
    toggle_merge_selection(&mut sel, "c", true);
    toggle_merge_selection(&mut sel, "a", true); // no dupe
    assert_eq!(sel, ["b", "a", "c"], "tick order is merge order");
    assert!(move_merge_selection(&mut sel, "c", -1));
    assert_eq!(sel, ["b", "c", "a"]);
    assert!(!move_merge_selection(&mut sel, "b", -1), "already first");
    assert!(!move_merge_selection(&mut sel, "a", 1), "already last");
    assert!(!move_merge_selection(&mut sel, "gone", 1));
    toggle_merge_selection(&mut sel, "c", false);
    assert_eq!(sel, ["b", "a"], "untick keeps the rest in order");

    let row = |id: &'static str, title: &'static str| ModRow {
        index: 0,
        id,
        title,
        folder: id,
        items: 0,
        config: 0,
        text: 0,
        icons: 0,
        content: Default::default(),
        metadata: false,
        warnings: 0,
    };
    let rows = vec![row("b", "Beta"), row("a", "alpha")];
    sort_merge_selection(&mut sel, &rows);
    assert_eq!(sel, ["a", "b"], "A-Z by title, case-insensitive");
}

#[test]
fn conflict_label_matching_is_exact() {
    let selected = [("Combat", "combat_mod"), ("Same Name", "same_a")];
    assert!(conflict_label_is_selected("[Local] Combat", &selected));
    assert!(conflict_label_is_selected("[Workshop] Combat", &selected));
    // Suffix titles are different mods (ends_with bug).
    assert!(!conflict_label_is_selected(
        "[Local] Fast Combat",
        &selected
    ));
    // Duplicate titles carry the folder; only ours counts.
    assert!(conflict_label_is_selected(
        "[Local] Same Name {same_a}",
        &selected
    ));
    assert!(!conflict_label_is_selected(
        "[Local] Same Name {same_b}",
        &selected
    ));
    // Manifest-less mod labelled by folder, titled by id.
    assert!(conflict_label_is_selected(
        "[Local] combat_mod",
        &[("combat_id", "combat_mod")]
    ));
    assert!(!conflict_label_is_selected("[Local] Other", &selected));
}

#[test]
fn merge_rows_show_inventory_for_loose_only_mod() {
    let mut m = ModData::new("adb_merged", "Adb Merged", "", "me", "1.0", "2026");
    m.load_level = modforge_core::model::ModLoadLevel::Metadata;
    m.content[modforge_core::inventory::ContentKind::Adb] = 4;
    m.content[modforge_core::inventory::ContentKind::Script] = 1;
    let mods = [m];
    let rows = merge_mod_rows(&mods);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].items, 0);
    assert_eq!(
        rows[0].content[modforge_core::inventory::ContentKind::Adb],
        4
    );
    assert!(rows[0].metadata);
    // Badge source: nonzero inventory kinds include adb.
    assert!(rows[0]
        .content
        .nonzero()
        .iter()
        .any(|(n, label)| *n == 4 && *label == "adb"));
}

#[test]
fn merge_validation_keyed_to_checked_state() {
    let validation = super::super::MergeValidation {
        ids: vec!["a".into(), "b".into()],
        choices_rev: 7,
        mod_id: "merged".into(),
        kind: MergePlanKind::Mods,
        report: Default::default(),
    };
    let ids = vec!["a".to_owned(), "b".to_owned()];
    assert!(validation.is_current(&ids, 7, "merged", MergePlanKind::Mods));
    // Any pick change (rev), reorder, id edit or kind
    // switch makes the report stale, never current.
    assert!(!validation.is_current(&ids, 8, "merged", MergePlanKind::Mods));
    assert!(!validation.is_current(&["b".into(), "a".into()], 7, "merged", MergePlanKind::Mods));
    assert!(!validation.is_current(&ids, 7, "other", MergePlanKind::Mods));
    assert!(!validation.is_current(&ids, 7, "merged", MergePlanKind::Pak));
}

#[test]
fn pak_merge_panel_gating_by_source_shape() {
    // The panel's Analyze enablement derives from the core
    // summary: two paks consolidate, one pak alone is
    // already the Workshop form, loose-only creates a pak.
    let summary = |kind, consolidates| mm::PakSourceSummary {
        label: "x".into(),
        kind,
        content: Default::default(),
        consolidates,
    };
    use mm::PakSourceKind::{Loose, Pak};
    assert!(mm::pak_merge_worthwhile(&[
        summary(Pak, true),
        summary(Pak, true)
    ]));
    assert!(mm::pak_merge_worthwhile(&[
        summary(Pak, true),
        summary(Loose, true)
    ]));
    assert!(!mm::pak_merge_worthwhile(&[
        summary(Pak, true),
        summary(Loose, false)
    ]));
    assert!(!mm::pak_merge_worthwhile(&[summary(Pak, true)]));
    assert!(mm::pak_merge_worthwhile(&[summary(Loose, true)]));
    assert!(!mm::pak_merge_worthwhile(&[summary(Loose, false)]));
    assert!(!mm::pak_merge_worthwhile(&[]));
}
