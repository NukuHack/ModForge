//! Application services: loading game/mod data, manifest, export pipeline,
//! icons, item checks. Ported from `backend/service/*`.
//!
//! Split by responsibility into submodules; everything public is
//! re-exported here so `crate::services::…` paths are unchanged.

mod checks;
mod export;
mod forge;
mod icons;
mod items;
mod manifest;
mod scan;

pub use scan::parse_json_lenient;

pub use checks::{check_mod_items, diff_table_rows, load_modified_tables, Finding};
pub use export::{export_mod, export_plan, ExportOutcome, ExportPlan};
pub use forge::{Forge, GameData};
pub use icons::{
    icon_rgba_by_id, index_icons_from_pak, index_icons_from_pak_mode, load_mod_icons_mode,
    IconLoading, FALLBACK_ICON_ID,
};
pub use items::{deep_copy_item, load_items, output_file, read_items_from_xml, write_mod_items};
pub use manifest::{
    load_mod, load_mod_manifest, load_mod_with_icon_loading, parse_manifest, render_manifest,
    write_manifest,
};
pub use scan::{
    audit_all_paks, audit_report_json, audit_report_text, scan_all_paks, scan_snapshot_json,
    scan_snapshot_new_failures, AuditCategory, AuditFinding, AuditReport, PakScanFailure,
    PakScanReport, PakScanTotals, ScanFailureReason, ScanKind,
};

#[cfg(test)]
mod tests {
    use super::export::prune_stale_exported_paks;
    use super::*;
    use crate::language::Language;
    use crate::model::{Attribute, ItemEntry, ItemPath, ModData, ModItem};
    use crate::pak::read_entries;
    use crate::storm::Storm;
    use indexmap::IndexMap;
    use std::path::PathBuf;

    fn my_mod() -> ModData {
        ModData::new("my_mod", "My Mod", "", "me", "1.0", "2026-01-01")
    }

    /// (temp root, created game dir inside it)
    fn game_fixture(name: &str) -> (PathBuf, PathBuf) {
        let dir = crate::util::temp_dir(name);
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        (dir, game)
    }

    #[test]
    fn read_items_table_and_storm() {
        let xml = r#"<database><perks version="1">
          <perk perk_id="p1" perk_ui_name="xx_p1" buff_params="strength+5"/>
          <perk perk_id="p2"/>
        </perks><ItemClasses version="8">
          <MiscItem Id="aaaaaaaa-1111-2222-3333-444444444444" Name="apple" Price="10"/>
        </ItemClasses></database>"#;
        let mut items = Vec::new();
        read_items_from_xml(
            xml.as_bytes(),
            "Tables.pak:Libs/Tables/perk.xml",
            &mut items,
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].entry.class, "Perk");
        assert_eq!(
            items[0].attr_string("buff_params").as_deref(),
            Some("strength+5.0")
        );

        let storm = r#"<storm><rules><rule name="r"><selectors><a/></selectors><operations><b/></operations></rule></rules></storm>"#;
        let mut items = Vec::new();
        read_items_from_xml(storm.as_bytes(), "x.pak:storm.xml", &mut items);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].storm().unwrap().rules.len(), 1);
    }

    #[test]
    fn scan_all_paks_recursive_reports_parsed_and_failed() {
        let dir = crate::util::temp_dir("scanpaks");
        let data = dir.join("Data");
        std::fs::create_dir_all(data.join("sub")).unwrap();
        // pak in a subfolder (recursive), mixed content
        crate::pak::write_pak(
            &data.join("sub/mixed.pak"),
            &[
                (
                    "Libs/Tables/perk.xml".to_owned(),
                    br#"<database><perks><perk perk_id="p1" perk_name="P"/></perks></database>"#
                        .to_vec(),
                ),
                ("Scripts/main.lua".to_owned(), b"print('hi')".to_vec()),
                ("broken.xml".to_owned(), b"<database><unclosed>".to_vec()),
                ("tex/icon.dds".to_owned(), vec![0u8; 16]),
                ("tex/icon.dds.1".to_owned(), vec![0u8; 16]),
                ("tables/items.tbl".to_owned(), vec![0u8; 16]),
                ("notes".to_owned(), b"plain text, no extension".to_vec()),
                ("blob".to_owned(), vec![0u8, 1, 2, 3]),
                (
                    "mat/rock.mtl".to_owned(),
                    br#"<Material Name="rock"/>"#.to_vec(),
                ),
                ("anim/idle.dba".to_owned(), vec![0u8; 16]),
                ("tex/icon.dds.1a".to_owned(), vec![0u8; 16]),
                (
                    "Animations/presets.json".to_owned(),
                    br#"{"a": [1, 2,], "b": "x,]",}"#.to_vec(),
                ),
                (
                    "Libs/FlowNodes/CameraShake.node".to_owned(),
                    br#"<Node name="CameraShake"/>"#.to_vec(),
                ),
            ],
        )
        .unwrap();
        // loose files next to the paks
        std::fs::write(data.join("user.cfg"), "sys_MaxFPS=60\n").unwrap();
        std::fs::write(data.join("pic.png"), [0u8; 8]).unwrap();

        let mut reports = Vec::new();
        let totals = scan_all_paks(&data, &mut |report| reports.push(report.clone()));
        assert_eq!(reports.len(), 2);
        let pak = &reports[0];
        assert_eq!(pak.source, "sub/mixed.pak");
        assert_eq!(pak.parsed, 6, "{pak:?}"); // xml + lua + mtl + json + node + extensionless
        assert_eq!(pak.items, 2); // perk row + material
        assert_eq!(pak.failed.len(), 7, "{pak:?}");
        let failed_names: Vec<&str> = pak.failed.iter().map(|f| f.name.as_str()).collect();
        assert!(failed_names.contains(&"broken.xml"));
        assert!(failed_names.contains(&"tex/icon.dds"));
        assert!(failed_names.contains(&"tex/icon.dds.1"));
        assert!(failed_names.contains(&"tables/items.tbl"));
        assert!(failed_names.contains(&"blob"));
        let loose = &reports[1];
        assert_eq!(loose.source, "(loose files)");
        assert_eq!(loose.parsed, 1);
        assert_eq!(loose.failed.len(), 1);
        assert_eq!(totals.sources, 2);
        assert_eq!(totals.parsed, 7);
        assert_eq!(totals.failed, 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storm_filename_untouched_on_write() {
        let (dir, game) = game_fixture("stormname");
        let mut m = my_mod();
        let entry = ItemEntry::by_class("Storm").unwrap();
        let mut item = ModItem::new(entry, "s1", "x.pak:Libs/Storm/my__custom_storm.xml");
        item.body = crate::model::ItemBody::Storm(Storm::default());
        m.items.push(item);
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        let staged = game.join("Mods/my_mod/Data/_stage/my_mod/Libs/Storm/my__custom_storm.xml");
        assert!(staged.exists(), "{}", staged.display());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_table_rows_round_trip() {
        // rpg/skill.xml is a typed table now; rows keep child
        // elements and write back merged.
        let xml = r#"<database><skills version="1">
          <skill skill_id="alchemy" name="Alchemy"><perk_ref id="p1"/></skill>
          <skill skill_id="combat" name="Combat"/>
        </skills></database>"#;
        let mut items = Vec::new();
        read_items_from_xml(
            xml.as_bytes(),
            "Tables.pak:Libs/Tables/rpg/skill.xml",
            &mut items,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].entry.class, "Skill");
        assert_eq!(items[0].id, "alchemy");
        assert_eq!(items[0].entry.parent_name, "skills");
        assert!(items[0].attributes().iter().any(|a| a.name == "perk_ref"));
        let (dir, game) = game_fixture("generic");
        let mut m = my_mod();
        m.items = items;
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        let staged = game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/skill__my_mod.xml");
        let text = std::fs::read_to_string(&staged).unwrap();
        assert!(text.contains("skill_id=\"alchemy\""), "{text}");
        assert!(text.contains("<perk_ref"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn composite_key_join_rows_load_and_merge() {
        // location2perk identity is (location_id, perk_id): rows
        // sharing one half must not dedupe or overwrite each other.
        let xml = r#"<database><location2perks version="1">
          <location2perk location_id="1" perk_id="10"/>
          <location2perk location_id="1" perk_id="11"/>
          <location2perk location_id="2" perk_id="10"/>
        </location2perks></database>"#;
        let mut items = Vec::new();
        read_items_from_xml(
            xml.as_bytes(),
            "Tables.pak:Libs/Tables/rpg/location2perk.xml",
            &mut items,
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "1+10");
        assert_eq!(items[1].id, "1+11");
        let (dir, game) = game_fixture("composite");
        let mut m = my_mod();
        m.items = items;
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        // writing again replaces by composite key, not appends
        write_mod_items(&m, &game.to_string_lossy()).unwrap();
        let staged =
            game.join("Mods/my_mod/Data/_stage/Tables/Libs/Tables/rpg/location2perk__my_mod.xml");
        let text = std::fs::read_to_string(&staged).unwrap();
        assert_eq!(text.matches("<location2perk ").count(), 3, "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_round_trip() {
        let mut m = ModData::new("my_mod", "My <Mod>", "desc", "me", "1.0", "2026-01-01");
        m.supports_game_versions = vec!["1.0".into(), "1.1".into()];
        m.modifies_level = true;
        let xml = render_manifest(&m);
        let back = parse_manifest(xml.as_bytes()).unwrap();
        assert_eq!(back.id, "my_mod");
        assert_eq!(back.name, "My <Mod>");
        assert!(back.modifies_level);
        assert_eq!(back.supports_game_versions, ["1.0", "1.1"]);
    }

    #[test]
    fn output_paths() {
        let p = output_file(
            "/game",
            &ItemPath::parse("Weapons.pak:libs/tables/item.xml"),
            "my_mod",
        );
        assert!(
            p.ends_with("Mods/my_mod/Data/_stage/my_mod/Libs/tables/item.xml"),
            "{}",
            p.display()
        );
        let p = output_file("/game", &ItemPath::parse(""), "my_mod");
        assert!(p.ends_with("_stage/my_mod/apple.txt"), "{}", p.display());
    }

    #[test]
    fn output_file_cannot_escape_stage() {
        let p = output_file(
            "/game",
            &ItemPath::parse("x.pak:Libs/UI/Textures/../../../../pwn.dds"),
            "my_mod",
        );
        assert!(p.ends_with("_stage/my_mod/apple.txt"), "{}", p.display());
        let p = output_file("/game", &ItemPath::parse("x.pak:/etc/passwd"), "my_mod");
        assert!(p.to_string_lossy().contains("_stage"), "{}", p.display());
    }

    #[test]
    fn export_end_to_end() {
        let (dir, game) = game_fixture("export");
        let config = dir.join("config");
        std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
        let mut m = my_mod();
        let entry = ItemEntry::by_class("MiscItem").unwrap();
        let mut item = ModItem::new(
            entry,
            "aaaaaaaa-1111-2222-3333-444444444444",
            "Tables.pak:Libs/Tables/item/item.xml",
        );
        item.attributes_mut().unwrap().push(Attribute::string(
            "Id",
            "aaaaaaaa-1111-2222-3333-444444444444",
        ));
        item.attributes_mut()
            .unwrap()
            .push(Attribute::string("Name", "my_apple"));
        m.items.push(item);
        let mut lang = IndexMap::new();
        lang.insert("xx_my_apple".to_owned(), "My Apple".to_owned());
        m.localizations.insert(Language::ENGLISH, lang);
        write_manifest(game.to_str().unwrap(), &m).unwrap();
        export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        let pak = game.join("Mods/my_mod/Data/Tables.pak");
        assert!(pak.exists(), "pak missing");
        let entries = read_entries(&pak).unwrap();
        assert!(
            entries
                .iter()
                .any(|e| e.name == "Libs/Tables/item/item__my_mod.xml"),
            "{:?}",
            entries.iter().map(|e| &e.name).collect::<Vec<_>>()
        );
        let loc_pak = game.join("Mods/my_mod/Localization/English_xml.pak");
        assert!(loc_pak.exists());
        // reload the mod from disk
        let loaded = load_mod(&game.join("Mods/my_mod")).unwrap();
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(
            loaded.localizations[&Language::ENGLISH]["xx_my_apple"],
            "My Apple"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_plan_matches_real_export() {
        let (dir, game) = game_fixture("export-plan");
        let config = dir.join("config");
        std::fs::create_dir_all(game.join("Mods/my_mod")).unwrap();
        let mut m = my_mod();
        let entry = ItemEntry::by_class("MiscItem").unwrap();
        m.items.push(ModItem::new(
            entry,
            "aaaaaaaa-1111-2222-3333-444444444444",
            "Tables.pak:Libs/Tables/item/item.xml",
        ));
        let mut lang = IndexMap::new();
        lang.insert("xx_my_apple".to_owned(), "My Apple".to_owned());
        m.localizations.insert(Language::ENGLISH, lang);
        let plan = export_plan(&m, game.to_str().unwrap(), &config);
        assert_eq!(
            plan.writes,
            vec![
                game.join("Mods/my_mod/Data/Tables.pak"),
                game.join("Mods/my_mod/Localization/English_xml.pak"),
            ]
        );
        assert!(plan.prunes.is_empty());
        export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        for pak in &plan.writes {
            assert!(pak.exists(), "planned pak missing: {}", pak.display());
        }
        // Removing the localization makes its pak a planned prune.
        m.localizations.clear();
        let plan = export_plan(&m, game.to_str().unwrap(), &config);
        assert_eq!(
            plan.prunes,
            vec![game.join("Mods/my_mod/Localization/English_xml.pak")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_byte_tbl_only_packs_for_patch_tables() {
        let (dir, game) = game_fixture("tbl-override");
        let config = dir.join("config");
        let tables = game.join("Mods/my_mod/Data/Libs/Tables");
        std::fs::create_dir_all(&tables).unwrap();
        // Vanilla-named 0-byte .tbl crashes startup on game
        // 1.5.6 (perk2perk_exclusivity, verified 2026-12-17):
        // neither a loose one nor a generated shadow may pack.
        std::fs::write(tables.join("perk.tbl"), b"").unwrap();
        std::fs::write(tables.join("skill.xml"), b"<database/>").unwrap();
        std::fs::write(tables.join("real.tbl"), b"not empty").unwrap();
        // Patch tables (<table>__<mod>) keep the shadow: a loose
        // 0-byte .tbl packs, and patch XML gets one generated.
        std::fs::write(tables.join("buff__my_mod.tbl"), b"").unwrap();
        std::fs::write(tables.join("perk__my_mod.xml"), b"<database/>").unwrap();
        let m = my_mod();
        let plan = export_plan(&m, game.to_str().unwrap(), &config);
        assert!(
            plan.writes
                .contains(&game.join("Mods/my_mod/Data/data.pak")),
            "{:?}",
            plan.writes
        );
        export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        let entries = read_entries(&game.join("Mods/my_mod/Data/data.pak")).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(!names.contains(&"Libs/Tables/perk.tbl"), "{names:?}");
        assert!(!names.contains(&"Libs/Tables/skill.tbl"), "{names:?}");
        assert!(!names.contains(&"Libs/Tables/real.tbl"), "{names:?}");
        assert!(names.contains(&"Libs/Tables/skill.xml"), "{names:?}");
        assert!(names.contains(&"Libs/Tables/buff__my_mod.tbl"), "{names:?}");
        assert!(names.contains(&"Libs/Tables/perk__my_mod.xml"), "{names:?}");
        let shadow = entries
            .iter()
            .find(|e| e.name == "Libs/Tables/perk__my_mod.tbl")
            .expect("generated patch-table .tbl shadow");
        assert!(shadow.data.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_backup_failure_warns_but_exports() {
        let (dir, game) = game_fixture("export-backup-fail");
        let config = dir.join("config");
        std::fs::create_dir_all(game.join("Mods/my_mod/Data")).unwrap();
        // An existing pak makes export_backup want to copy; a file
        // where the Backups dir should be makes that copy fail.
        std::fs::write(game.join("Mods/my_mod/Data/old.pak"), b"old").unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("Backups"), b"not a dir").unwrap();
        let m = my_mod();
        let outcome = export_mod(&m, game.to_str().unwrap(), &config).unwrap();
        let warning = outcome.backup_warning.expect("backup failure reported");
        assert!(warning.contains("rollback backup failed"), "{warning}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crafted_export_record_cannot_delete_outside_mod() {
        let (dir, game) = game_fixture("prune");
        let config = dir.join("config");
        let folder = game.join("Mods/my_mod");
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::create_dir_all(config.join("exported-paks")).unwrap();
        // Legit stale pak (must be pruned) + current pak (kept).
        std::fs::write(folder.join("Data/stale.pak"), "stale").unwrap();
        std::fs::write(folder.join("Data/keep.pak"), "keep").unwrap();
        std::fs::write(folder.join("Data/notes.txt"), "notes").unwrap();
        // Victims outside the mod folder.
        let victim = game.join("Mods/victim.pak");
        std::fs::write(&victim, "victim").unwrap();
        let victim2 = dir.join("victim2.pak");
        std::fs::write(&victim2, "victim2").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&dir, folder.join("Data/link")).unwrap();
        let record = [
            "Data/stale.pak".to_owned(),
            "Data/keep.pak".to_owned(),
            "Data/notes.txt".to_owned(),
            "../victim.pak".to_owned(),
            "..\\victim.pak".to_owned(),
            "../../victim2.pak".to_owned(),
            victim.to_string_lossy().into_owned(),
            "C:\\victim.pak".to_owned(),
            "/etc/passwd.pak".to_owned(),
            "Data/link/victim2.pak".to_owned(),
            String::new(),
        ]
        .join("\n");
        std::fs::write(config.join("exported-paks/my_mod.txt"), record).unwrap();
        let m = my_mod();
        let exported = vec![folder.join("Data/keep.pak")];
        prune_stale_exported_paks(&m, game.to_str().unwrap(), &config, &exported).unwrap();
        assert!(!folder.join("Data/stale.pak").exists(), "stale pak pruned");
        assert!(folder.join("Data/keep.pak").exists(), "current pak kept");
        assert!(folder.join("Data/notes.txt").exists(), "non-pak kept");
        assert!(victim.exists(), ".. escape must not delete");
        assert!(victim2.exists(), "absolute/symlink escape must not delete");
        // Record rewritten atomically to exactly the current set.
        let written = std::fs::read_to_string(config.join("exported-paks/my_mod.txt")).unwrap();
        assert_eq!(written, "Data/keep.pak");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
