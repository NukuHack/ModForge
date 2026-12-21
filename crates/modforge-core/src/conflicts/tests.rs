//! Tests for `conflicts` (split out of `conflicts.rs` for readability).

use super::*;
use crate::pak::write_pak;

use crate::util::temp_dir as temp;

#[test]
fn scan_conflicts() {
    let dir = temp("conflicts");
    let mods = dir.join("Mods");
    for (folder, entries) in [
        ("mod_a", vec![("Libs/Tables/item.xml", "a"), ("x.dds", "1")]),
        ("mod_b", vec![("libs\\tables\\ITEM.xml", "b")]),
        ("mod_c", vec![("Libs/Tables/item__mod_c.xml", "patch only")]),
        ("ptf_skip", vec![("Libs/Tables/item.xml", "s")]),
    ] {
        let d = mods.join(folder).join("Data");
        std::fs::create_dir_all(&d).unwrap();
        write_pak(
            &d.join(format!("{folder}.pak")),
            &entries
                .iter()
                .map(|(n, c)| (n.to_string(), c.as_bytes().to_vec()))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        std::fs::write(
            mods.join(folder).join("mod.manifest"),
            format!("<kcd_mod><info><name>{folder} name</name></info></kcd_mod>"),
        )
        .unwrap();
    }
    let result = scan(&[(mods, Source::Local)], None);
    assert_eq!(result.conflicts.len(), 1);
    let mods_in_conflict = &result.conflicts["data/libs/tables/item.xml"];
    assert_eq!(mods_in_conflict.len(), 2);
    let report = ConflictReport::from_scan(&result, &BTreeSet::new());
    assert_eq!(report.conflicting_files, 1);
    assert!(report.to_text("now").contains("Conflict group #1"));
    let whitelist: BTreeSet<String> = [mods_in_conflict[0].clone()].into_iter().collect();
    let hidden = ConflictReport::from_scan(&result, &whitelist);
    assert_eq!(hidden.hidden_files, 1);
    assert!(hidden.to_text("now").contains("No conflicts detected."));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loose_files_conflict_with_paks_and_scan_only_filters() {
    let dir = temp("conflicts-loose");
    let mods = dir.join("Mods");
    // mod_a ships it in a pak, mod_b loose under Data/, mod_c loose patch table (merges)
    let a = mods.join("mod_a/Data");
    std::fs::create_dir_all(&a).unwrap();
    write_pak(
        &a.join("mod_a.pak"),
        &[("Libs/Tables/item.xml".into(), b"a".to_vec())],
    )
    .unwrap();
    for (folder, rel) in [
        ("mod_b", "Data/Libs/Tables/item.xml"),
        ("mod_c", "Data/Libs/Tables/item__mod_c.xml"),
        ("mod_d", "readme.txt"),
    ] {
        let f = mods.join(folder).join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "x").unwrap();
    }
    let result = scan(&[(mods.clone(), Source::Local)], None);
    assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
    assert_eq!(result.conflicts["data/libs/tables/item.xml"].len(), 2);
    // loadout check: only mod_b active -> no conflict
    let only: BTreeSet<String> = ["mod_b".to_owned()].into_iter().collect();
    let filtered = scan_only(&[(mods, Source::Local)], &only, None);
    assert!(filtered.conflicts.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scan_names_workshop_mods_by_title_then_fallback() {
    let dir = temp("conflicts-names");
    let ws = dir.join("workshop");
    for folder in ["123", "456"] {
        let d = ws.join(folder).join("Data");
        std::fs::create_dir_all(&d).unwrap();
        write_pak(&d.join("x.pak"), &[("a.xml".into(), b"x".to_vec())]).unwrap();
    }
    // manifest name beats the workshop title
    std::fs::write(
        ws.join("456/mod.manifest"),
        "<kcd_mod><info><name>Manifest Name</name></info></kcd_mod>",
    )
    .unwrap();
    let mut titles = WorkshopTitles::load(dir.join("titles.properties"));
    titles.fetcher = Some(|id| Some(format!("Title {id}")));
    let named = scan(&[(ws.clone(), Source::Workshop)], Some(&mut titles));
    assert_eq!(
        named.mod_labels,
        ["[Workshop] Manifest Name", "[Workshop] Title 123"]
    );
    // no title cache: numeric folder fallback, manifest still wins
    let unnamed = scan(&[(ws, Source::Workshop)], None);
    assert_eq!(
        unnamed.mod_labels,
        ["[Workshop] Manifest Name", "[Workshop] Workshop 123"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn workshop_titles() {
    assert_eq!(
        parse_workshop_title("<title>Steam Workshop::Cool &amp; Mod</title>").as_deref(),
        Some("Cool & Mod")
    );
    let dir = temp("titles");
    let path = dir.join("workshop-titles.properties");
    let mut titles = WorkshopTitles::load(path.clone());
    assert_eq!(titles.title("not-a-number"), None);
    titles.fetcher = Some(|id| Some(format!("Title {id}")));
    assert_eq!(titles.title("123").as_deref(), Some("Title 123"));
    titles.flush();
    let mut again = WorkshopTitles::load(path);
    assert_eq!(again.title("123").as_deref(), Some("Title 123"));
    let _ = std::fs::remove_dir_all(&dir);
}
