//! Tests for `ptf_convert`: synthetic vanilla + mod
//! fixtures for every verdict (changed / new / removed /
//! delete-all / identical / duplicate / dummy), loose and
//! pak, case variants, and rollback.

use super::*;

const VANILLA_BUFF: &str = r#"<?xml version="1.0" encoding="us-ascii"?>
<database>
  <buffs version="1">
    <buff buff_id="keep" value="1"/>
    <buff buff_id="change" value="1"><params a="x"/></buff>
    <buff buff_id="gone" value="1"/>
  </buffs>
</database>
"#;

fn fixture(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let base = crate::util::temp_dir(name);
    let vanilla = base.join("vanilla");
    let tables = vanilla.join("Libs/Tables/rpg");
    std::fs::create_dir_all(&tables).unwrap();
    std::fs::write(tables.join("buff.xml"), VANILLA_BUFF).unwrap();
    let mod_dir = base.join("mymod");
    std::fs::create_dir_all(mod_dir.join("Data/Libs/Tables/rpg")).unwrap();
    std::fs::write(
        mod_dir.join("mod.manifest"),
        "<kcd_mod><info><modid>mymod</modid></info></kcd_mod>",
    )
    .unwrap();
    (mod_dir, vanilla, base.join("backup"))
}

fn write_loose(mod_dir: &Path, inner: &str, content: &str) {
    let path = mod_dir.join("Data").join(inner);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn buff_table(rows: &str) -> String {
    format!("<database><buffs version=\"1\">{rows}</buffs></database>")
}

#[test]
fn changed_and_new_rows_convert_whole_rows() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-basic");
    // keep identical (attr order differs), change differs,
    // gone present identical, plus a new row with a child.
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff value="1" buff_id="keep"/><buff buff_id="change" value="2"><params a="x"/></buff><buff buff_id="gone" value="1"/><buff buff_id="fresh" value="9"><params a="y"/></buff>"#,
        ),
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert_eq!(plan.tables.len(), 1, "{:?}", plan.describe_lines());
    let table = &plan.tables[0];
    assert_eq!(
        table.action,
        TableAction::Convert {
            patch_inner: "Libs/Tables/rpg/buff__mymod.xml".to_owned()
        }
    );
    assert_eq!(
        (table.changed_rows, table.new_rows, table.removed_rows),
        (1, 1, 0)
    );
    // Dry-run: originals untouched.
    assert!(mod_dir.join("Data/Libs/Tables/rpg/buff.xml").exists());

    let outcome = apply_convert_ptf(&mod_dir, &plan, &backup).unwrap();
    assert_eq!(outcome.applied.len(), 1, "{outcome:?}");
    assert!(outcome.validation.contains("no new errors"), "{outcome:?}");
    assert!(!mod_dir.join("Data/Libs/Tables/rpg/buff.xml").exists());
    let patch =
        std::fs::read_to_string(mod_dir.join("Data/Libs/Tables/rpg/buff__mymod.xml")).unwrap();
    assert!(patch.contains(r#"buff_id="change" value="2""#), "{patch}");
    assert!(
        patch.contains(r#"buff_id="fresh""#) && patch.contains(r#"a="y""#),
        "{patch}"
    );
    assert!(
        !patch.contains("keep") && !patch.contains("gone"),
        "{patch}"
    );
    // 0-byte patch shadow rides along; provenance written;
    // original backed up.
    assert_eq!(
        std::fs::metadata(mod_dir.join("Data/Libs/Tables/rpg/buff__mymod.tbl"))
            .unwrap()
            .len(),
        0
    );
    assert!(mod_dir.join("ptf-conversion.txt").exists());
    assert!(backup.join("Data/Libs/Tables/rpg/buff.xml").exists());
    // Re-planning finds nothing left to convert.
    let again = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert!(
        again.tables.is_empty() && !again.has_work(),
        "{:?}",
        again.describe_lines()
    );
    assert_eq!(again.untouched_patch_tables, 1);
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn removed_rows_keep_full_by_default_and_drop_only_on_opt_in() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-removed");
    // "gone" removed, "change" changed.
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="2"><params a="x"/></buff>"#,
        ),
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    let table = &plan.tables[0];
    assert_eq!(table.removed_rows, 1);
    assert!(
        matches!(&table.action, TableAction::KeepFull { reason } if reason.contains("gone")),
        "{table:?}"
    );
    assert!(!plan.has_work());
    // Refuse: whole conversion refused, table named.
    let err = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::Refuse).unwrap_err();
    assert!(err.to_string().contains("buff.xml"), "{err}");
    // Drop: converts, warning names the returning row.
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::DropRemovals).unwrap();
    assert!(matches!(plan.tables[0].action, TableAction::Convert { .. }));
    assert!(
        plan.tables[0]
            .warnings
            .iter()
            .any(|w| w.contains("gone") && w.contains("come back")),
        "{:?}",
        plan.tables[0].warnings
    );
    apply_convert_ptf(&mod_dir, &plan, &backup).unwrap();
    assert!(mod_dir
        .join("Data/Libs/Tables/rpg/buff__mymod.xml")
        .exists());
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn delete_all_never_converts_even_with_drop() {
    let (mod_dir, vanilla, _backup) = fixture("ptf-convert-delete-all");
    // The anyperk shape: one dummy row, every vanilla row
    // effectively deleted.
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(r#"<buff buff_id=""/>"#),
    );
    for policy in [RemovalPolicy::KeepFull, RemovalPolicy::DropRemovals] {
        let plan = plan_convert_ptf(&mod_dir, &vanilla, policy).unwrap();
        let table = &plan.tables[0];
        assert_eq!(table.dummy_rows, 1);
        assert_eq!(table.removed_rows, 3);
        assert!(
            matches!(&table.action, TableAction::KeepFull { reason }
                if reason.contains("deletes every vanilla row")),
            "{policy:?}: {table:?}"
        );
        assert!(!plan.has_work(), "{policy:?}");
    }
    let err = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::Refuse).unwrap_err();
    assert!(
        err.to_string().contains("deletes every vanilla row"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn identical_table_is_dropped_and_named() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-identical");
    write_loose(&mod_dir, "Libs/Tables/rpg/buff.xml", VANILLA_BUFF);
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert_eq!(plan.tables[0].action, TableAction::DropIdentical);
    assert!(
        plan.describe_lines()
            .iter()
            .any(|l| l.contains("row-identical to vanilla")),
        "{:?}",
        plan.describe_lines()
    );
    apply_convert_ptf(&mod_dir, &plan, &backup).unwrap();
    assert!(!mod_dir.join("Data/Libs/Tables/rpg/buff.xml").exists());
    assert!(!mod_dir
        .join("Data/Libs/Tables/rpg/buff__mymod.xml")
        .exists());
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn duplicates_and_dummies() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-dups");
    // Identical duplicate dedupes with a warning; dummy
    // dropped; changed row converts.
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="2"/><buff buff_id="change" value="2"/><buff buff_id="gone" value="1"/><buff buff_id=""/>"#,
        ),
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    let table = &plan.tables[0];
    assert!(
        matches!(table.action, TableAction::Convert { .. }),
        "{table:?}"
    );
    assert_eq!(table.dummy_rows, 1);
    assert!(
        table.warnings.iter().any(|w| w.contains("deduplicated")),
        "{:?}",
        table.warnings
    );
    apply_convert_ptf(&mod_dir, &plan, &backup).unwrap();
    let patch =
        std::fs::read_to_string(mod_dir.join("Data/Libs/Tables/rpg/buff__mymod.xml")).unwrap();
    assert_eq!(patch.matches(r#"buff_id="change""#).count(), 1, "{patch}");

    // Differing duplicates: keep full, named.
    let (mod_dir, vanilla, _backup) = fixture("ptf-convert-dups-differ");
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="2"/><buff buff_id="change" value="3"/><buff buff_id="gone" value="1"/>"#,
        ),
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::DropRemovals).unwrap();
    assert!(
        matches!(&plan.tables[0].action, TableAction::KeepFull { reason }
            if reason.contains("duplicate differing")),
        "{:?}",
        plan.tables[0]
    );
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn pak_table_converts_and_tbl_shadow_drops() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-pak");
    // Vanilla as a game dir with Data/Tables.pak this time.
    let game = mod_dir.parent().unwrap().join("game");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    crate::pak::write_pak(
        &game.join("Data/Tables.pak"),
        &[(
            "Libs/Tables/rpg/buff.xml".to_owned(),
            VANILLA_BUFF.as_bytes().to_vec(),
        )],
    )
    .unwrap();
    crate::pak::write_pak(
        &mod_dir.join("Data/mymod.pak"),
        &[
            (
                "Libs/Tables/rpg/buff.xml".to_owned(),
                buff_table(
                    r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="5"/><buff buff_id="gone" value="1"/>"#,
                )
                .into_bytes(),
            ),
            ("Libs/Tables/rpg/buff.tbl".to_owned(), Vec::new()),
            ("Scripts/keep.lua".to_owned(), b"print(1)".to_vec()),
            (
                "Libs/Tables/rpg/perk__mymod.xml".to_owned(),
                b"<database><perks/></database>".to_vec(),
            ),
        ],
    )
    .unwrap();
    let plan = plan_convert_ptf(&mod_dir, &game, RemovalPolicy::KeepFull).unwrap();
    assert_eq!(plan.tables.len(), 1, "{:?}", plan.describe_lines());
    assert_eq!(plan.untouched_patch_tables, 1);
    assert!(
        plan.tables[0]
            .warnings
            .iter()
            .any(|w| w.contains("0-byte vanilla .tbl")),
        "{:?}",
        plan.tables[0].warnings
    );
    apply_convert_ptf(&mod_dir, &plan, &backup).unwrap();
    let entries = crate::pak::read_entries(&mod_dir.join("Data/mymod.pak")).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(
        names.contains(&"Libs/Tables/rpg/buff__mymod.xml"),
        "{names:?}"
    );
    assert!(
        names.contains(&"Libs/Tables/rpg/buff__mymod.tbl"),
        "{names:?}"
    );
    assert!(!names.contains(&"Libs/Tables/rpg/buff.xml"), "{names:?}");
    assert!(!names.contains(&"Libs/Tables/rpg/buff.tbl"), "{names:?}");
    assert!(names.contains(&"Scripts/keep.lua"), "{names:?}");
    assert!(backup.join("Data/mymod.pak").exists());
    let _ = vanilla;
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn case_variants_and_composite_identity() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-case");
    // Vanilla perk_companion (composite perk_id+forward_perk_id).
    let tables = vanilla.join("Libs/Tables/rpg");
    std::fs::write(
        tables.join("perk_companion.xml"),
        r#"<database><perk_companions version="1"><perk_companion perk_id="a" forward_perk_id="b" v="1"/><perk_companion perk_id="a" forward_perk_id="c" v="1"/></perk_companions></database>"#,
    )
    .unwrap();
    // Mod ships it loose with shouty casing; one composite
    // row changed, the other identical.
    write_loose(
        &mod_dir,
        "LIBS/TABLES/RPG/PERK_COMPANION.XML",
        r#"<database><perk_companions version="1"><perk_companion perk_id="a" forward_perk_id="b" v="2"/><perk_companion perk_id="a" forward_perk_id="c" v="1"/></perk_companions></database>"#,
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert_eq!(plan.tables.len(), 1, "{:?}", plan.describe_lines());
    assert_eq!(plan.tables[0].changed_rows, 1);
    assert!(matches!(plan.tables[0].action, TableAction::Convert { .. }));
    apply_convert_ptf(&mod_dir, &plan, &backup).unwrap();
    assert!(mod_dir
        // Patch name keeps the stem's casing, canonical .xml.
        .join("Data/LIBS/TABLES/RPG/PERK_COMPANION__mymod.xml")
        .exists());
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn binary_tbl_and_patch_collision_keep_full() {
    let (mod_dir, vanilla, _backup) = fixture("ptf-convert-guards");
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="2"/><buff buff_id="gone" value="1"/>"#,
        ),
    );
    std::fs::write(mod_dir.join("Data/Libs/Tables/rpg/buff.tbl"), b"\x01\x02").unwrap();
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert!(
        matches!(&plan.tables[0].action, TableAction::KeepFull { reason }
            if reason.contains("binary sibling")),
        "{:?}",
        plan.tables[0]
    );
    // Remove the binary .tbl, add an existing patch instead.
    std::fs::remove_file(mod_dir.join("Data/Libs/Tables/rpg/buff.tbl")).unwrap();
    write_loose(&mod_dir, "Libs/Tables/rpg/buff__mymod.xml", &buff_table(""));
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert!(
        matches!(&plan.tables[0].action, TableAction::KeepFull { reason }
            if reason.contains("already exists")),
        "{:?}",
        plan.tables[0]
    );
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn generic_table_guid_identity_and_unkeyed_removal() {
    let (mod_dir, vanilla, _backup) = fixture("ptf-convert-generic");
    let tables = vanilla.join("Libs/Tables/misc");
    std::fs::create_dir_all(&tables).unwrap();
    std::fs::write(
        tables.join("widget.xml"),
        r#"<database><widgets><widget guid="{A}" v="1"/><widget guid="{B}" v="1"/><thing v="1"/></widgets></database>"#,
    )
    .unwrap();
    write_loose(
        &mod_dir,
        "Libs/Tables/misc/widget.xml",
        r#"<database><widgets><widget guid="{A}" v="2"/><widget guid="{B}" v="1"/><thing v="2"/></widgets></database>"#,
    );
    // The unkeyed <thing> changed = removal + addition, so
    // keep-full by default…
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert_eq!(plan.tables[0].changed_rows, 1);
    assert_eq!(plan.tables[0].removed_rows, 1);
    assert!(matches!(
        plan.tables[0].action,
        TableAction::KeepFull { .. }
    ));
    // …and converts under drop, guid row included whole.
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::DropRemovals).unwrap();
    assert!(matches!(plan.tables[0].action, TableAction::Convert { .. }));
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn changed_source_aborts_before_writing_and_rollback_restores() {
    let (mod_dir, vanilla, backup) = fixture("ptf-convert-rollback");
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="2"/><buff buff_id="gone" value="1"/>"#,
        ),
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    // Source drifts after the plan: apply refuses, nothing
    // written.
    write_loose(&mod_dir, "Libs/Tables/rpg/buff.xml", &buff_table(""));
    let err = apply_convert_ptf(&mod_dir, &plan, &backup).unwrap_err();
    assert!(err.to_string().contains("changed since the plan"), "{err}");
    assert!(!mod_dir
        .join("Data/Libs/Tables/rpg/buff__mymod.xml")
        .exists());

    // Rollback: provenance path blocked by a directory, so
    // the write phase fails after the conversion landed;
    // originals must come back.
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/buff.xml",
        &buff_table(
            r#"<buff buff_id="keep" value="1"/><buff buff_id="change" value="2"/><buff buff_id="gone" value="1"/>"#,
        ),
    );
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    std::fs::create_dir_all(mod_dir.join("ptf-conversion.txt")).unwrap();
    let err = apply_convert_ptf(&mod_dir, &plan, &backup).unwrap_err();
    assert!(err.to_string().contains("rolled back"), "{err}");
    assert!(mod_dir.join("Data/Libs/Tables/rpg/buff.xml").exists());
    assert!(!mod_dir
        .join("Data/Libs/Tables/rpg/buff__mymod.xml")
        .exists());
    assert!(!mod_dir
        .join("Data/Libs/Tables/rpg/buff__mymod.tbl")
        .exists());
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}

#[test]
fn no_vanilla_counterpart_and_non_table_xml_untouched() {
    let (mod_dir, vanilla, _backup) = fixture("ptf-convert-untouched");
    write_loose(
        &mod_dir,
        "Libs/Tables/rpg/custom.xml",
        &buff_table(r#"<buff buff_id="x" value="1"/>"#),
    );
    write_loose(&mod_dir, "Libs/UI/layout.xml", "<layout/>");
    let plan = plan_convert_ptf(&mod_dir, &vanilla, RemovalPolicy::KeepFull).unwrap();
    assert_eq!(plan.tables.len(), 1, "{:?}", plan.describe_lines());
    assert!(
        matches!(&plan.tables[0].action, TableAction::KeepFull { reason }
            if reason.contains("no vanilla counterpart")),
        "{:?}",
        plan.tables[0]
    );
    assert!(!plan.has_work());
    let _ = std::fs::remove_dir_all(mod_dir.parent().unwrap());
}
