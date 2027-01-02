//! Tests for `files` (split out of `files.rs` for readability).

use super::*;

fn fixture(name: &str) -> PathBuf {
    crate::util::temp_dir(&format!("files-{name}"))
}

#[test]
fn index_pak_and_loose_without_decompressing() {
    let dir = fixture("index");
    let data = dir.join("Data");
    std::fs::create_dir_all(data.join("Libs/Tables")).unwrap();
    crate::pak::write_pak(
        &data.join("Tables.pak"),
        &[
            (
                "Libs/Tables/rpg/perk.xml".to_owned(),
                b"<database/>".to_vec(),
            ),
            ("Libs/Tables/rpg/perk.tbl".to_owned(), vec![0u8; 3]),
        ],
    )
    .unwrap();
    std::fs::write(data.join("Libs/Tables/loose.xml"), b"<x/>").unwrap();
    std::fs::write(dir.join("mod.manifest"), b"<kcd_mod/>").unwrap();

    // Mod root: loose under Data/ is Data-relative.
    let (index, skipped) = collect_file_index(&dir);
    assert_eq!(skipped, 0);
    let inners: Vec<&str> = index.iter().map(|f| f.inner.as_str()).collect();
    assert!(inners.contains(&"Libs/Tables/rpg/perk.xml"), "{inners:?}");
    assert!(inners.contains(&"Libs/Tables/loose.xml"), "{inners:?}");
    assert!(inners.contains(&"mod.manifest"), "{inners:?}");
    let perk = index
        .iter()
        .find(|f| f.inner.ends_with("/perk.xml"))
        .unwrap();
    assert_eq!(&*perk.source, "Data/Tables.pak");
    assert_eq!(perk.size, 11);
    assert_eq!(perk.kind(), FileKind::Xml);
    assert_eq!(perk.kind().label(), "XML");
    assert_eq!(read_indexed(perk).unwrap(), b"<database/>");
    let tbl = index.iter().find(|f| f.extension() == "tbl").unwrap();
    assert_eq!(tbl.kind(), FileKind::BinaryTable);

    // Lowercase data/ mod folder: loose inner is still
    // Data-relative, not `data/…`.
    let lower = fixture("index-lower");
    std::fs::create_dir_all(lower.join("data/Libs")).unwrap();
    std::fs::write(lower.join("data/Libs/loose.xml"), b"<x/>").unwrap();
    let (index, _) = collect_file_index(&lower);
    assert!(
        index.iter().any(|f| f.inner == "Libs/loose.xml"),
        "{:?}",
        index.iter().map(|f| &f.inner).collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&lower);

    // Nonexistent root: skipped, not an empty index.
    let (none, skipped) = collect_file_index(&dir.join("no-such-place"));
    assert_eq!((none.len(), skipped), (0, 1));

    // Data root directly.
    let (index, _) = collect_file_index(&data);
    assert!(index
        .iter()
        .any(|f| &*f.source == "Tables.pak" && f.inner == "Libs/Tables/rpg/perk.xml"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clone_and_extract_preserve_paths_and_respect_overwrite() {
    let dir = fixture("clone");
    let mod_folder = dir.join("my_mod");
    let target = crate::pak::safe_join(
        &crate::paths::existing_child_ci(&mod_folder, "Data"),
        &crate::paths::canonical_inner_path("Libs/Tables/rpg/perk.xml"),
    )
    .unwrap();
    assert_eq!(target, mod_folder.join("Data/Libs/Tables/rpg/perk.xml"));
    assert!(crate::pak::safe_join(
        &crate::paths::existing_child_ci(&mod_folder, "Data"),
        &crate::paths::canonical_inner_path("../escape.xml"),
    )
    .is_none());
    let data = mod_folder.join("Data");
    assert!(write_preserving(&data, "Libs/Tables/rpg/perk.xml", b"one", false).unwrap());
    assert_eq!(std::fs::read(&target).unwrap(), b"one");
    // Existing file + no overwrite = no write.
    assert!(!write_preserving(&data, "Libs/Tables/rpg/perk.xml", b"two", false).unwrap());
    assert_eq!(std::fs::read(&target).unwrap(), b"one");
    assert!(write_preserving(&data, "Libs/Tables/rpg/perk.xml", b"two", true).unwrap());
    assert_eq!(std::fs::read(&target).unwrap(), b"two");
    write_preserving(&data, "../escape.xml", b"x", true).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_set_preflight_blocks_half_written_clone() {
    // Fault injection: second set member's target is a
    // folder. The set must fail before the first member
    // lands (half-cloned split-DDS), and a folder target is
    // an error even without overwrite (not an overwrite
    // prompt that then fails).
    let dir = fixture("write-set");
    let base = dir.join("Data");
    std::fs::create_dir_all(base.join("tex/x.dds.1")).unwrap();
    let set = vec![
        ("tex/x.dds".to_owned(), b"main".to_vec()),
        ("tex/x.dds.1".to_owned(), b"part".to_vec()),
    ];
    let err = write_preserving_set(&base, &set, true)
        .unwrap_err()
        .to_string();
    assert!(err.contains("folder is in the way"), "{err}");
    assert!(
        !base.join("tex/x.dds").exists(),
        "first member must not land when a later one is blocked"
    );
    // Parent component is a file: same preflight.
    std::fs::write(base.join("blocker"), b"file").unwrap();
    let err = write_preserving_set(
        &base,
        &[("blocker/inner.xml".to_owned(), b"x".to_vec())],
        true,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("not a folder"), "{err}");
    // Single write onto a folder errors, never Ok(false).
    write_preserving(&base, "tex/x.dds.1", b"x", false).unwrap_err();
    // Existing member + no overwrite: nothing written.
    std::fs::write(base.join("tex/exists.dds"), b"old").unwrap();
    let set = vec![
        ("tex/new.dds".to_owned(), b"new".to_vec()),
        ("tex/exists.dds".to_owned(), b"clobber".to_vec()),
    ];
    assert!(!write_preserving_set(&base, &set, false).unwrap());
    assert!(!base.join("tex/new.dds").exists());
    assert_eq!(std::fs::read(base.join("tex/exists.dds")).unwrap(), b"old");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn type_filter_accepts_comma_alternatives() {
    let file = |inner: &str| IndexedFile::new(None, "loose".into(), inner.to_owned(), 1, None);
    // Browser generic-view presets.
    assert!(TypeFilter::parse("lua,ent").matches(&file("Scripts/a.lua")));
    assert!(TypeFilter::parse("lua,ent").matches(&file("Entities/b.ent")));
    assert!(!TypeFilter::parse("lua,ent").matches(&file("Libs/c.xml")));
    assert!(TypeFilter::parse("dds,dds.*").matches(&file("Objects/tex.dds")));
    assert!(TypeFilter::parse("dds,dds.*").matches(&file("Objects/tex.dds.1")));
    assert!(TypeFilter::parse("dds,dds.*").matches(&file("Objects/tex.dds.a")));
    assert!(!TypeFilter::parse("dds,dds.*").matches(&file("Objects/tex.png")));
    // Not split parts: real extension/kind win (the old
    // ".dds." substring test claimed these as textures).
    assert!(!TypeFilter::parse("dds,dds.*").matches(&file("Objects/tex.dds.bak")));
    assert_eq!(file("Objects/tex.dds.bak").extension(), "bak");
    assert_eq!(file("Objects/tex.dds.1.png").extension(), "png");
    // Single needle, kind match, blanks, case: unchanged.
    assert!(TypeFilter::parse("xml").matches(&file("Libs/c.mtl")));
    assert!(TypeFilter::parse("Audio").matches(&file("Dialog/d.ogg")));
    assert!(TypeFilter::parse("").matches(&file("Libs/c.xml")));
    assert!(TypeFilter::parse(" , ").matches(&file("Libs/c.xml")));
    assert!(TypeFilter::parse(" LUA , ent ").matches(&file("Scripts/a.lua")));
    // Kind-label spellings with spaces/slashes, and an
    // extension that happens to spell a kind label: both
    // matched before the enum and must keep matching.
    assert!(TypeFilter::parse("binary table").matches(&file("Libs/c.tbl")));
    assert!(TypeFilter::parse("Texture/Image").matches(&file("Objects/tex.png")));
    assert!(TypeFilter::parse("audio").matches(&file("Odd/a.audio")));
    assert!(!TypeFilter::parse("audio").matches(&file("Odd/a.bin")));
    // Extensionless: explicit (none) token, combinable,
    // census alias accepted; plain `none` is an extension.
    assert!(TypeFilter::parse("(none)").matches(&file("LICENSE")));
    assert!(TypeFilter::parse("(none)").matches(&file("Libs/Tables/README")));
    assert!(!TypeFilter::parse("(none)").matches(&file("Libs/c.xml")));
    assert!(TypeFilter::parse("(no extension),xml").matches(&file("LICENSE")));
    assert!(TypeFilter::parse("(no extension),xml").matches(&file("Libs/c.xml")));
    assert!(!TypeFilter::parse("(none)").matches(&file("Odd/a.none")));
    assert!(TypeFilter::parse("none").matches(&file("Odd/a.none")));
    assert!(!TypeFilter::parse("none").matches(&file("LICENSE")));
}

#[test]
fn file_kind_labels_round_trip_and_cover_every_extension() {
    // The label table is the external spelling contract.
    let labels: Vec<&str> = FileKind::ALL.iter().map(|k| k.label()).collect();
    assert_eq!(
        labels,
        [
            "XML",
            "Lua",
            "JSON",
            "Text",
            "Texture/Image",
            "Audio",
            "Video",
            "Scaleform movie",
            "Mesh",
            "Animation",
            "Binary table",
            "Archive",
            "Binary",
        ]
    );
    for kind in FileKind::ALL {
        assert_eq!(FileKind::from_label(kind.label()), Some(kind));
        assert_eq!(
            FileKind::from_label(&kind.label().to_ascii_lowercase()),
            Some(kind)
        );
    }
    assert_eq!(FileKind::from_label("dds"), None);
    assert_eq!(FileKind::from_label(""), None);
    // Every extension arm of kind_of, incl. case and the
    // over-long-extension fallback.
    let kind =
        |inner: &str| IndexedFile::new(None, "loose".into(), inner.to_owned(), 1, None).kind();
    for (inner, want) in [
        ("a.XML", FileKind::Xml),
        ("a.ent", FileKind::Xml),
        ("a.mtl", FileKind::Xml),
        ("a.adb", FileKind::Xml),
        ("a.manifest", FileKind::Xml),
        ("a.ui", FileKind::Xml),
        ("a.bspace", FileKind::Xml),
        ("a.comb", FileKind::Xml),
        ("a.chrparams", FileKind::Xml),
        ("a.cdf", FileKind::Xml),
        ("a.animevents", FileKind::Xml),
        ("a.xsd", FileKind::Xml),
        ("a.lua", FileKind::Lua),
        ("a.json", FileKind::Json),
        ("a.txt", FileKind::Text),
        ("a.cfg", FileKind::Text),
        ("a.md", FileKind::Text),
        ("a.properties", FileKind::Text),
        ("a.csv", FileKind::Text),
        ("a.ini", FileKind::Text),
        ("a.log", FileKind::Text),
        ("a.dds", FileKind::TextureImage),
        ("a.dds.1", FileKind::TextureImage),
        ("a.png", FileKind::TextureImage),
        ("a.jpg", FileKind::TextureImage),
        ("a.jpeg", FileKind::TextureImage),
        ("a.tga", FileKind::TextureImage),
        ("a.bmp", FileKind::TextureImage),
        ("a.tif", FileKind::TextureImage),
        ("a.tiff", FileKind::TextureImage),
        ("a.ogg", FileKind::Audio),
        ("a.wav", FileKind::Audio),
        ("a.mp3", FileKind::Audio),
        ("a.fsb", FileKind::Audio),
        ("a.bank", FileKind::Audio),
        ("a.bk2", FileKind::Video),
        ("a.mp4", FileKind::Video),
        ("a.webm", FileKind::Video),
        ("a.usm", FileKind::Video),
        ("a.gfx", FileKind::ScaleformMovie),
        ("a.cgf", FileKind::Mesh),
        ("a.cgfm", FileKind::Mesh),
        ("a.cga", FileKind::Mesh),
        ("a.cax", FileKind::Binary),
        ("a.chr", FileKind::Mesh),
        ("a.skin", FileKind::Mesh),
        ("a.cgam", FileKind::Mesh),
        ("a.skina", FileKind::Mesh),
        ("a.skinm", FileKind::Mesh),
        ("a.mesh", FileKind::Mesh),
        ("a.anm", FileKind::Animation),
        ("a.caf", FileKind::Animation),
        ("a.dba", FileKind::Animation),
        ("a.img", FileKind::Animation),
        ("a.tbl", FileKind::BinaryTable),
        ("SpawnParticleEffect.node", FileKind::Xml),
        ("storm.dtd", FileKind::Text),
        ("FeatureTests.sln", FileKind::Text),
        ("update_items.py", FileKind::Text),
        ("main_layer.widsh", FileKind::Text),
        ("README.md", FileKind::Text),
        ("areasmission0.bai", FileKind::Binary),
        ("a.pak", FileKind::Archive),
        ("a.zip", FileKind::Archive),
        ("a.rar", FileKind::Archive),
        ("a.7z", FileKind::Archive),
        ("a.bin", FileKind::Binary),
        ("noext", FileKind::Binary),
        ("a.verylongextensionname", FileKind::Binary),
    ] {
        assert_eq!(kind(inner), want, "{inner}");
    }
    // One byte per row instead of a fat pointer.
    assert_eq!(size_of::<FileKind>(), 1);
}

/// Synthetic base-game-scale filter benchmark (1M rows):
/// `cargo test --release -p modforge-core bench_type_filter -- --ignored --nocapture`
#[test]
#[ignore = "benchmark, run manually in release"]
fn bench_type_filter() {
    let exts = ["dds", "dds.1", "xml", "lua", "cgf", "ogg", "mtl", "adb"];
    let entries: Vec<IndexedFile> = (0..1_000_000)
        .map(|i| {
            IndexedFile::new(
                None,
                "Data/Textures.pak".into(),
                format!("Objects/area{}/tex_{i}.{}", i % 97, exts[i % exts.len()]),
                1024,
                None,
            )
        })
        .collect();
    // Pre-optimization algorithm, replicated for the
    // before/after comparison: split+trim the needle and
    // recompute the extension for every row.
    let old_matches = |e: &IndexedFile, needle: &str| {
        let mut any = false;
        for alt in needle.split(',') {
            let alt = alt.trim();
            if alt.is_empty() {
                continue;
            }
            any = true;
            if extension_of(&e.inner).eq_ignore_ascii_case(alt)
                || e.kind.label().eq_ignore_ascii_case(alt)
            {
                return true;
            }
        }
        !any
    };
    for needle in ["dds,dds.*", "xml", "lua,ent", "audio"] {
        let start = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..5 {
            hits = entries.iter().filter(|e| old_matches(e, needle)).count();
        }
        eprintln!(
            "old type filter {needle:?}: {:?}/scan, {hits} hits",
            start.elapsed() / 5
        );
        let start = std::time::Instant::now();
        let mut hits = 0usize;
        let filter = TypeFilter::parse(needle);
        for _ in 0..5 {
            hits = entries.iter().filter(|e| filter.matches(e)).count();
        }
        eprintln!(
            "type filter {needle:?}: {:?}/scan, {hits} hits",
            start.elapsed() / 5
        );
    }
    let start = std::time::Instant::now();
    let mut hits = 0usize;
    for _ in 0..5 {
        hits = entries
            .iter()
            .filter(|e| e.matches_path("tex_9999"))
            .count();
    }
    eprintln!("matches_path: {:?}/scan, {hits} hits", start.elapsed() / 5);
    // Pre-optimization contains_ignore_case replica
    // (every window compared) vs the candidate scan.
    let old_contains = |h: &str, n: &str| {
        h.as_bytes()
            .windows(n.len())
            .any(|w| w.eq_ignore_ascii_case(n.as_bytes()))
    };
    for needle in ["tex_9999", "area42", "zzz_no_match"] {
        let start = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..5 {
            hits = entries
                .iter()
                .filter(|e| old_contains(&e.inner, needle))
                .count();
        }
        eprintln!(
            "old contains {needle:?}: {:?}/scan, {hits} hits",
            start.elapsed() / 5
        );
        let start = std::time::Instant::now();
        for _ in 0..5 {
            hits = entries
                .iter()
                .filter(|e| crate::util::contains_ignore_case(&e.inner, needle))
                .count();
        }
        eprintln!(
            "contains {needle:?}: {:?}/scan, {hits} hits",
            start.elapsed() / 5
        );
    }
}

#[test]
fn clone_set_carries_whole_split_dds() {
    let dir = fixture("clone-set");
    let data = dir.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    crate::pak::write_pak(
        &data.join("Textures.pak"),
        &[
            ("Objects/tex.dds".into(), b"main".to_vec()),
            ("Objects/tex.dds.1".into(), b"mip".to_vec()),
            ("Objects/tex.dds.a".into(), b"alpha".to_vec()),
            ("Objects/tex.dds.1a".into(), b"alpha-mip".to_vec()),
            ("Objects/other.dds".into(), b"other".to_vec()),
            ("Objects/readme.txt".into(), b"hi".to_vec()),
        ],
    )
    .unwrap();
    let (index, skipped) = collect_file_index(&data);
    assert_eq!(skipped, 0);
    // Cloning a part clones the set, main first.
    let part = index
        .iter()
        .find(|f| f.inner == "Objects/tex.dds.1")
        .unwrap();
    let set = clone_set(&index, part);
    let names: Vec<&str> = set.iter().map(|f| f.inner.as_str()).collect();
    assert_eq!(
        names,
        [
            "Objects/tex.dds",
            "Objects/tex.dds.1",
            "Objects/tex.dds.a",
            "Objects/tex.dds.1a"
        ]
    );
    // Non-DDS clones alone; canonical clone target.
    let readme = index
        .iter()
        .find(|f| f.inner.ends_with("readme.txt"))
        .unwrap();
    assert_eq!(clone_set(&index, readme).len(), 1);
    assert_eq!(
        crate::pak::safe_join(
            &crate::paths::existing_child_ci(&dir.join("my_mod"), "Data"),
            &crate::paths::canonical_inner_path("libs/ui/textures/icons/a.dds"),
        )
        .unwrap(),
        dir.join("my_mod/Data/Libs/UI/Textures/Icons/a.dds")
    );
    assert_eq!(split_dds_base_ref("x.dds.12a"), Some("x.dds"));
    assert_eq!(split_dds_base_ref("x.dds.a"), Some("x.dds"));
    assert_eq!(split_dds_base_ref("x.dds.1aa"), None);
    assert_eq!(split_dds_base_ref("x.ddsa"), None);
    assert_eq!(split_dds_base_ref("x.dds."), None);
    assert_eq!(split_dds_base_ref("a.dds.1/b.png"), None);
    assert_eq!(split_dds_base_ref("x.dds.bak"), None);
    assert_eq!(split_dds_base_ref("x.png"), None);
    // length-changing lowercase (İ) before .dds must not mis-slice
    assert_eq!(split_dds_base_ref("İx.DDS.1A"), Some("İx.DDS"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn generic_xml_edits_and_novel_shapes() {
    let mut doc = GenericXml::parse_str(
        "<?xml version=\"1.0\"?><Head><Pose name=\"a\" weight=\"1\">text</Pose></Head>",
    )
    .unwrap();
    assert!(doc.has_declaration);
    doc.root.children[0].set_attr("weight", "2");
    let text = doc.serialize();
    assert!(text.contains("weight=\"2\""), "{text}");
    assert_eq!(GenericXml::parse_str(&text).unwrap(), doc);
    let unknown = GenericXml::parse_str("<Whatever a=\"1\"/>").unwrap();
    assert_eq!(unknown.novel_shapes().len(), 1);
    assert!(GenericXml::parse_str("not xml").is_none());
}

#[test]
fn generic_xml_parse_str_detailed_errors() {
    let doc = GenericXml::parse_str_detailed("<root a=\"1\"><child>text</child></root>").unwrap();
    assert_eq!(doc.root.tag, "root");
    let back = GenericXml::parse_str_detailed(&doc.serialize()).unwrap();
    assert_eq!(doc.root, back.root);

    let err = GenericXml::parse_str_detailed("<root>\n<child>").unwrap_err();
    assert!(err.message.contains("unclosed"), "{err}");
    assert_eq!(err.line, 2, "{err}");
    let _ = GenericXml::parse_str_detailed("").unwrap_err();
    let _ = GenericXml::parse_str_detailed("<a/><b/>").unwrap_err();
}

#[test]
fn generic_xml_trivia_preserves_edited_save() {
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\r\n<root>\r\n\t<!-- keep -->\r\n\t<row id='a'>before<unknown/>after</row>\r\n</root>\r\n";
    let mut doc = GenericXml::parse(source.as_bytes()).unwrap();
    assert!(doc.preserves_trivia());
    assert!(doc.lossy.is_empty(), "{:?}", doc.lossy);
    assert_eq!(doc.serialize(), source, "unedited save is byte-identical");
    doc.root.children[0].set_attr("id", "b");
    assert_eq!(doc.serialize(), source.replace("id='a'", "id='b'"));
    // Delete the row: comment and layout stay.
    doc.root.children.clear();
    let rendered = doc.serialize();
    assert!(rendered.contains("<!-- keep -->"), "{rendered}");
    assert_eq!(GenericXml::parse_str(&rendered).unwrap().root, doc.root);
}

#[test]
fn generic_xml_trivia_utf16_and_fallback() {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in "<root><!-- c --><a x=\"1\"/></root>".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut doc = GenericXml::parse(&bytes).unwrap();
    assert!(doc.preserves_trivia());
    assert!(doc.lossy.is_empty(), "{:?}", doc.lossy);
    assert_eq!(doc.serialize_bytes(), bytes);
    doc.root.children[0].set_attr("x", "2");
    let edited = doc.serialize_bytes();
    assert!(edited.starts_with(&[0xFF, 0xFE]));
    let back = GenericXml::parse(&edited).unwrap();
    assert_eq!(back.root.children[0].attr("x"), Some("2"));
    assert!(back.serialize().contains("<!-- c -->"));

    // Forgiving-loader shape: canonical serializer + the
    // old warnings, no trivia.
    let fallback = GenericXml::parse_str("<!-- a -- b --><root/>").unwrap();
    assert!(!fallback.preserves_trivia());
    assert!(
        fallback.lossy.iter().any(|w| w.contains("comment")),
        "{:?}",
        fallback.lossy
    );
    // Text-mode parse keeps the user's exact text.
    let detailed = GenericXml::parse_str_detailed("<root><!-- mine --><a/></root>").unwrap();
    assert!(detailed.preserves_trivia());
    assert!(detailed.lossy.is_empty());
    assert_eq!(detailed.serialize(), "<root><!-- mine --><a/></root>");
}

#[test]
fn texture_set_rows_collapse_parts_per_source() {
    let pak_a = PathBuf::from("Data/Textures.pak");
    let pak_b = PathBuf::from("Data/Other.pak");
    let entry = |pak: Option<PathBuf>, inner: &str, size: u64| {
        IndexedFile::from_parts(pak, "src".to_owned(), inner.to_owned(), size, None)
    };
    let entries = vec![
        entry(Some(pak_a.clone()), "tex/x.dds.2", 400),
        entry(Some(pak_a.clone()), "tex/x.dds", 100),
        entry(Some(pak_a.clone()), "tex/x.dds.1", 200),
        entry(Some(pak_a.clone()), "tex/x.dds.a", 50),
        // Same inner in another pak: a different texture.
        entry(Some(pak_b), "tex/x.dds", 100),
        entry(Some(pak_a), "tex/y_dif.tif", 999),
    ];
    let all: Vec<usize> = (0..entries.len()).collect();
    let rows = texture_set_rows(&entries, &all);
    assert_eq!(rows.len(), 3);
    // Main is the representative even when a part came first.
    assert_eq!(rows[0].representative, 1);
    assert_eq!((rows[0].total_size, rows[0].parts), (750, 4));
    assert_eq!(rows[1].representative, 4);
    assert_eq!(rows[2].representative, 5);
    // A search matching only one part still yields the set row.
    let rows = texture_set_rows(&entries, &[2]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].representative, 2);
}

#[test]
fn find_texture_set_prefers_loose_then_last_pak() {
    let entry = |pak: Option<PathBuf>, inner: &str, loose: Option<PathBuf>| {
        IndexedFile::from_parts(pak, "src".to_owned(), inner.to_owned(), 10, loose)
    };
    let pak_a = PathBuf::from("Data/A.pak");
    let pak_b = PathBuf::from("Data/B.pak");
    let entries = vec![
        entry(Some(pak_a.clone()), "tex/x.dds", None),
        entry(Some(pak_a), "tex/x.dds.1", None),
        entry(Some(pak_b.clone()), "TEX/X.DDS", None),
        entry(Some(pak_b), "TEX/X.DDS.1", None),
        entry(
            None,
            "other/x.dds",
            Some(PathBuf::from("mod/Data/other/x.dds")),
        ),
    ];
    // Last pak main wins when no loose override exists.
    let set = find_texture_set(&entries, "tex/x.dds");
    assert_eq!(set.len(), 2);
    assert_eq!(set[0].inner, "TEX/X.DDS");
    // Loose override beats paks; other folder never matches.
    let mut entries = entries;
    entries.push(entry(
        None,
        "tex/x.dds",
        Some(PathBuf::from("mod/Data/tex/x.dds")),
    ));
    let set = find_texture_set(&entries, "tex/x.dds.2");
    assert_eq!(set.len(), 1);
    assert!(set[0].loose.is_some());
    assert!(find_texture_set(&entries, "tex/missing.dds").is_empty());
    // Raster namesake matches by stem.
    let entries = vec![entry(
        None,
        "tex/y.tif",
        Some(PathBuf::from("mod/Data/tex/y.tif")),
    )];
    assert_eq!(find_texture_set(&entries, "tex/y.dds").len(), 1);
}

#[test]
fn texture_sets_group_filtered_rows_once() {
    let pak = PathBuf::from("Data/Textures.pak");
    let entry = |inner: &str| {
        IndexedFile::from_parts(
            Some(pak.clone()),
            "src".to_owned(),
            inner.to_owned(),
            10,
            None,
        )
    };
    let entries = vec![
        entry("tex/x.dds.1"),
        entry("tex/y.dds"),
        entry("tex/x.dds"),
        entry("tex/x.dds.a"),
        entry("tex/z.tif"),
    ];
    let all: Vec<usize> = (0..entries.len()).collect();
    let sets = texture_sets(&entries, &all);
    assert_eq!(sets.len(), 3);
    assert_eq!(sets[0].len(), 3);
    assert_eq!(sets[1].len(), 1);
    assert_eq!(sets[2][0].inner, "tex/z.tif");
}

#[test]
fn handling_groups_match_actual_editors_and_parsers() {
    use FileHandling::{NotParsed, Parsed, Special};
    let cases: &[(&str, &str, FileHandling)] = &[
        // Specially handled: dedicated editor/preview/player.
        ("Objects/tex.dds", "loose", Special),
        ("Objects/tex.dds.1", "loose", Special),
        ("Objects/tex.tif", "loose", Special),
        ("Music/x.ogg", "loose", Special),
        ("Music/x.wav", "loose", Special),
        ("Animations/x.adb", "loose", Special),
        ("Objects/x.mtl", "loose", Special),
        ("Entities/e.ent", "loose", Special),
        ("Scripts/Mods/m.lua", "loose", Special),
        ("Libs/Tables/item/food.xml", "loose", Special),
        ("Libs/Storm/storm.xml", "loose", Special),
        ("Localization/English/text.xml", "loose", Special),
        ("text_ui.xml", "Localization/english_xml.pak", Special),
        ("Objects/x.cdf", "loose", Special),
        ("mod.manifest", "loose", Special),
        ("mod.cfg", "loose", Special),
        ("Data.pak", "loose", Special),
        ("a.zip", "loose", Special),
        ("a.rar", "loose", Special),
        ("a.7z", "loose", Special),
        // CrCh family: chunk-table preview + validate.
        ("Objects/model.cgf", "loose", Special),
        ("Objects/model.skin", "loose", Special),
        ("Animations/a.caf", "loose", Special),
        ("Animations/a.dba", "loose", Special),
        ("Objects/a.cga", "loose", Special),
        ("Objects/a.chr", "loose", Special),
        ("Objects/a.cgfm", "loose", Special),
        ("Objects/a.cgam", "loose", Special),
        ("Objects/a.skina", "loose", Special),
        ("Objects/a.skinm", "loose", Special),
        ("Animations/a.anm", "loose", Special),
        ("Animations/DirectionalBlends.img", "loose", Special),
        // Movie headers.
        ("Libs/UI/hud.gfx", "loose", Special),
        ("Video/intro.bk2", "loose", Special),
        // Parsed: format read, no dedicated editor.
        ("readme.txt", "loose", Parsed),
        ("data.json", "loose", Parsed),
        ("notes.md", "loose", Parsed),
        ("Libs/FlowNodes/SpawnParticleEffect.node", "loose", Parsed),
        ("Libs/Storm/storm.dtd", "loose", Parsed),
        ("Scripts/FeatureTests/FeatureTests.sln", "loose", Parsed),
        ("Libs/Tables/item/update_items.py", "loose", Parsed),
        ("Music/kcd/main_layer.widsh", "loose", Parsed),
        ("a.csv", "loose", Parsed),
        ("a.ini", "loose", Parsed),
        ("Libs/UI/layout.xml", "loose", Parsed),
        ("Libs/UI/x.ui", "loose", Parsed),
        ("schema.xsd", "loose", Parsed),
        ("Objects/tex.png", "loose", Special),
        ("Objects/tex.jpg", "loose", Special),
        ("Objects/tex.tga", "loose", Special),
        ("Libs/Tables/item/food.tbl", "loose", Parsed),
        ("odd.tbl", "loose", Parsed),
        // Not parsed: recognized at most, never decoded.
        ("Music/x.bank", "loose", NotParsed),
        ("Objects/flag.cax", "loose", NotParsed),
        ("Music/x.fsb", "loose", NotParsed),
        ("Music/x.mp3", "loose", NotParsed),
        ("Music/x.flac", "loose", NotParsed),
        ("Video/x.mp4", "loose", NotParsed),
        ("Video/x.webm", "loose", NotParsed),
        ("Objects/x.mesh", "loose", NotParsed),
        ("Animations/x.bai", "loose", NotParsed),
        ("a.bin", "loose", NotParsed),
        ("noext", "loose", NotParsed),
    ];
    for (inner, source, want) in cases {
        assert_eq!(handling_of(inner, source), *want, "{inner} in {source}");
    }
    // Every FileKind extension lands in the group its
    // handling implies; new kind_of arms fail here until
    // grouped deliberately.
    for inner in [
        "a.ent",
        "a.mtl",
        "a.adb",
        "a.manifest",
        "a.cdf",
        "a.lua",
        "a.dds",
        "a.ogg",
        "a.wav",
        "a.gfx",
        "a.bk2",
        "a.cgf",
        "a.caf",
        "a.dba",
        "a.cfg",
        "a.pak",
    ] {
        assert_eq!(handling_of(inner, "loose"), Special, "{inner}");
    }
}

#[test]
fn file_type_census_groups_counts_and_scope() {
    let file = |inner: &str, source: &str| {
        IndexedFile::new(None, source.into(), inner.to_owned(), 1, None)
    };
    let entries = vec![
        file("Objects/a.dds", "loose"),
        file("Objects/b.DDS", "loose"),
        file("Objects/c.dds.1", "loose"),
        file("Libs/Tables/item/food.xml", "loose"),
        file("Libs/UI/layout.xml", "loose"),
        file("text_ui.xml", "Localization/english_xml.pak"),
        file("readme.txt", "loose"),
        file("data.json", "loose"),
        file("Objects/model.cgf", "loose"),
        file("Animations/a.dba", "loose"),
        file("Music/x.bank", "loose"),
        file("noext", "loose"),
        file("a.bin", "loose"),
    ];
    let census = file_type_census(&entries);
    assert_eq!(census.total, entries.len());
    assert_eq!(census.group_total(FileHandling::Special), 7);
    assert_eq!(census.group_total(FileHandling::Parsed), 3);
    assert_eq!(census.group_total(FileHandling::NotParsed), 3);
    let special = &census.groups[0].1;
    // Count desc, then extension asc; case folded; xml in
    // two groups by location (table/localization vs UI).
    assert_eq!(special[0], ("dds".to_owned(), 2));
    assert_eq!(special[1], ("xml".to_owned(), 2));
    assert!(special.contains(&("dds.*".to_owned(), 1)));
    assert!(special.contains(&("cgf".to_owned(), 1)));
    assert!(special.contains(&("dba".to_owned(), 1)));
    let parsed = &census.groups[1].1;
    assert!(parsed.contains(&("xml".to_owned(), 1)));
    assert!(parsed.contains(&("txt".to_owned(), 1)));
    let not_parsed = &census.groups[2].1;
    assert!(not_parsed.contains(&("(no extension)".to_owned(), 1)));
    assert!(not_parsed.contains(&("bank".to_owned(), 1)));
    // Groups sum to the total: nothing double-counted.
    let summed: usize = census
        .groups
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|(_, count)| count))
        .sum();
    assert_eq!(summed, census.total);
    assert_eq!(file_type_census(&[]).total, 0);
}

#[test]
fn sniff_text_accepts_text_rejects_binary() {
    // Real shapes from the game data (2027-01-02).
    assert!(sniff_text(b"<SimpleScript name=\"Effects:SpawnParticleEffect\"/>").is_some());
    assert!(sniff_text(b"SQC MUSIC ENGINE WIDSH FILE VERSION 1.22\nSETUP\n").is_some());
    assert!(sniff_text("héllo\twörld\n".as_bytes()).is_some());
    assert!(sniff_text(b"").is_some());
    // .bai air and CrCh/CAXCACHE heads stay binary.
    assert!(sniff_text(&[0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
    assert!(sniff_text(b"CAXCACHE\x01\xf5\x0aD\xfe\xdeA\x16").is_none());
    assert!(sniff_text(&[0x01; 64]).is_none());
    // A stray control in long text is tolerated (<=1%).
    let mut text = vec![b'a'; 1000];
    text[500] = 0x07;
    assert!(sniff_text(&text).is_some());
}

#[test]
fn binary_note_names_cax_and_bai_only() {
    let note = binary_note("Objects/flag.cax", b"CAXCACHE....", 344_000).unwrap();
    assert!(note.contains("CAXCACHE"), "{note}");
    let note = binary_note("areasmission0.bai", &[0x18; 12], 12).unwrap();
    assert!(note.contains(".bai") && note.contains("12 B"), "{note}");
    assert!(binary_note("a.cgf", b"CrCh", 4).is_none());
    assert!(binary_note("a.xml", b"<x/>", 4).is_none());
}

#[test]
fn raster_image_files_are_the_decodable_set() {
    for name in ["a.png", "a.JPG", "a.jpeg", "a.tga", "a.bmp", "a.webp"] {
        assert!(is_raster_image_file(name), "{name}");
    }
    for name in ["a.dds", "a.tif", "a.gif", "a.png.bak", "png"] {
        assert!(!is_raster_image_file(name), "{name}");
    }
    // Textures kind = DDS/TIF + raster, and its preset
    // filter matches exactly that set (jpg/png big view
    // in Textures, not only Files).
    let filter = TypeFilter::parse(TEXTURES_TYPE_FILTER);
    let file = |inner: &str| IndexedFile::new(None, "loose".into(), inner.to_owned(), 1, None);
    for name in [
        "a.dds", "a.dds.1", "a.dds.a", "a.tif", "a.tiff", "a.png", "a.jpg", "a.jpeg", "a.tga",
        "a.bmp", "a.webp",
    ] {
        assert!(is_textures_kind_file(name), "{name}");
        assert!(filter.matches(&file(name)), "{name}");
    }
    for name in ["a.gif", "a.xml", "a.dds.bak"] {
        assert!(!is_textures_kind_file(name), "{name}");
        assert!(!filter.matches(&file(name)), "{name}");
    }
}
