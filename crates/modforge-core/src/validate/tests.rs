//! Tests for `validate` (split out of `validate.rs` for readability).

use super::*;
use crate::pak::write_pak;
use crate::util::temp_dir as temp;

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn manifest(dir: &Path, id: &str) {
    write(
        &dir.join("mod.manifest"),
        format!("<info><name>T</name><modid>{id}</modid></info>").as_bytes(),
    );
}

fn kinds(report: &ValidationReport) -> Vec<FindingKind> {
    report.findings.iter().map(|f| f.kind).collect()
}

#[test]
fn classify_table_entries() {
    use FindingKind as K;
    let cases = [
        ("Libs/Tables/rpg/perk.tbl", 0, Some(K::EmptyVanillaTbl)),
        ("libs/tables/PERK.TBL", 0, Some(K::EmptyVanillaTbl)),
        ("Libs/Tables/rpg/perk__mymod.tbl", 0, Some(K::EmptyPatchTbl)),
        ("Libs/Tables/rpg/perk.tbl", 12, Some(K::BinaryTbl)),
        ("Libs/Tables/rpg/perk__mymod.tbl", 12, Some(K::BinaryTbl)),
        ("Libs/Tables/item.xml", 5, Some(K::VanillaTableOverride)),
        ("Libs/Tables/item__mymod.xml", 5, None),
        ("Libs/Tables/item.txt", 0, None),
        ("Libs/Storm/x.xml", 5, None),
        ("Scripts/x.tbl", 0, None),
    ];
    for (inner, size, want) in cases {
        assert_eq!(classify_table_entry(inner, size), want, "{inner} {size}");
    }
    assert!(is_patch_table_name("a/b__c.xml"));
    assert!(!is_patch_table_name("a/b.xml"));
    assert!(!is_patch_table_name("a__b/c.xml"));
    assert!(!is_patch_table_name("a/__c.xml"), "no table named");
    assert!(!is_patch_table_name("a/b__.xml"), "no mod named");
    assert!(!is_patch_table_name("a/__.tbl"));
    assert!(is_patch_table_name("a/b_c__d_e.tbl"));
}

#[test]
fn validate_loose_and_pak_classes() {
    let dir = temp("validate-classes").join("mymod");
    manifest(&dir, "mymod");
    let tables = dir.join("Data/Libs/Tables/rpg");
    write(&tables.join("perk2perk_exclusivity.tbl"), b""); // crash class, loose
    write(&tables.join("perk__mymod.tbl"), b""); // info
    write(&tables.join("binary.tbl"), b"\x01\x02\x03"); // warning
    write(
        &tables.join("perk.xml"),
        b"<perks><perk id=\"\"/><perk id=\"x\"/></perks>", // override + dummy
    );
    write(
        &tables.join("item__mymod.xml"),
        b"<items><item id=\"a\"/></items>",
    );
    write(&tables.join("broken__mymod.xml"), b"<items><item></items>");
    // staging + non-Data files are not checked
    write(&dir.join("Data/_stage/Libs/Tables/staged.tbl"), b"");
    // A shipped _stage folder nested in the table tree is
    // content, not staging: its crash-class .tbl counts.
    write(&tables.join("_stage/nested.tbl"), b"");
    write(&dir.join("Libs/Tables/outside.tbl"), b"");
    let pak = dir.join("Data/mymod.pak");
    write_pak(
        &pak,
        &[
            ("Libs/Tables/rpg/loot.tbl".to_owned(), Vec::new()),
            ("Libs/Tables/rpg/loot__mymod.tbl".to_owned(), Vec::new()),
            ("Libs/Tables/buff.xml".to_owned(), b"<buffs/>".to_vec()),
            (
                "Libs/Tables/buff__mymod.xml".to_owned(),
                b"<buffs><buff id=\"\"/></buffs>".to_vec(),
            ),
            ("Scripts/x.lua".to_owned(), b"print(1)".to_vec()),
            // Staged scratch packed by accident: not checked.
            ("_stage/Libs/Tables/staged.tbl".to_owned(), Vec::new()),
        ],
    )
    .unwrap();

    let report = validate_mod_folder(&dir).unwrap();
    assert_eq!(report.mod_id.as_deref(), Some("mymod"));
    assert_eq!(report.paks, 1);
    assert_eq!(report.pak_entries, 6);
    assert_eq!(report.table_xml_checked, 5);
    assert!(report.has_errors());
    // sorted: errors first, then warnings, then info
    let severities: Vec<Severity> = report.findings.iter().map(Finding::severity).collect();
    let mut sorted = severities.clone();
    sorted.sort();
    assert_eq!(severities, sorted);
    for want in [
        FindingKind::EmptyVanillaTbl,
        FindingKind::EmptyPatchTbl,
        FindingKind::BinaryTbl,
        FindingKind::VanillaTableOverride,
        FindingKind::DummyEmptyIdRow,
        FindingKind::MalformedTableXml,
    ] {
        assert!(kinds(&report).contains(&want), "missing {want:?}");
    }
    // loose + pak + shipped-nested-_stage crash class
    assert_eq!(
        kinds(&report)
            .iter()
            .filter(|k| **k == FindingKind::EmptyVanillaTbl)
            .count(),
        3
    );
    let pak_finding = report
        .findings
        .iter()
        .find(|f| f.location() == "Data/mymod.pak:Libs/Tables/rpg/loot.tbl")
        .unwrap();
    assert_eq!(pak_finding.severity(), Severity::Error);
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["modId"], "mymod");
    assert!(json["errors"].as_u64().unwrap() >= 2);
    assert!(report.to_text().contains("FAIL"));
}

#[test]
fn validate_clean_and_manifest_problems() {
    let dir = temp("validate-clean").join("clean_mod");
    manifest(&dir, "clean_mod");
    write(
        &dir.join("Data/Libs/Tables/item__clean_mod.xml"),
        b"<items><item id=\"a\"/></items>",
    );
    let report = validate_mod_folder(&dir).unwrap();
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert!(!report.has_errors());
    assert!(report.to_text().contains("OK"));

    let bare = temp("validate-bare").join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let report = validate_mod_folder(&bare).unwrap();
    assert_eq!(kinds(&report), [FindingKind::MissingManifest]);
    assert!(report.has_errors());

    let bad = temp("validate-bad-manifest").join("bad");
    write(&bad.join("mod.manifest"), b"<info><modid></modid>");
    let report = validate_mod_folder(&bad).unwrap();
    assert_eq!(kinds(&report), [FindingKind::MalformedManifest]);

    let odd = temp("validate-odd-id").join("odd");
    manifest(&odd, "OddMod1");
    let report = validate_mod_folder(&odd).unwrap();
    assert_eq!(kinds(&report), [FindingKind::InvalidModId]);
    assert_eq!(report.mod_id.as_deref(), Some("OddMod1"));
    assert!(!report.has_errors(), "warnings alone are not errors");

    let Err(e) = validate_mod_folder(&dir.join("nope")) else {
        panic!("missing folder must error");
    };
    assert!(e.to_string().contains("not a mod folder"), "{e}");
}

#[test]
fn validate_broad_supports_warns_never_errors() {
    for (supports, broad) in [
        ("1.*", true),
        ("*", true),
        ("1.5*", false),
        ("1.5.*", false),
    ] {
        let dir = temp("validate-supports").join("m");
        write(
            &dir.join("mod.manifest"),
            format!(
                "<kcd_mod><info><name>T</name><modid>m</modid></info><supports><version>{supports}</version></supports></kcd_mod>"
            )
            .as_bytes(),
        );
        let report = validate_mod_folder(&dir).unwrap();
        assert_eq!(
            kinds(&report).contains(&FindingKind::BroadSupportsVersion),
            broad,
            "{supports}: {:?}",
            report.findings
        );
        assert!(!report.has_errors(), "{supports}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[test]
fn validate_digit_modid_warns_never_errors() {
    for (id, digit) in [("my_mod", false), ("zfast_forward_r3", true)] {
        let dir = temp("validate-digit-modid").join("m");
        manifest(&dir, id);
        let report = validate_mod_folder(&dir).unwrap();
        assert_eq!(
            kinds(&report).contains(&FindingKind::DigitModId),
            digit,
            "{id}: {:?}",
            report.findings
        );
        assert!(!report.has_errors(), "{id}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[test]
fn validate_unreadable_pak_and_dedupe() {
    let dir = temp("validate-pak").join("m");
    manifest(&dir, "m");
    write(&dir.join("Data/broken.pak"), b"not a zip at all");
    // write_pak refuses duplicate entries; craft the raw
    // zip a foreign tool could ship instead.
    {
        use std::io::Write as _;
        let file = std::fs::File::create(dir.join("Data/dup.pak")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for name in ["Libs/Tables/a.tbl", "libs/tables/A.TBL"] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(b"").unwrap();
        }
        zip.finish().unwrap();
    };
    let report = validate_mod_folder(&dir).unwrap();
    assert_eq!(
        kinds(&report)
            .iter()
            .filter(|k| **k == FindingKind::UnreadablePak)
            .count(),
        1
    );
    assert_eq!(
        kinds(&report)
            .iter()
            .filter(|k| **k == FindingKind::EmptyVanillaTbl)
            .count(),
        1,
        "case-variant duplicate entries dedupe to one finding"
    );
}

fn lang_table(keys: &[&str]) -> Vec<u8> {
    let rows: String = keys
        .iter()
        .map(|k| format!("<Row><Cell>{k}</Cell><Cell>{k}</Cell><Cell>text</Cell></Row>"))
        .collect();
    format!("<Table>{rows}</Table>").into_bytes()
}

#[test]
fn validate_lang_keys_missing_and_unused() {
    let dir = temp("validate-lang").join("langmod");
    manifest(&dir, "langmod");
    write(
        &dir.join("Data/Libs/Tables/item__langmod.xml"),
        b"<items>\
          <item id=\"a\" UIName=\"nm_present\" UIDesc=\"in_missing\" UIInfo=\"info_missing\">\
            <Text StringName=\"menu_missing\"/></item>\
          <item id=\"b\" uiname=\"nm_present\" Desc=\"literal text here\" UIDesc=\"\"/>\
          </items>",
    );
    write_pak(
        &dir.join("Data/langmod.pak"),
        &[(
            "Libs/Tables/perk__langmod.xml".to_owned(),
            b"<perks><perk perk_id=\"p\" perk_ui_name=\"nm_packed_missing\" \
              perk_ui_desc=\"nm_present\"/></perks>"
                .to_vec(),
        )],
    )
    .unwrap();
    // Defined: English text pak + loose German source folder.
    write_pak(
        &dir.join("Localization/English_xml.pak"),
        &[
            (
                "english_xml__langmod.xml".to_owned(),
                lang_table(&["nm_present", "xx_unused_en", "nm_vanilla_override"]),
            ),
            ("notes.txt".to_owned(), b"not a table".to_vec()),
        ],
    )
    .unwrap();
    write(
        &dir.join("Localization/German_xml/text__langmod.xml"),
        &lang_table(&["nm_present", "xx_unused_de"]),
    );
    // Not text localisation: the voice pak and Dialog/ XML
    // must not satisfy references.
    write_pak(
        &dir.join("Localization/English.pak"),
        &[("text.xml".to_owned(), lang_table(&["in_missing"]))],
    )
    .unwrap();
    write(
        &dir.join("Localization/Dialog/loose.xml"),
        &lang_table(&["info_missing"]),
    );

    let report = validate_mod_folder(&dir).unwrap();
    assert!(!report.has_errors(), "{:?}", report.findings);
    assert_eq!(report.lang_keys_referenced, 5);
    assert_eq!(report.lang_keys_defined, 4);

    let missing: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::MissingLangKey)
        .collect();
    assert_eq!(missing.len(), 2, "{:?}", report.findings);
    assert!(missing.iter().all(|f| f.severity() == Severity::Warning));
    let loose = missing
        .iter()
        .find(|f| f.location() == "Data/Libs/Tables/item__langmod.xml")
        .unwrap();
    assert_eq!(
        loose.detail,
        "3 key(s): in_missing, info_missing, menu_missing"
    );
    let packed = missing
        .iter()
        .find(|f| f.location() == "Data/langmod.pak:Libs/Tables/perk__langmod.xml")
        .unwrap();
    assert_eq!(packed.detail, "1 key(s): nm_packed_missing");

    let unused: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::UnusedLangKey)
        .collect();
    assert_eq!(unused.len(), 2, "{:?}", report.findings);
    assert!(unused.iter().all(|f| f.severity() == Severity::Info));
    let en = unused
        .iter()
        .find(|f| f.location() == "Localization/English_xml.pak:english_xml__langmod.xml")
        .unwrap();
    assert_eq!(en.detail, "2 key(s): nm_vanilla_override, xx_unused_en");
    let de = unused
        .iter()
        .find(|f| f.location() == "Localization/German_xml/text__langmod.xml")
        .unwrap();
    assert_eq!(de.detail, "1 key(s): xx_unused_de");

    let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["langKeysReferenced"], 5);
    assert_eq!(json["langKeysDefined"], 4);
    assert!(report
        .to_text()
        .contains("5 localisation key(s) referenced, 4 defined"));
}

#[test]
fn validate_lang_keys_no_localisation_unreadable_and_clean() {
    // References but no localisation at all: warning only
    // (base game may provide the keys), never an error,
    // and the sampled detail caps long key lists.
    let dir = temp("validate-lang-none").join("bare_lang");
    manifest(&dir, "bare_lang");
    let items: String = (0..10)
        .map(|i| format!("<item id=\"i{i}\" UIName=\"nm_missing_{i}\"/>"))
        .collect();
    write(
        &dir.join("Data/Libs/Tables/item__bare_lang.xml"),
        format!("<items>{items}</items>").as_bytes(),
    );
    let report = validate_mod_folder(&dir).unwrap();
    assert_eq!(kinds(&report), [FindingKind::MissingLangKey]);
    assert!(!report.has_errors());
    assert_eq!(report.lang_keys_defined, 0);
    assert!(report.findings[0]
        .detail
        .starts_with("10 key(s): nm_missing_0"));
    assert!(report.findings[0].detail.ends_with("(+2 more)"));

    // Unreadable text pak: error class, and its keys do
    // not silently satisfy the reference.
    let dir = temp("validate-lang-badpak").join("badpak");
    manifest(&dir, "badpak");
    write(
        &dir.join("Data/Libs/Tables/item__badpak.xml"),
        b"<items><item id=\"a\" UIName=\"nm_x\"/></items>",
    );
    write(&dir.join("Localization/English_xml.pak"), b"not a zip");
    let report = validate_mod_folder(&dir).unwrap();
    assert!(kinds(&report).contains(&FindingKind::UnreadablePak));
    assert!(kinds(&report).contains(&FindingKind::MissingLangKey));
    assert!(report.has_errors());

    // Defined (loose source) + referenced: fully clean.
    let dir = temp("validate-lang-clean").join("clean_lang");
    manifest(&dir, "clean_lang");
    write(
        &dir.join("Data/Libs/Tables/item__clean_lang.xml"),
        b"<items><item id=\"a\" UIName=\"nm_ok\" UIDesc=\"in_ok\"/></items>",
    );
    write(
        &dir.join("Localization/English_xml/text__clean_lang.xml"),
        &lang_table(&["nm_ok", "in_ok"]),
    );
    let report = validate_mod_folder(&dir).unwrap();
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.lang_keys_referenced, 2);
    assert_eq!(report.lang_keys_defined, 2);
}

#[test]
fn detect_framework_paths() {
    use Framework as F;
    let cases = [
        ("SoundFramework/pack.ini", Some(F::Sound)),
        ("Data/SoundFramework/Sub/PACK.INI", Some(F::Sound)),
        ("soundframework/readme.txt", None),
        ("Other/pack.ini", None),
        ("Libs/Animations/human__mymod.adb", Some(F::Animation)),
        ("Data/clipswaps__mymod.xml", Some(F::Animation)),
        ("x/y_controllerdefs__mymod.xml", Some(F::Animation)),
        // Whole-database .adb and plain patch tables are
        // ordinary mod content, not framework patches.
        ("Libs/Animations/human.adb", None),
        ("Libs/Tables/item__mymod.xml", None),
        ("clipswaps.xml", None),
        ("__mymod.adb", None),
        ("human__.adb", None),
    ];
    for (path, want) in cases {
        assert_eq!(detect_framework_path(path), want, "{path}");
    }
}

#[test]
fn validate_reports_framework_dependencies() {
    // Loose Sound pack + packed Animation patch: both
    // reported with exact evidence, neither is a finding
    // (no error, exit stays clean), text + JSON carry the
    // links. A whole-database .adb does not match.
    let dir = temp("validate-frameworks").join("fwmod");
    manifest(&dir, "fwmod");
    write(&dir.join("SoundFramework/voices.ini"), b"[pack]\n");
    write(&dir.join("Data/Libs/Animations/human.adb"), b"<adb/>");
    write_pak(
        &dir.join("Data/fwmod.pak"),
        &[
            (
                "Libs/Animations/human__fwmod.adb".to_owned(),
                b"<adb/>".to_vec(),
            ),
            (
                "Libs/Animations/clipswaps__fwmod.xml".to_owned(),
                b"<x/>".to_vec(),
            ),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    assert!(!report.has_errors(), "{:?}", report.findings);
    assert_eq!(report.frameworks.len(), 2, "{:?}", report.frameworks);
    assert_eq!(report.frameworks[0].framework, Framework::Sound);
    assert_eq!(report.frameworks[0].evidence, ["SoundFramework/voices.ini"]);
    assert_eq!(report.frameworks[1].framework, Framework::Animation);
    assert_eq!(
        report.frameworks[1].evidence,
        [
            "Data/fwmod.pak:Libs/Animations/clipswaps__fwmod.xml",
            "Data/fwmod.pak:Libs/Animations/human__fwmod.adb",
        ]
    );
    let text = report.to_text();
    assert!(text.contains("dependency [sound-framework]"), "{text}");
    assert!(text.contains("mods/3981"), "{text}");
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["frameworks"][0]["kind"], "sound-framework");
    assert_eq!(
        json["frameworks"][1]["evidence"].as_array().unwrap().len(),
        2
    );

    // Plain mod: no dependencies, empty JSON array.
    let dir = temp("validate-no-frameworks").join("plain");
    manifest(&dir, "plain");
    let report = validate_mod_folder(&dir).unwrap();
    assert!(report.frameworks.is_empty());
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["frameworks"].as_array().unwrap().len(), 0);
}

#[test]
fn validate_flags_truncated_main_dds_only() {
    // Loose + packed main .dds under a header: warning.
    // Split parts and a header-sized main: silent (parts
    // are payload; a parts-only mip override is legal).
    assert_eq!(
        classify_texture_entry("Libs/UI/x.dds", 127),
        Some(FindingKind::TruncatedDds)
    );
    assert_eq!(classify_texture_entry("Libs/UI/x.DDS", 128), None);
    assert_eq!(classify_texture_entry("Libs/UI/x.dds.1", 4), None);
    assert_eq!(classify_texture_entry("Libs/UI/x.dds.a", 4), None);

    let dir = temp("validate-truncated-dds").join("texmod");
    manifest(&dir, "texmod");
    write(&dir.join("Data/Libs/UI/loose.dds"), b"DDS ");
    write(&dir.join("Data/Libs/UI/part.dds.1"), b"mip!");
    write_pak(
        &dir.join("Data/texmod.pak"),
        &[
            ("Libs/UI/packed.dds".to_owned(), vec![0u8; 64]),
            ("Libs/UI/whole.dds".to_owned(), dds_header(0)),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let truncated: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::TruncatedDds)
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(truncated, ["Data/Libs/UI/loose.dds", "Libs/UI/packed.dds"]);
    assert!(!report.has_errors(), "warning only: {:?}", report.findings);
}

/// A minimal valid main-.dds header (64x64 DXT1, full mip
/// chain) plus `payload` bytes after it.
fn dds_header(payload: usize) -> Vec<u8> {
    let mut b = vec![0u8; 128 + payload];
    b[..4].copy_from_slice(b"DDS ");
    let put = |b: &mut [u8], off: usize, v: u32| {
        b[off..off + 4].copy_from_slice(&v.to_le_bytes());
    };
    put(&mut b, 4, 124); // header size
    put(&mut b, 8, 0x2_0000); // DDSD_MIPMAPCOUNT
    put(&mut b, 12, 64); // height
    put(&mut b, 16, 64); // width
    put(&mut b, 28, 7); // mips: 64..1
    put(&mut b, 76, 32); // pixel-format size
    put(&mut b, 80, 0x4); // DDPF_FOURCC
    b[84..88].copy_from_slice(b"DXT1");
    b
}

#[test]
fn validate_flags_invalid_dds_headers_loose_and_pak() {
    // Unit shapes first: valid + NPOT pass, each lying
    // field is named, under-a-header stays silent (the
    // truncated finding owns it).
    let valid = dds_header(64);
    assert_eq!(dds_header_problems(&valid, valid.len() as u64), None);
    let mut npot = dds_header(0);
    npot[12..16].copy_from_slice(&100u32.to_le_bytes());
    npot[16..20].copy_from_slice(&37u32.to_le_bytes());
    npot[28..32].copy_from_slice(&7u32.to_le_bytes());
    assert_eq!(dds_header_problems(&npot, 128), None, "NPOT is legal");
    assert_eq!(dds_header_problems(b"DDS ", 4), None);
    let mut bad = dds_header(0);
    bad[..4].copy_from_slice(b"PNG ");
    bad[28..32].copy_from_slice(&99u32.to_le_bytes());
    let problems = dds_header_problems(&bad, 128).unwrap();
    assert!(problems.contains("bad magic"), "{problems}");
    assert!(problems.contains("mip count 99"), "{problems}");
    let mut dx10 = dds_header(0);
    dx10[84..88].copy_from_slice(b"DX10");
    assert!(dds_header_problems(&dx10, 128)
        .unwrap()
        .contains("DX10 header cut off"));
    // Unused fields stay unflagged: mip count without
    // DDSD_MIPMAPCOUNT, and a DX10-looking union without
    // DDPF_FOURCC, are both legal headers.
    let mut unused = dds_header(0);
    unused[8..12].copy_from_slice(&0u32.to_le_bytes());
    unused[28..32].copy_from_slice(&99u32.to_le_bytes());
    unused[80..84].copy_from_slice(&0x41u32.to_le_bytes()); // DDPF_RGB|ALPHAPIXELS
    unused[84..88].copy_from_slice(b"DX10");
    assert_eq!(dds_header_problems(&unused, 128), None);
    let mut dx10_full = dds_header(20);
    dx10_full[84..88].copy_from_slice(b"DX10");
    dx10_full[128..132].copy_from_slice(&71u32.to_le_bytes());
    assert_eq!(dds_header_problems(&dx10_full, 148), None);

    // Loose + pak through the folder scan; split parts with
    // garbage are payload and stay silent, a valid packed
    // texture (payload beyond the prefix) is silent too.
    let dir = temp("validate-dds-header").join("texmod");
    manifest(&dir, "texmod");
    let mut loose_bad = dds_header(0);
    loose_bad[16..20].copy_from_slice(&0u32.to_le_bytes());
    write(&dir.join("Data/Libs/UI/loose_bad.dds"), &loose_bad);
    // Exact combined payload (64x64 DXT1 chain = 2744) and
    // a valid magic-trimmed alpha companion: the set check
    // must stay silent on both.
    write(&dir.join("Data/Libs/UI/good.dds"), &dds_header(2744));
    write(&dir.join("Data/Libs/UI/good.dds.a"), &dds_header(2744)[4..]);
    let mut packed_bad = dds_header(0);
    packed_bad[76..80].copy_from_slice(&16u32.to_le_bytes());
    write_pak(
        &dir.join("Data/texmod.pak"),
        &[
            ("Libs/UI/packed_bad.dds".to_owned(), packed_bad),
            ("Libs/UI/packed_good.dds".to_owned(), dds_header(2744)),
            ("Libs/UI/packed_part.dds.1".to_owned(), vec![0u8; 200]),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let invalid: Vec<(&str, &str)> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidDdsHeader)
        .map(|f| (f.path.as_str(), f.detail.as_str()))
        .collect();
    assert_eq!(invalid.len(), 2, "{:?}", report.findings);
    assert!(invalid
        .iter()
        .any(|(p, d)| p.ends_with("loose_bad.dds") && d.contains("zero dimension")));
    assert!(invalid
        .iter()
        .any(|(p, d)| *p == "Libs/UI/packed_bad.dds" && d.contains("pixel-format size 16")));
    assert!(!report.has_errors(), "warning only: {:?}", report.findings);
    assert!(report.to_json().contains("invalid-dds-header"));
}

/// Split set for the 64x64 DXT1 header above: main tail is
/// the smallest 3 mips (24 B), parts .1-.4 are 32/128/512/
/// 2048. `skip`/`resize`/`extra` mutate one aspect.
fn split_set(dir: &Path, stem: &str, skip: Option<u32>, resize: Option<(u32, usize)>) {
    write(&dir.join(format!("Data/{stem}.dds")), &dds_header(24));
    for (n, size) in [(1, 32), (2, 128), (3, 512), (4, 2048)] {
        if skip == Some(n) {
            continue;
        }
        let size = resize.filter(|(r, _)| *r == n).map_or(size, |(_, s)| s);
        write(&dir.join(format!("Data/{stem}.dds.{n}")), &vec![0u8; size]);
    }
}

fn set_findings(report: &ValidationReport) -> Vec<(&str, &str)> {
    report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::IncompleteDdsSet)
        .map(|f| (f.path.as_str(), f.detail.as_str()))
        .collect()
}

#[test]
fn validate_dds_split_set_consistency() {
    // Complete set + complete alpha companion: silent.
    let dir = temp("validate-dds-set-ok").join("texmod");
    manifest(&dir, "texmod");
    split_set(&dir, "Libs/UI/ok", None, None);
    write(&dir.join("Data/Libs/UI/ok.dds.a"), &dds_header(24)[4..]);
    for (n, size) in [(1, 32), (2, 128), (3, 512), (4, 2048)] {
        write(
            &dir.join(format!("Data/Libs/UI/ok.dds.{n}a")),
            &vec![0u8; size],
        );
    }
    // Forgiveness pins: main-only tail, parts-only override,
    // combined unsplit, NPOT combined — all silent.
    write(&dir.join("Data/Libs/UI/main_only.dds"), &dds_header(24));
    write(&dir.join("Data/Libs/UI/parts_only.dds.1"), &[0u8; 32]);
    write(&dir.join("Data/Libs/UI/combined.dds"), &dds_header(2744));
    let mut npot = dds_header(0);
    npot[12..16].copy_from_slice(&100u32.to_le_bytes());
    npot[16..20].copy_from_slice(&37u32.to_le_bytes());
    write(&dir.join("Data/Libs/UI/npot.dds"), &npot);
    let report = validate_mod_folder(&dir).unwrap();
    assert_eq!(set_findings(&report), [], "{:?}", report.findings);

    // Hole, mis-sized part, extra + inert parts, truncated
    // alpha, alpha dimension mismatch: one warning per set.
    let dir = temp("validate-dds-set-bad").join("texmod");
    manifest(&dir, "texmod");
    split_set(&dir, "Libs/UI/gap", Some(2), None);
    split_set(&dir, "Libs/UI/missized", None, Some((1, 100)));
    split_set(&dir, "Libs/UI/extra", None, None);
    write(&dir.join("Data/Libs/UI/extra.dds.5"), &[0u8; 8]);
    write(&dir.join("Data/Libs/UI/extra.dds.0"), &[0u8; 8]);
    write(&dir.join("Data/Libs/UI/badalpha.dds"), &dds_header(2744));
    write(&dir.join("Data/Libs/UI/badalpha.dds.a"), &[0u8; 100]);
    write(&dir.join("Data/Libs/UI/dimalpha.dds"), &dds_header(2744));
    let mut alpha32 = dds_header(696);
    alpha32[12..16].copy_from_slice(&32u32.to_le_bytes());
    alpha32[16..20].copy_from_slice(&32u32.to_le_bytes());
    alpha32[28..32].copy_from_slice(&6u32.to_le_bytes());
    write(&dir.join("Data/Libs/UI/dimalpha.dds.a"), &alpha32[4..]);
    // Truncated combined payload: tail matches no chain tail.
    write(&dir.join("Data/Libs/UI/short.dds"), &dds_header(1000));
    let report = validate_mod_folder(&dir).unwrap();
    let found = set_findings(&report);
    assert_eq!(found.len(), 6, "{found:?}");
    let detail = |stem: &str| {
        found
            .iter()
            .find(|(p, _)| p.contains(stem))
            .map(|(_, d)| *d)
            .unwrap_or_else(|| panic!("no finding for {stem}: {found:?}"))
    };
    assert!(
        detail("gap").contains("missing part(s) .2"),
        "{}",
        detail("gap")
    );
    assert!(
        detail("missized").contains(".1 is 100 bytes, want 32"),
        "{}",
        detail("missized")
    );
    assert!(
        detail("extra").contains(".5 shipped"),
        "{}",
        detail("extra")
    );
    assert!(
        detail("extra").contains(".0 is never loaded"),
        "{}",
        detail("extra")
    );
    assert!(
        detail("badalpha").contains("shorter than its 124-byte header"),
        "{}",
        detail("badalpha")
    );
    assert!(
        detail("dimalpha").contains("alpha companion is 32x32, colour main is 64x64"),
        "{}",
        detail("dimalpha")
    );
    assert!(
        detail("short").contains("matching no mip-chain tail"),
        "{}",
        detail("short")
    );
    assert!(!report.has_errors(), "warning only");
    assert!(report.to_json().contains("incomplete-dds-set"));
}

#[test]
fn validate_dds_split_set_cross_origin_and_pak() {
    // Main + .1 loose, .2-.4 in a pak: the VFS overlays
    // them, so no missing-part warning. A pak-internal gap
    // still warns.
    let dir = temp("validate-dds-set-xorigin").join("texmod");
    manifest(&dir, "texmod");
    write(&dir.join("Data/Libs/UI/cross.dds"), &dds_header(24));
    write(&dir.join("Data/Libs/UI/cross.dds.1"), &[0u8; 32]);
    write_pak(
        &dir.join("Data/texmod.pak"),
        &[
            ("Libs/UI/cross.dds.2".to_owned(), vec![0u8; 128]),
            ("Libs/UI/cross.dds.3".to_owned(), vec![0u8; 512]),
            ("Libs/UI/cross.dds.4".to_owned(), vec![0u8; 2048]),
            ("Libs/UI/pakgap.dds".to_owned(), dds_header(24)),
            ("Libs/UI/pakgap.dds.1".to_owned(), vec![0u8; 32]),
            ("Libs/UI/pakgap.dds.3".to_owned(), vec![0u8; 512]),
            ("Libs/UI/pakgap.dds.4".to_owned(), vec![0u8; 2048]),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let found = set_findings(&report);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "Libs/UI/pakgap.dds");
    assert!(found[0].1.contains("missing part(s) .2"), "{}", found[0].1);
}

#[test]
fn parse_validate_args_shapes() {
    let args = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        parse_validate_args(&args(&["Mods/x"])),
        Some((PathBuf::from("Mods/x"), false))
    );
    assert_eq!(
        parse_validate_args(&args(&["Mods/x", "--json"])),
        Some((PathBuf::from("Mods/x"), true))
    );
    assert_eq!(
        parse_validate_args(&args(&["--json", "Mods/x"])),
        Some((PathBuf::from("Mods/x"), true))
    );
    assert_eq!(parse_validate_args(&args(&[])), None);
    assert_eq!(parse_validate_args(&args(&["--json"])), None);
    assert_eq!(parse_validate_args(&args(&["a", "b"])), None);
    assert_eq!(parse_validate_args(&args(&["a", "--yaml"])), None);
    assert_eq!(parse_validate_args(&args(&["a", "--json", "--json"])), None);
    assert_eq!(
        parse_validate_args(&args(&["--", "-weird"])),
        Some((PathBuf::from("-weird"), false))
    );
    assert_eq!(
        parse_validate_args(&args(&["--json", "--", "-weird"])),
        Some((PathBuf::from("-weird"), true))
    );
}

/// Fuzz corpus for the DDS header paths: deterministic
/// mutations (every truncation, single-byte flips across
/// the header, extreme field values) must never panic in
/// the validator or the decoder — lying headers are
/// reported/errored, not crashed on. A successful decode
/// must be internally consistent.
#[test]
fn dds_header_fuzz_corpus_never_panics() {
    let valid = dds_header(2744);
    let check = |bytes: &[u8]| {
        let _ = dds_header_problems(bytes, bytes.len() as u64);
        if let Ok(rgba) = crate::tex::codec::decode_dds(bytes) {
            assert_eq!(
                rgba.pixels.len(),
                rgba.width as usize * rgba.height as usize * 4,
                "decoded size must match dimensions"
            );
        }
    };
    // Every truncation of a valid texture.
    for len in 0..=valid.len() {
        check(&valid[..len]);
    }
    // Single-byte flips at every header offset.
    for off in 0..148.min(valid.len()) {
        for value in [0x00, 0xFF, 0x7F] {
            let mut mutated = valid.clone();
            mutated[off] = value;
            check(&mutated);
        }
    }
    // Extreme field values in every u32 header slot.
    for off in (0..128).step_by(4) {
        for value in [0, 1, u32::MAX, 0x8000_0000] {
            let mut mutated = valid.clone();
            mutated[off..off + 4].copy_from_slice(&value.to_le_bytes());
            check(&mutated);
        }
    }
    // Deterministic random garbage + random mutations.
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..2_000 {
        let len = (next() % 600) as usize;
        let garbage: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        check(&garbage);
        let mut mutated = valid.clone();
        for _ in 0..8 {
            let off = (next() as usize) % mutated.len();
            mutated[off] = next() as u8;
        }
        check(&mutated);
    }
}

#[test]
fn const_enum_names_are_byte_identical() {
    // Snapshot of every converted enum's strings vs the
    // hand-written converters they replaced.
    assert_eq!(Severity::NAMES, ["error", "warning", "info"]);
    assert_eq!(
        FindingKind::NAMES,
        [
            "empty-vanilla-tbl",
            "empty-patch-tbl",
            "binary-tbl",
            "invalid-binary-tbl",
            "vanilla-table-override",
            "dummy-empty-id-row",
            "missing-lua-entry-point",
            "malformed-table-xml",
            "foreign-table-row",
            "missing-manifest",
            "malformed-manifest",
            "invalid-mod-id",
            "digit-mod-id",
            "broad-supports-version",
            "unreadable-pak",
            "missing-lang-key",
            "unused-lang-key",
            "truncated-dds",
            "invalid-dds-header",
            "multiple-data-paks",
            "incomplete-dds-set",
            "patch-table-suffix-mismatch",
            "storm-suffix-mismatch",
            "localization-patch-mismatch",
            "shadowed-pak-entry",
            "invalid-cfg-comment",
            "sound-pack-problem",
            "animation-patch-problem",
            "incomplete-pak-split",
            "native-binary",
            "invalid-movie-header",
            "invalid-chunk-table",
            "invalid-image-header",
            "schema-violation",
            "schema-unknown-attribute",
            "loose-overrides-pak",
        ]
    );
    assert_eq!(Framework::NAMES, ["sound-framework", "animation-framework"]);
    assert_eq!(Framework::Sound.label(), "Sound Framework");
    assert_eq!(
        crate::catalog::Check::NAMES,
        [
            "Game data",
            "Item type",
            "GUID",
            "Name",
            "Override",
            "Attribute",
            "Required",
            "Value",
            "Balance",
            "Duplicate",
            "Manifest",
        ]
    );
    assert_eq!(
        crate::services::ScanKind::NAMES,
        [
            "adb", "mtl", "bspace", "cdf", "game-xml", "prefab", "skald", "commands", "xml", "ent",
            "json", "lua", "cfg", "text",
        ]
    );
    assert_eq!(
        crate::services::AuditCategory::NAMES,
        [
            "parse-failed",
            "xml-unknown-rows",
            "adb-novel",
            "mtl-novel",
            "format-novel",
            "json-unused",
            "xml-unused",
        ]
    );
    assert_eq!(
        crate::mod_merge::ConflictKind::NAMES,
        [
            "Config",
            "Text",
            "Icon",
            "Item attribute",
            "Item",
            "Duplicate id",
            "File",
            "Animation DB",
            "XML",
            "Lua",
        ]
    );
    assert_eq!(
        crate::mod_merge::AdbChange::NAMES,
        ["= vanilla", "changed", "added", "removed", "no vanilla"]
    );
    assert_eq!(
        crate::mod_merge::LooseStrategy::NAMES,
        [
            "Manual pick",
            "Whatever (last wins)",
            "Keep all (rename)",
            "Sum by (combine text)",
        ]
    );
    assert_eq!(
        crate::mods::LoadoutSlot::NAMES,
        [
            "Savefile 1",
            "Savefile 2",
            "Savefile 3",
            "Savefile 4",
            "Savefile 5",
        ]
    );
    assert_eq!(crate::conflicts::Source::NAMES, ["Local", "Workshop"]);
}

#[test]
fn validate_multiple_data_paks_warns_single_silent() {
    let dir = temp("validate-multi-pak").join("mymod");
    manifest(&dir, "mymod");
    write_pak(
        &dir.join("Data/a.pak"),
        &[("Scripts/a.lua".into(), b"-- a".to_vec())],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    assert!(
        !kinds(&report).contains(&FindingKind::MultipleDataPaks),
        "single Data pak is the Workshop form: {:?}",
        report.findings
    );
    write_pak(
        &dir.join("Data/b.pak"),
        &[("Scripts/b.lua".into(), b"-- b".to_vec())],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let finding = report
        .findings
        .iter()
        .find(|f| f.kind == FindingKind::MultipleDataPaks)
        .expect("two Data paks warn");
    assert_eq!(finding.severity(), Severity::Warning);
    assert!(finding.detail.contains("Data/a.pak"), "{}", finding.detail);
    assert!(finding.detail.contains("Data/b.pak"), "{}", finding.detail);
    assert!(
        report.to_text().contains("Pak merge"),
        "{}",
        report.to_text()
    );
}

#[test]
fn patch_suffix_must_match_modid() {
    // Game log 2026-12-24: only <table>__<modid> patches
    // apply; buff__zz_better_combat_training in modid
    // better_combat_training never appeared.
    let dir = temp("validate-suffix").join("better_combat_training");
    manifest(&dir, "better_combat_training");
    write_pak(
        &dir.join("Data/zz.pak"),
        &[
            (
                "Libs/Tables/rpg/buff__zz_better_combat_training.xml".into(),
                b"<buffs/>".to_vec(),
            ),
            (
                "Libs/Tables/rpg/buff__better_combat_training.xml".into(),
                b"<buffs/>".to_vec(),
            ),
            (
                "Libs/Tables/rpg/perk__BETTER_COMBAT_TRAINING.xml".into(),
                b"<perks/>".to_vec(),
            ),
        ],
    )
    .unwrap();
    // Loose shape too.
    write(
        &dir.join("Data/Libs/Tables/rpg/perk__other_mod.xml"),
        b"<perks/>",
    );
    let report = validate_mod_folder(&dir).unwrap();
    let mismatches: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::PatchTableSuffixMismatch)
        .collect();
    assert_eq!(mismatches.len(), 2, "{:?}", report.findings);
    assert!(
        mismatches
            .iter()
            .any(|f| f.detail.contains("zz_better_combat_training")),
        "{mismatches:?}"
    );
}

#[test]
fn localization_patch_must_be_text_double_underscore_modid() {
    // Game log 2026-12-24: only text*__<modid>.xml loads.
    let dir = temp("validate-loc-suffix").join("zfast_forward");
    manifest(&dir, "zfast_forward_r");
    write_pak(
        &dir.join("Localization/English_xml.pak"),
        &[
            // suffix is the folder-ish old id, not the modid
            ("text__zfast_forward.xml".into(), b"<Table/>".to_vec()),
            // correct patch
            ("text__zfast_forward_r.xml".into(), b"<Table/>".to_vec()),
            ("text_ui__zfast_forward_r.xml".into(), b"<Table/>".to_vec()),
            // vanilla override: different mechanism, passes
            ("text_ui_items.xml".into(), b"<Table/>".to_vec()),
            ("text_rich_presence.xml".into(), b"<Table/>".to_vec()),
            // single-underscore patch attempt
            ("text_zfast_forward_r.xml".into(), b"<Table/>".to_vec()),
            // old-mod shape
            (
                "English_xml_MagusRightMouseButton.xml".into(),
                b"<Table/>".to_vec(),
            ),
            // not a text_ name: not this checker's business
            ("kcd2.xml".into(), b"<Table/>".to_vec()),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let mismatches: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::LocalizationPatchMismatch)
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(
        mismatches,
        [
            "English_xml_MagusRightMouseButton.xml",
            "text__zfast_forward.xml",
            "text_zfast_forward_r.xml"
        ],
        "{:?}",
        report.findings
    );
}

#[test]
fn shadowed_inner_path_names_lexicographic_winner() {
    // small_perks shape: perk__small_perks.xml in many
    // paks, only the lexicographically last copy applies.
    let dir = temp("validate-shadow").join("small_perks");
    manifest(&dir, "small_perks");
    for pak in ["small_perks", "small_perks_dup2", "small_perks_dup10"] {
        write_pak(
            &dir.join(format!("Data/{pak}.pak")),
            &[
                (
                    "Libs/Tables/rpg/perk__small_perks.xml".into(),
                    b"<perks/>".to_vec(),
                ),
                (format!("Scripts/{pak}.lua"), b"-- x".to_vec()),
            ],
        )
        .unwrap();
    }
    // Localisation repeats across languages are normal.
    for lang in ["English", "Czech"] {
        write_pak(
            &dir.join(format!("Localization/{lang}_xml.pak")),
            &[("text__small_perks.xml".into(), b"<Table/>".to_vec())],
        )
        .unwrap();
    }
    let report = validate_mod_folder(&dir).unwrap();
    let shadowed: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::ShadowedPakEntry)
        .collect();
    assert_eq!(shadowed.len(), 1, "{:?}", report.findings);
    let finding = shadowed[0];
    assert_eq!(finding.path, "Libs/Tables/rpg/perk__small_perks.xml");
    // dup2 sorts after dup10 lexicographically: it wins.
    assert_eq!(
        finding.origin,
        Origin::Pak("Data/small_perks_dup2.pak".to_owned())
    );
    assert!(finding.detail.contains("3 Data paks"), "{}", finding.detail);
    assert!(
        finding.detail.contains("small_perks_dup2.pak wins"),
        "{}",
        finding.detail
    );
}

#[test]
fn invalid_cfg_comments_warn_once_per_file() {
    let dir = temp("validate-cfg-comments").join("mymod");
    manifest(&dir, "mymod");
    write(
        &dir.join("mod.cfg"),
        b"// header\n# old style\n; fine\nr_VSync=1 // trailing\n",
    );
    let report = validate_mod_folder(&dir).unwrap();
    let findings: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidCfgComment)
        .collect();
    assert_eq!(findings.len(), 1, "{:?}", report.findings);
    assert!(
        findings[0].detail.contains("'//'"),
        "{}",
        findings[0].detail
    );
    assert!(findings[0].detail.contains("'#'"), "{}", findings[0].detail);
}

#[test]
fn storm_suffix_must_match_modid() {
    // automatic_greetings renamed to auto_greeting: the
    // storm__automatic_greetings.xml left behind never
    // loads (same __<modid> rule as patch tables).
    let dir = temp("validate-storm-suffix").join("automatic_greetings");
    manifest(&dir, "auto_greeting");
    write_pak(
        &dir.join("Data/automatic_greetings.pak"),
        &[
            (
                "libs/Storm/storm__automatic_greetings.xml".into(),
                b"<storm/>".to_vec(),
            ),
            (
                "libs/Storm/contexts/automatic_greetings.xml".into(),
                b"<storm/>".to_vec(),
            ),
            (
                "Libs/Storm/storm__auto_greeting.xml".into(),
                b"<storm/>".to_vec(),
            ),
        ],
    )
    .unwrap();
    // Loose shape too.
    write(
        &dir.join("Data/Libs/Storm/storm__other_mod.xml"),
        b"<storm/>",
    );
    let report = validate_mod_folder(&dir).unwrap();
    let mismatches: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::StormSuffixMismatch)
        .collect();
    assert_eq!(mismatches.len(), 2, "{:?}", report.findings);
    assert!(
        mismatches.iter().all(|f| f.severity() == Severity::Warning),
        "{mismatches:?}"
    );
}

#[test]
fn foreign_table_rows_are_an_error() {
    // Hand-merged pak shape (2026-12-25): perk rows appended
    // inside <buffs> in buff__<mod>.xml; the game database
    // loader rejects the table.
    let dir = temp("validate-foreign-rows").join("all_perks");
    manifest(&dir, "all_perks");
    let pak = dir.join("Data/all_perks.pak");
    std::fs::create_dir_all(pak.parent().unwrap()).unwrap();
    write_pak(
        &pak,
        &[
            (
                "Libs/Tables/rpg/buff__all_perks.xml".into(),
                b"<database><buffs version=\"1\">\
                  <buff buff_id=\"b1\"/><perk perk_id=\"p1\"/><perk perk_id=\"p2\"/>\
                  </buffs></database>"
                    .to_vec(),
            ),
            (
                "Libs/Tables/rpg/perk__all_perks.xml".into(),
                b"<database><perks version=\"1\"><perk perk_id=\"p3\"/></perks></database>"
                    .to_vec(),
            ),
            // Registered composite row in its own group/file:
            // not foreign.
            (
                "Libs/Tables/rpg/perk_companion__all_perks.xml".into(),
                b"<database><perk_companions version=\"1\">\
                  <perk_companion companion_type_id=\"0\" forward_perk_id=\"f1\" perk_id=\"p1\"/>\
                  </perk_companions></database>"
                    .to_vec(),
            ),
            // Legitimately mixed table: item classes share
            // ItemClasses/item. Generic unknown rows unjudged.
            (
                "Libs/Tables/item__all_perks.xml".into(),
                b"<database><ItemClasses version=\"8\">\
                  <MeleeWeapon Id=\"w1\"/><Armor Id=\"a1\"/><custom_row id=\"c1\"/>\
                  </ItemClasses></database>"
                    .to_vec(),
            ),
        ],
    )
    .unwrap();
    // Loose: right group, wrong file.
    write(
        &dir.join("Data/Libs/Tables/rpg/buff__loose.xml"),
        b"<database><perks version=\"1\"><perk perk_id=\"p4\"/></perks></database>",
    );
    let report = validate_mod_folder(&dir).unwrap();
    let foreign: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::ForeignTableRow)
        .collect();
    assert_eq!(foreign.len(), 2, "{:?}", report.findings);
    assert!(foreign.iter().all(|f| f.kind.severity() == Severity::Error));
    assert!(
        foreign
            .iter()
            .any(|f| f.detail.contains("2 <perk> row(s) in <buffs>")),
        "{foreign:?}"
    );
    assert!(
        foreign
            .iter()
            .any(|f| f.detail.contains("1 <perk> row(s) in <perks>")),
        "{foreign:?}"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn patch_tbl_rename_and_suffix_mismatch() {
    assert_eq!(
        patch_tbl_renamed("Libs/Tables/rpg/perk__old.tbl", "all_perks").as_deref(),
        Some("Libs/Tables/rpg/perk__all_perks.tbl")
    );
    assert_eq!(
        patch_tbl_renamed(r"libs\tables\rpg\buff__old.TBL", "all_perks").as_deref(),
        Some("libs/tables/rpg/buff__all_perks.tbl")
    );
    // Already the modid, vanilla-named, and non-table .tbl
    // never rename.
    assert_eq!(
        patch_tbl_renamed("Libs/Tables/perk__all_perks.tbl", "all_perks"),
        None
    );
    assert_eq!(
        patch_tbl_renamed("Libs/Tables/perk__ALL_PERKS.tbl", "all_perks"),
        None
    );
    assert_eq!(patch_tbl_renamed("Libs/Tables/perk.tbl", "all_perks"), None);
    assert_eq!(
        patch_tbl_renamed("Scripts/perk__old.tbl", "all_perks"),
        None
    );

    // A shadow carried alone under a source suffix warns
    // like the patch XML would (loose + pak).
    let dir = temp("validate-tbl-suffix").join("all_perks");
    manifest(&dir, "all_perks");
    write(&dir.join("Data/Libs/Tables/rpg/perk__big_perks.tbl"), b"");
    write_pak(
        &dir.join("Data/all_perks.pak"),
        &[(
            "Libs/Tables/rpg/buff__merged_mod_aqmltcvt.tbl".to_owned(),
            Vec::new(),
        )],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    assert_eq!(
        kinds(&report)
            .iter()
            .filter(|k| **k == FindingKind::PatchTableSuffixMismatch)
            .count(),
        2,
        "{:?}",
        report.findings
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn template_rows_and_missing_lua_entry_point() {
    // nukuhack's merged_perks: template rows with empty
    // perk_id (not literal id="") and Scripts/Mods/*.lua
    // with no merged_perks.lua entry point.
    let dir = temp("validate-template-lua").join("merged_perks");
    manifest(&dir, "merged_perks");
    write_pak(
        &dir.join("Data/merged_perks.pak"),
        &[
            (
                "Libs/Tables/rpg/perk__merged_perks.xml".to_owned(),
                b"<database><perks><perk perk_id=\"a\"/><perk perk_id=\"\" perk_name=\"\"/>\
                  <perk perk_id=\"\"/></perks></database>"
                    .to_vec(),
            ),
            (
                "Libs/Tables/rpg/perk_companion__merged_perks.xml".to_owned(),
                b"<database><perk_companions>\
                  <perk_companion companion_type_id=\"\" forward_perk_id=\"\" perk_id=\"\"/>\
                  <perk_companion companion_type_id=\"0\" forward_perk_id=\"f\" perk_id=\"\"/>\
                  </perk_companions></database>"
                    .to_vec(),
            ),
        ],
    )
    .unwrap();
    write_pak(
        &dir.join("Data/data.pak"),
        &[
            (
                "Scripts/Mods/armdayperk.lua".to_owned(),
                b"-- armday".to_vec(),
            ),
            ("Scripts/Mods/elp.lua".to_owned(), b"-- elp".to_vec()),
            (
                "Scripts/Mods/elp_weapons.lua".to_owned(),
                b"-- weapons".to_vec(),
            ),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let dummies: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::DummyEmptyIdRow)
        .collect();
    assert_eq!(dummies.len(), 2, "{:?}", report.findings);
    assert!(
        dummies.iter().all(|f| f.detail == "2 row(s)"),
        "{dummies:?}"
    );
    let missing: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::MissingLuaEntryPoint)
        .collect();
    assert_eq!(missing.len(), 1, "{:?}", report.findings);
    assert_eq!(missing[0].severity(), Severity::Warning);
    assert!(
        missing[0].detail.contains("armdayperk.lua"),
        "{}",
        missing[0].detail
    );

    // Entry point present (loose): no finding.
    write(
        &dir.join("Data/Scripts/Mods/merged_perks.lua"),
        b"Script.LoadScript(\"Scripts/Mods/armdayperk.lua\")",
    );
    let report = validate_mod_folder(&dir).unwrap();
    assert!(
        !kinds(&report).contains(&FindingKind::MissingLuaEntryPoint),
        "{:?}",
        report.findings
    );
}

#[test]
fn validate_flags_invalid_movie_headers_loose_and_pak() {
    let dir = temp("validate-movies").join("mymod");
    manifest(&dir, "mymod");
    // Corrupt loose .gfx (wrong signature) and a valid
    // loose .bk2 header (44-byte header + frame index).
    write(&dir.join("Data/Libs/UI/hud.gfx"), b"NOPE not a movie");
    let mut bk2 = Vec::new();
    bk2.extend_from_slice(b"KB2j");
    for value in [0u32, 1, 10, 1, 320, 240, 30, 1, 0, 0] {
        bk2.extend_from_slice(&value.to_le_bytes());
    }
    bk2.resize(44 + 8 + 10, 0);
    let total = bk2.len() as u32;
    bk2[4..8].copy_from_slice(&(total - 8).to_le_bytes());
    write(&dir.join("Data/Video/intro.bk2"), &bk2);
    // Corrupt packed .bk2 (truncated) and valid packed
    // .gfx: declared length must be checked against the
    // pak index size, not the read prefix.
    let mut gfx = b"GFX\x0a".to_vec();
    gfx.extend_from_slice(&0u32.to_le_bytes());
    // RECT 2000x1000 twips at 12 field bits + rate/count.
    let mut bits: Vec<bool> = Vec::new();
    let mut push = |value: u32, count: usize| {
        for i in (0..count).rev() {
            bits.push((value >> i) & 1 == 1);
        }
    };
    push(12, 5);
    push(0, 12);
    push(2000, 12);
    push(0, 12);
    push(1000, 12);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    gfx.extend(
        bits.chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, b| (acc << 1) | u8::from(*b))),
    );
    gfx.extend_from_slice(&(30u16 << 8).to_le_bytes());
    gfx.extend_from_slice(&1u16.to_le_bytes());
    let gfx_len = gfx.len() as u32;
    gfx[4..8].copy_from_slice(&gfx_len.to_le_bytes());
    write_pak(
        &dir.join("Data/mymod.pak"),
        &[
            ("Video/broken.bk2".to_owned(), b"KB2j".to_vec()),
            ("Libs/UI/ok.gfx".to_owned(), gfx),
        ],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let movies: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidMovieHeader)
        .collect();
    assert_eq!(movies.len(), 2, "{:?}", report.findings);
    assert!(
        movies
            .iter()
            .any(|f| f.path.contains("hud.gfx") && f.detail.contains("not GFX/CFX")),
        "{movies:?}"
    );
    assert!(
        movies
            .iter()
            .any(|f| f.path.contains("broken.bk2") && f.detail.contains("truncated header")),
        "{movies:?}"
    );
    assert_eq!(
        FindingKind::InvalidMovieHeader.severity(),
        Severity::Warning
    );
    assert_eq!(
        FindingKind::InvalidMovieHeader.name(),
        "invalid-movie-header"
    );
}

#[test]
fn validate_flags_invalid_chunk_tables_loose_and_pak() {
    let dir = temp("validate-crch").join("mymod");
    manifest(&dir, "mymod");
    // Valid loose .cgf: CrCh + 0x746 + one mesh chunk.
    let mut cgf = Vec::new();
    cgf.extend_from_slice(b"CrCh");
    cgf.extend_from_slice(&0x746i32.to_le_bytes());
    cgf.extend_from_slice(&1i32.to_le_bytes());
    cgf.extend_from_slice(&16i32.to_le_bytes());
    cgf.extend_from_slice(&0x1000i16.to_le_bytes());
    cgf.extend_from_slice(&0x800i16.to_le_bytes());
    cgf.extend_from_slice(&1i32.to_le_bytes());
    cgf.extend_from_slice(&4i32.to_le_bytes());
    cgf.extend_from_slice(&32i32.to_le_bytes());
    cgf.extend_from_slice(b"mesh");
    write(&dir.join("Data/Objects/ok.cgf"), &cgf);
    // Corrupt loose .dba (not CrCh) and a packed .caf whose
    // chunk payload runs past the entry size.
    write(
        &dir.join("Data/Animations/bad.dba"),
        b"NOPE not a chunk file",
    );
    // .cax is a CAXCACHE geometry cache, never a chunk
    // table; .anm/.img are CrCh and do get checked.
    write(
        &dir.join("Data/Objects/flag.cax"),
        b"CAXCACHE\x01\xf5\x0aD\xfe\xdeA\x16cache-bytes",
    );
    write(&dir.join("Data/Animations/bad.anm"), b"NOPE anm");
    // CryTek-magic .anm is a recognized variant, never a
    // broken chunk table (real chest-a_open.anm shape).
    write(
        &dir.join("Data/Animations/chest-a_open.anm"),
        b"CryTek\0\0\0\0\xff\xffE\x07\0\0\xe8\x02\0\0W:\\WH\\chest_01.max\0Tue Mar 17 11:24:17 2015\0",
    );
    write(&dir.join("Data/Animations/bad.img"), b"NOPE img");
    let mut caf = cgf.clone();
    caf[16 + 8..16 + 12].copy_from_slice(&i32::MAX.to_le_bytes());
    write_pak(
        &dir.join("Data/mymod.pak"),
        &[("Animations/broken.caf".to_owned(), caf)],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let tables: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidChunkTable)
        .collect();
    assert_eq!(tables.len(), 4, "{:?}", report.findings);
    assert!(
        !tables.iter().any(|f| f.path.contains("flag.cax")),
        "{tables:?}"
    );
    assert!(
        !tables.iter().any(|f| f.path.contains("chest-a_open")),
        "{tables:?}"
    );
    assert!(
        tables
            .iter()
            .any(|f| f.path.contains("bad.dba") && f.detail.contains("not CrCh magic")),
        "{tables:?}"
    );
    assert!(
        tables
            .iter()
            .any(|f| f.path.contains("broken.caf") && f.detail.contains("runs past")),
        "{tables:?}"
    );
    assert_eq!(FindingKind::InvalidChunkTable.severity(), Severity::Warning);
    assert_eq!(FindingKind::InvalidChunkTable.name(), "invalid-chunk-table");
}

#[test]
fn validate_warns_bogus_dqt_jpeg_loose_and_pak() {
    let dir = temp("validate-jpeg").join("mymod");
    manifest(&dir, "mymod");
    // Minimal JPEG header: SOI + DQT (bogus 0x1f header
    // over 64 values) + EOI. Header check only.
    let mut bogus = vec![0xff, 0xd8, 0xff, 0xdb, 0x00, 0x43, 0x1f];
    bogus.extend_from_slice(&[16u8; 64]);
    bogus.extend_from_slice(&[0xff, 0xd9]);
    let mut clean = bogus.clone();
    clean[6] = 0x00;
    write(&dir.join("Data/Quests/bogus.jpg"), &bogus);
    write(&dir.join("Data/Quests/clean.jpg"), &clean);
    write_pak(
        &dir.join("Data/mymod.pak"),
        &[("Quests/packed.jpeg".to_owned(), bogus)],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let images: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidImageHeader)
        .collect();
    assert_eq!(images.len(), 2, "{:?}", report.findings);
    assert!(
        images.iter().all(|f| f.detail.contains("id 15")),
        "{images:?}"
    );
    assert!(
        !images.iter().any(|f| f.path.contains("clean")),
        "{images:?}"
    );
    assert_eq!(
        FindingKind::InvalidImageHeader.severity(),
        Severity::Warning
    );
    assert_eq!(
        FindingKind::InvalidImageHeader.name(),
        "invalid-image-header"
    );
}

#[test]
fn validate_flags_native_binaries() {
    let dir = temp("validate-native").join("natmod");
    manifest(&dir, "natmod");
    write(&dir.join("Stray.asi"), b"asi");
    write(&dir.join("KCSE/Plugins/ok.dll"), b"dll");
    write_pak(
        &dir.join("Data/natmod.pak"),
        &[("Libs/Hidden.dll".to_owned(), b"dll".to_vec())],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let native: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::NativeBinary)
        .collect();
    assert_eq!(native.len(), 2, "{:?}", report.findings);
    assert!(native.iter().any(|f| f.path == "Stray.asi"));
    assert!(native.iter().any(|f| f.path == "Libs/Hidden.dll"));
}

#[test]
fn validate_checks_framework_authoring() {
    let dir = temp("validate-fw-authoring").join("fwmod");
    manifest(&dir, "fwmod");
    write(
        &dir.join("SoundFramework/pack.ini"),
        b"[fwmod_bell]\nFiles = gone.ogg\nVolume = 9\n",
    );
    write(
        &dir.join("Data/Animations/Mannequin/ADB/clipswaps__fwmod.xml"),
        b"<ClipSwaps><Swap from=\"a\" to=\"a\"/></ClipSwaps>",
    );
    let report = validate_mod_folder(&dir).unwrap();
    let sound = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::SoundPackProblem)
        .count();
    assert_eq!(sound, 2, "{:?}", report.findings);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::AnimationPatchProblem),
        "{:?}",
        report.findings
    );
}

#[test]
fn validate_warns_incomplete_pak_split() {
    let dir = temp("validate-split").join("splitmod");
    manifest(&dir, "splitmod");
    // Gap (no part1) + unsplit beside parts.
    for name in ["splitmod-part0.pak", "splitmod-part2.pak", "splitmod.pak"] {
        write_pak(
            &dir.join("Data").join(name),
            &[("Libs/a.txt".to_owned(), b"x".to_vec())],
        )
        .unwrap();
    }
    let report = validate_mod_folder(&dir).unwrap();
    let finding = report
        .findings
        .iter()
        .find(|f| f.kind == FindingKind::IncompletePakSplit)
        .expect("split finding");
    assert!(finding.detail.contains("contiguous"), "{}", finding.detail);
    assert!(finding.detail.contains("unsplit"), "{}", finding.detail);
    // Complete set alone: no split finding.
    std::fs::remove_file(dir.join("Data/splitmod.pak")).unwrap();
    std::fs::rename(
        dir.join("Data/splitmod-part2.pak"),
        dir.join("Data/splitmod-part1.pak"),
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::IncompletePakSplit),
        "{:?}",
        report.findings
    );
}

#[test]
fn validate_schema_pass_names_violations() {
    let dir = temp("validate-xsd").join("mymod");
    manifest(&dir, "mymod");
    let tables = dir.join("Data/Libs/Tables/widget");
    write(
        &tables.join("widget.xsd"),
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:element name="Widget"><xs:complexType>
            <xs:attribute name="Id" type="xs:NCName" use="required"/>
            <xs:attribute name="Count" type="xs:int"/>
          </xs:complexType></xs:element>
        </xs:schema>"#,
    );
    // Stem match (widget.xsd <-> widget__mymod.xml), one
    // bad value, one missing required, one unknown attr.
    write(
        &tables.join("widget__mymod.xml"),
        br#"<database><Widgets><Widget Count="many" Extra="1"/></Widgets></database>"#,
    );
    // A table with no matching schema is untouched.
    write(
        &tables.join("other__mymod.xml"),
        br#"<database><Others><Other Whatever="x"/></Others></database>"#,
    );
    let report = validate_mod_folder(&dir).unwrap();
    let schema_findings: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| {
            matches!(
                f.kind,
                FindingKind::SchemaViolation | FindingKind::SchemaUnknownAttribute
            )
        })
        .collect();
    assert_eq!(schema_findings.len(), 3, "{:?}", report.findings);
    assert!(schema_findings
        .iter()
        .all(|f| f.detail.contains("widget.xsd")));
    assert!(report.has_errors(), "schema violations are errors");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn loose_overrides_pak_warns_with_interactions() {
    let dir = temp("validate-zzz").join("my_mod");
    manifest(&dir, "my_mod");
    write_pak(
        &dir.join("Data/my_mod.pak"),
        &[("Scripts/Mods/my_mod.lua".into(), b"-- x".to_vec())],
    )
    .unwrap();
    write_pak(
        &dir.join("Data/zzz_my_mod_loose.pak"),
        &[
            (
                "Libs/Tables/rpg/perk__my_mod.xml".into(),
                b"<perks/>".to_vec(),
            ),
            ("Scripts/loose.lua".into(), b"-- y".to_vec()),
        ],
    )
    .unwrap();
    write_pak(
        &dir.join("Data/zzz_my_mod_loose-part0.pak"),
        &[("Scripts/part.lua".into(), b"-- z".to_vec())],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let zzz: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::LooseOverridesPak)
        .collect();
    assert_eq!(zzz.len(), 2, "{:?}", report.findings);
    let main = zzz
        .iter()
        .find(|f| f.path.ends_with("zzz_my_mod_loose.pak"))
        .expect("main zzz pak finding");
    assert!(main.detail.contains("patch table"), "{}", main.detail);
    assert!(main.detail.contains("Workshop"), "{}", main.detail);
    assert!(main.message().contains("unproven"), "{}", main.message());
    let part = zzz
        .iter()
        .find(|f| f.path.contains("-part0"))
        .expect("split part finding");
    assert!(part.detail.contains("split part"), "{}", part.detail);
}

#[test]
fn validate_binary_tbl_structure() {
    // Sound version-3 table: BinaryTbl warning only.
    // Broken structure: InvalidBinaryTbl error on top,
    // loose and in-pak. Unknown version: warning only
    // (unknown is not proven broken).
    fn tbl(version: u32, rows: u32, row_bytes: usize) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&version.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&rows.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&vec![0u8; row_bytes]);
        data
    }
    let dir = temp("validate-tbl").join("tblmod");
    manifest(&dir, "tblmod");
    let tables = dir.join("Data/Libs/Tables/rpg");
    write(&tables.join("sound.tbl"), &tbl(3, 2, 16));
    write(&tables.join("broken.tbl"), &tbl(3, 3, 16)); // 16 % 3 != 0
    write(&tables.join("future.tbl"), &tbl(9, 2, 16));
    write_pak(
        &dir.join("Data/tblmod.pak"),
        &[("Libs/Tables/rpg/packed_broken.tbl".to_owned(), tbl(3, 0, 8))],
    )
    .unwrap();
    let report = validate_mod_folder(&dir).unwrap();
    let invalid: Vec<String> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidBinaryTbl)
        .map(Finding::location)
        .collect();
    assert_eq!(invalid.len(), 2, "{invalid:?}");
    assert!(invalid.iter().any(|l| l.ends_with("broken.tbl")));
    assert!(invalid.iter().any(|l| l.contains("packed_broken.tbl")));
    assert!(report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::InvalidBinaryTbl)
        .all(|f| f.severity() == Severity::Error));
}
