//! Tests for `ptf_fix`.

use super::*;

const DUMMY_XML: &[u8] = b"<buffs><buff id=\"\"/><buff id=\"real\" name=\"caf\xc3\xa9\"/></buffs>";

fn fixture() -> (PathBuf, PathBuf) {
    let base = crate::util::temp_dir("ptf-fix");
    let dir = base.join("mymod");
    let tables = dir.join("Data/Libs/Tables/rpg");
    std::fs::create_dir_all(&tables).unwrap();
    std::fs::write(
        dir.join("mod.manifest"),
        "<kcd_mod><info><modid>mymod</modid></info></kcd_mod>",
    )
    .unwrap();
    // Loose crasher + loose dummy rows + binary .tbl (real
    // data, never planned).
    std::fs::write(tables.join("perk.tbl"), b"").unwrap();
    std::fs::write(tables.join("buff__mymod.xml"), DUMMY_XML).unwrap();
    std::fs::write(tables.join("item.tbl"), b"\x01\x02\x03").unwrap();
    // Pak: crasher + dummy rows + a keeper entry.
    crate::pak::write_pak(
        &dir.join("Data/mymod.pak"),
        &[
            ("Libs/Tables/rpg/loot.tbl".to_owned(), Vec::new()),
            ("Libs/Tables/buff__mymod.xml".to_owned(), DUMMY_XML.to_vec()),
            ("Scripts/keep.lua".to_owned(), b"print(1)".to_vec()),
        ],
    )
    .unwrap();
    (dir, base.join("backup"))
}

#[test]
fn ptf_fix_plan_apply_backup_and_revalidate() {
    let (dir, backup) = fixture();
    let plan = plan_ptf_fix(&dir).unwrap();
    assert_eq!(plan.len(), 4, "{plan:?}");
    assert!(
        plan.iter().all(|a| !a.describe().contains("item.tbl")),
        "binary .tbl is real data, never planned: {plan:?}"
    );
    let outcome = apply_ptf_fix(&dir, &plan, &backup).unwrap();
    assert_eq!(outcome.applied.len(), 4, "{outcome:?}");
    assert!(outcome.skipped.is_empty(), "{outcome:?}");
    // Loose crasher gone, dummy row cleaned, real row kept
    // (non-ASCII as numeric entity under the us-ascii header).
    assert!(!dir.join("Data/Libs/Tables/rpg/perk.tbl").exists());
    let cleaned =
        std::fs::read_to_string(dir.join("Data/Libs/Tables/rpg/buff__mymod.xml")).unwrap();
    assert!(!cleaned.contains("id=\"\""), "{cleaned}");
    assert!(
        cleaned.contains("id=\"real\"") && cleaned.contains("caf&#233;"),
        "{cleaned}"
    );
    assert_eq!(
        std::fs::read(dir.join("Data/Libs/Tables/rpg/item.tbl")).unwrap(),
        b"\x01\x02\x03"
    );
    // Pak: crasher dropped, dummy cleaned, keeper verbatim.
    let entries = crate::pak::read_entries(&dir.join("Data/mymod.pak")).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Libs/Tables/buff__mymod.xml", "Scripts/keep.lua"]);
    assert_eq!(entries[1].data, b"print(1)");
    assert!(!String::from_utf8_lossy(&entries[0].data).contains("id=\"\""));
    // Backups hold the originals.
    assert!(backup.join("Data/Libs/Tables/rpg/perk.tbl").exists());
    assert!(backup.join("Data/mymod.pak").exists());
    assert_eq!(
        std::fs::read(backup.join("Data/Libs/Tables/rpg/buff__mymod.xml")).unwrap(),
        DUMMY_XML
    );
    // Nothing fixable remains.
    assert!(plan_ptf_fix(&dir).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn ptf_fix_skips_changed_preconditions() {
    let (dir, backup) = fixture();
    let plan = plan_ptf_fix(&dir).unwrap();
    // The loose .tbl grew real content after the plan: the
    // apply must skip it, not delete data.
    std::fs::write(dir.join("Data/Libs/Tables/rpg/perk.tbl"), b"real").unwrap();
    let outcome = apply_ptf_fix(&dir, &plan, &backup).unwrap();
    assert_eq!(outcome.applied.len(), 3, "{outcome:?}");
    assert_eq!(outcome.skipped.len(), 1, "{outcome:?}");
    assert!(
        outcome.skipped[0].contains("no longer 0 bytes"),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(dir.join("Data/Libs/Tables/rpg/perk.tbl")).unwrap(),
        b"real"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}
