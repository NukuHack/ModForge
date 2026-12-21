//! Tests for `scan` (split out of `scan.rs` for readability).

use super::*;

fn report(failures: Vec<PakScanFailure>) -> PakScanReport {
    PakScanReport {
        source: "Tables.pak".to_owned(),
        parsed: 10,
        items: 42,
        by_kind: std::collections::BTreeMap::from([(ScanKind::Xml, 10)]),
        failed: failures,
    }
}

#[test]
fn adb_entries_parse_as_adb_and_count_fragments() {
    let adb = br#"<AnimDB><FragmentList><Door><Fragment GUID="a" /><Fragment GUID="b" /></Door></FragmentList></AnimDB>"#;
    assert_eq!(
        classify_entry("Animations/female_doors.adb", adb),
        Ok((ScanKind::Adb, 2))
    );
    assert_eq!(
        classify_entry("Animations/broken.adb", b"<AnimDB>"),
        Err(ScanFailureReason::AdbParseFailed)
    );
    // XML that is not an AnimDB is a failed .adb, not generic XML.
    assert_eq!(
        classify_entry("Animations/notadb.adb", b"<database />"),
        Err(ScanFailureReason::AdbParseFailed)
    );
}

#[test]
fn audit_flags_unused_xml_json_and_novel_adb_only() {
    let dir = crate::util::temp_dir("audit");
    std::fs::create_dir_all(dir.join("Animations")).unwrap();
    // Used: typed table rows.
    std::fs::write(
        dir.join("perk.xml"),
        r#"<database><perks version="1"><perk perk_id="p1" /></perks></database>"#,
    )
    .unwrap();
    // Used: localization table.
    std::fs::write(
        dir.join("text.xml"),
        "<Table><Row><Cell>k</Cell><Cell>k</Cell><Cell>v</Cell></Row></Table>",
    )
    .unwrap();
    // Unused XML shape, twice (grouped).
    for name in ["a.xml", "b.xml"] {
        std::fs::write(
            dir.join(name),
            r#"<Mystery version="1"><Widget /></Mystery>"#,
        )
        .unwrap();
    }
    // Unknown rows inside an otherwise used table.
    std::fs::write(
        dir.join("mixed.xml"),
        r#"<database><perks version="1"><perk perk_id="p1" /></perks><gadgets><gadget id="g1" /></gadgets></database>"#,
    )
    .unwrap();
    // JSON is accepted but not used yet.
    std::fs::write(dir.join("presets.json"), r#"{"presets": [],}"#).unwrap();
    // Novel ADB shape.
    std::fs::write(
        dir.join("Animations/novel.adb"),
        r#"<AnimDB FragDef="f" TagDef="t"><FragmentList><Idle><Fragment BlendOutDuration="0.2" GUID="g" Tags=""><FutureLayer /></Fragment></Idle></FragmentList></AnimDB>"#,
    )
    .unwrap();
    // Known-shape ADB: used, no finding.
    std::fs::write(
        dir.join("Animations/known.adb"),
        r#"<AnimDB FragDef="f" TagDef="t"><FragmentList><Idle><Fragment BlendOutDuration="0.2" GUID="g" Tags=""><AnimLayer><Blend ExitTime="0" StartTime="0" Duration="0" /></AnimLayer></Fragment></Idle></FragmentList></AnimDB>"#,
    )
    .unwrap();

    let report = audit_all_paks(&dir, 3);
    assert_eq!(report.used, 3, "{report:?}");
    assert_eq!(report.flagged_files, 5, "{report:?}");
    let by_signature: std::collections::HashMap<&str, &AuditFinding> = report
        .findings
        .iter()
        .map(|f| (f.signature.as_str(), f))
        .collect();
    let mystery = by_signature[".xml root=<Mystery> attrs=[version] children=[Widget]"];
    assert_eq!(mystery.category, AuditCategory::XmlUnused);
    assert_eq!(mystery.count, 2);
    assert_eq!(mystery.examples.len(), 2);
    assert_eq!(
        by_signature[".xml <database> unknown rows [gadgets/gadget]"].category,
        AuditCategory::XmlUnknownRows
    );
    assert_eq!(
        by_signature[".json object keys=[presets]"].category,
        AuditCategory::JsonUnused
    );
    assert_eq!(
        by_signature["unknown layer <FutureLayer>"].category,
        AuditCategory::AdbNovel
    );
    let text = audit_report_text(&report);
    assert!(text.contains("[xml-unused]"), "{text}");
    assert!(audit_report_json(&report).contains("\"adb-novel\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn snapshot_diff_reports_only_new_failures() {
    let old = report(vec![
        PakScanFailure {
            name: "a.xml".to_owned(),
            reason: ScanFailureReason::XmlParseFailed,
        },
        PakScanFailure {
            name: "tex.dds".to_owned(),
            reason: ScanFailureReason::SkippedBinary,
        },
    ]);
    let totals = PakScanTotals {
        sources: 1,
        parsed: 10,
        items: 42,
        failed: 2,
    };
    let snapshot = scan_snapshot_json(&[old], &totals);
    assert!(!snapshot.contains("tex.dds"), "skipped are noise");
    let new = report(vec![
        PakScanFailure {
            name: "a.xml".to_owned(),
            reason: ScanFailureReason::XmlParseFailed,
        },
        PakScanFailure {
            name: "b.xml".to_owned(),
            reason: ScanFailureReason::XmlParseFailed,
        },
    ]);
    assert_eq!(
        scan_snapshot_new_failures(&snapshot, &[new]),
        vec!["Tables.pak: b.xml — XML parse failed".to_owned()]
    );
    // Garbage snapshot: everything counts as new.
    assert_eq!(
        scan_snapshot_new_failures("nope", &[report(vec![])]).len(),
        0
    );
}

#[test]
fn lua_and_cfg_syntax_failures_are_reported() {
    // Broken Lua/cfg used to classify as parsed (decode only).
    classify_entry("a.lua", b"function f()\n").unwrap_err();
    classify_entry("a.lua", b"local s = \"unterminated\n").unwrap_err();
    classify_entry(
        "a.lua",
        b"-- function end in comment
local s = \"end\"
function f() return 1 end
",
    )
    .unwrap();
    classify_entry("a.cfg", b"bind f1\n").unwrap_err();
    classify_entry("a.cfg", b"r_VSync=1\nbind f1 cmd\n").unwrap();
    classify_entry("a.ini", b"[video\n").unwrap_err();
    classify_entry("a.ini", b"[video]\nwidth=1\n").unwrap();
}

#[test]
fn mid_pak_failure_keeps_partial_results() {
    let mut report = PakScanReport {
        source: "x.pak".to_owned(),
        ..PakScanReport::default()
    };
    report.record("a.xml", Ok((ScanKind::Xml, 3)));
    report.fail("b.xml", ScanFailureReason::XmlParseFailed);
    let report = finish_scan_report(report, Err(crate::error::Error::msg("boom")), || {
        panic!("partials exist: entry names must not be re-listed")
    });
    assert_eq!(report.parsed, 1);
    assert_eq!(report.items, 3);
    assert_eq!(report.failed.len(), 2);
    assert_eq!(report.failed[1].name, "(whole pak)");
    // Nothing recorded: every indexed entry fails, as before.
    let report = finish_scan_report(
        PakScanReport {
            source: "x.pak".to_owned(),
            ..PakScanReport::default()
        },
        Err(crate::error::Error::msg("boom")),
        || Ok(vec!["a.xml".to_owned(), "b.xml".to_owned()]),
    );
    assert_eq!(report.failed.len(), 2);
    assert_eq!(report.parsed, 0);
}
