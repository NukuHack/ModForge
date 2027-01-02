//! Tests for `localization` (split out of `localization.rs` for readability).

use super::*;

#[test]
fn table_round_trip() {
    let xml = "<Table><Row><Cell>k1</Cell><Cell>x</Cell><Cell>v &lt;1&gt;</Cell></Row>\
               <Row><Cell></Cell><Cell/><Cell>blank key</Cell></Row>\
               <Row><Cell>k2</Cell><Cell/><Cell></Cell></Row></Table>";
    let map = parse_table(xml.as_bytes());
    assert_eq!(map.len(), 2); // empty value kept (blanking)
    assert_eq!(map["k1"], "v <1>");
    let rendered = render_table(&map);
    assert_eq!(parse_table(rendered.as_bytes()), map);
}

#[test]
fn merge_dedupes_keys_preferring_text_style() {
    let dup = |v: &str| format!("<Table><Row><Cell>k</Cell><Cell/><Cell>{v}</Cell></Row></Table>");
    let (a, b, c) = (dup("hand"), dup("items"), dup("new"));
    let map = merge_table_entries([
        ("text_fastforward.xml", a.as_bytes()),
        ("english_xml__my_mod.xml", c.as_bytes()),
        ("text__my_mod.xml", b.as_bytes()),
    ]);
    assert_eq!(map.len(), 1);
    assert_eq!(map["k"], "items");
    assert!(has_duplicate_keys([a.as_bytes(), b.as_bytes()]));
    assert!(!has_duplicate_keys([a.as_bytes()]));
}

#[test]
fn table_tags_and_file_rank_are_case_insensitive() {
    let xml = "<table><row><cell>k</cell><cell/><cell>v</cell></row></table>";
    assert_eq!(parse_table(xml.as_bytes())["k"], "v");
    let (entries, _) = parse_table_entries_detailed(xml).unwrap();
    assert_eq!(entries, vec![("k".to_owned(), "v".to_owned())]);
    assert_eq!(table_file_rank("TEXT__My_Mod.XML"), 0);
    assert_eq!(table_file_rank(r"sub\ENGLISH_XML__My_Mod.XML"), 1);
}

#[test]
fn load_one_language_merges_case_variant_paks_and_loose_folder() {
    let dir = crate::util::temp_dir("loc-ci");
    let table = |k: &str, v: &str| {
        format!("<Table><Row><Cell>{k}</Cell><Cell/><Cell>{v}</Cell></Row></Table>").into_bytes()
    };
    // Lowercase folder + lowercase pak name is valid input.
    let lower = dir.join("localization");
    std::fs::create_dir_all(&lower).unwrap();
    crate::pak::write_pak(
        &lower.join("english_xml.pak"),
        &[("text__m.xml".into(), table("from_lower", "lower"))],
    )
    .unwrap();
    // Canonical folder beside it, upper-case pak: both load,
    // neither silently dropped. On case-insensitive
    // filesystems the two folders/paks are one file, so the
    // upper variant gets its own root there and loads are
    // asserted per root below.
    let upper_root = if cfg!(any(windows, target_os = "macos")) {
        dir.join("upper-root")
    } else {
        dir.clone()
    };
    let upper = upper_root.join("Localization");
    std::fs::create_dir_all(&upper).unwrap();
    crate::pak::write_pak(
        &upper.join("ENGLISH_XML.PAK"),
        &[("text__m.xml".into(), table("from_upper", "upper"))],
    )
    .unwrap();
    // Loose source folder (any casing) merges too.
    let loose = upper.join("english_xml");
    std::fs::create_dir_all(&loose).unwrap();
    std::fs::write(loose.join("TEXT__m.XML"), table("from_loose", "loose")).unwrap();

    // Alias spelling is the same language identity.
    crate::pak::write_pak(
        &lower.join("chinese_simplified_xml.pak"),
        &[("text__m.xml".into(), table("from_alias", "alias"))],
    )
    .unwrap();
    let chineses = Language::from_any("chineses").unwrap();
    let map = load_one_language(&dir.to_string_lossy(), chineses).unwrap();
    assert_eq!(map["from_alias"], "alias");

    let map = load_one_language(&dir.to_string_lossy(), Language::ENGLISH).unwrap();
    assert_eq!(map["from_lower"], "lower");
    if cfg!(any(windows, target_os = "macos")) {
        let upper_map =
            load_one_language(&upper_root.to_string_lossy(), Language::ENGLISH).unwrap();
        assert_eq!(upper_map["from_upper"], "upper");
        assert_eq!(upper_map["from_loose"], "loose");
    } else {
        assert_eq!(map["from_upper"], "upper");
        assert_eq!(map["from_loose"], "loose");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn substitution_is_single_pass() {
    // Raw key is its own template when untranslated.
    let ui = UiStrings::default();
    let get = |key: &str, args: &[&str]| ui.get(Language::ENGLISH, key, args);
    assert_eq!(get("Open {0} ({1})", &["Mods", "42"]), "Open Mods (42)");
    assert_eq!(get("it''s {0}", &["fine"]), "it's fine");
    // Regression: inserted args are literal, never rescanned
    // for placeholders or '' escapes.
    assert_eq!(get("{0}", &["{1}", "x"]), "{1}");
    assert_eq!(get("{0}", &["it''s"]), "it''s");
    // Unmatched / malformed placeholders stay verbatim.
    assert_eq!(get("{5} {01} {{0}} {0", &["x"]), "{5} {01} {x} {0");
    assert_eq!(get("{10}", &["a"; 11]), "a");
}

#[test]
fn ui_strings_bundled() {
    let ui = UiStrings::load();
    assert!(ui.keys(Language::ENGLISH) > 200);
    assert_ne!(
        ui.get(Language::ENGLISH, "ui_open_mods", &[]),
        "ui_open_mods"
    );
    // missing key falls back to the key itself
    assert_eq!(
        ui.get(Language::ENGLISH, "xx_nope_nope", &[]),
        "xx_nope_nope"
    );
    // Hungarian falls back to English for untranslated keys, never raw for known ones
    let hu = Language::from_iso_code("hu").unwrap();
    assert_ne!(ui.get(hu, "ui_open_mods", &[]), "ui_open_mods");
    // load_for parses only the shown language + English.
    let mut lazy = UiStrings::load_for(hu);
    assert!(lazy.keys(hu) > 200);
    assert!(lazy.keys(Language::ENGLISH) > 200);
    let de = Language::from_iso_code("de").unwrap();
    assert_eq!(lazy.keys(de), 0, "unshown locale not parsed");
    lazy.ensure(de);
    assert!(lazy.keys(de) > 200);
}

#[test]
fn table_entries_text_round_trip_and_errors() {
    let entries = [("b_key", "two"), ("a_key", "one & <two>")];
    let text = render_table_entries(entries);
    let (back, warnings) = parse_table_entries_detailed(&text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        back,
        vec![
            ("b_key".to_owned(), "two".to_owned()),
            ("a_key".to_owned(), "one & <two>".to_owned())
        ]
    );
    for (bad, needle) in [
        ("<Rows/>", "expected root element <Table>"),
        ("<Table><Row><Cell>k</Cell></Row></Table>", "three <Cell>"),
        (
            "<Table><Row><Cell></Cell><Cell/><Cell>v</Cell></Row></Table>",
            "must not be empty",
        ),
        (
            "<Table><Row><Cell>k</Cell><Cell/><Cell>1</Cell></Row>\
             <Row><Cell>k</Cell><Cell/><Cell>2</Cell></Row></Table>",
            "duplicate localization key",
        ),
    ] {
        let err = parse_table_entries_detailed(bad).unwrap_err();
        assert!(err.message.contains(needle), "{bad} -> {err}");
    }
}

#[test]
fn legacy_two_cell_rows_parse() {
    let xml = "<Table><Row><Cell>perk_armday_name</Cell><Cell>Arm Day</Cell></Row>\
               <Row><Cell>armday</Cell><Cell>Arm Day</Cell></Row>\
               <Row><Cell>perk_armday_desc</Cell><Cell>Blacksmithing builds real strength ...</Cell></Row>\
               <Row><Cell>solo</Cell></Row></Table>";
    let map = parse_table(xml.as_bytes());
    assert_eq!(map.len(), 3); // one-cell row still skipped
    assert_eq!(map["perk_armday_name"], "Arm Day");
    assert_eq!(
        map["perk_armday_desc"],
        "Blacksmithing builds real strength ..."
    );
    let two = "<Table><Row><Cell>k</Cell><Cell>v</Cell></Row></Table>";
    let (entries, _) = parse_table_entries_detailed(two).unwrap();
    assert_eq!(entries, vec![("k".to_owned(), "v".to_owned())]);
}

#[test]
fn trivia_render_patches_only_edited_rows() {
    // Stage 4: comments, row order, unused/extra cells,
    // attrs, non-row children and CRLF survive; only the
    // edited value cell changes.
    let source = "<Table version=\"2\">\r\n<!-- strings -->\r\n<Row note=\"z\"><Cell>zeta</Cell><Cell>unused-z</Cell><Cell>Z</Cell><Cell>extra</Cell></Row>\r\n<Row><Cell>alpha</Cell><Cell>unused-a</Cell><Cell>A</Cell></Row>\r\n<Row><Cell>legacy</Cell><Cell>L</Cell></Row>\r\n<note>keep</note>\r\n</Table>\r\n";
    let entries = parse_table(source.as_bytes());
    assert_eq!(entries.len(), 3);
    let trivia = TypedTrivia::parse_bytes_exact(source.as_bytes()).unwrap();
    // Unedited: byte-identical.
    assert_eq!(
        render_table_trivia(&trivia, &entries).unwrap(),
        source.as_bytes()
    );
    let mut edited = entries;
    edited.insert("zeta".to_owned(), "Z2".to_owned());
    edited.shift_remove("alpha");
    edited.insert("new_key".to_owned(), "N".to_owned());
    let out = String::from_utf8(render_table_trivia(&trivia, &edited).unwrap()).unwrap();
    assert!(out.contains("<!-- strings -->"), "{out}");
    assert!(out.contains("unused-z"), "{out}");
    assert!(out.contains("<Cell>extra</Cell>"), "{out}");
    assert!(out.contains("note=\"z\""), "{out}");
    assert!(out.contains("<note>keep</note>"), "{out}");
    assert!(out.contains("<Cell>Z2</Cell>"), "{out}");
    assert!(!out.contains("unused-a"), "deleted row gone: {out}");
    assert!(out.contains("<Cell>legacy</Cell><Cell>L</Cell>"), "{out}");
    // Row order: zeta, legacy, then appended new_key.
    let pos = |needle: &str| out.find(needle).unwrap();
    assert!(
        pos("zeta") < pos("legacy") && pos("legacy") < pos("new_key"),
        "{out}"
    );
    assert_eq!(parse_table(out.as_bytes()), edited);
    // Blank keys refuse: canonical fallback filters them.
    let mut blank = edited.clone();
    blank.insert(" ".to_owned(), "x".to_owned());
    assert!(render_table_trivia(&trivia, &blank).is_none());
}

#[test]
fn trivia_backing_only_for_single_source() {
    let dir = crate::util::temp_dir("loc-trivia");
    let loc = dir.join("Localization");
    std::fs::create_dir_all(&loc).unwrap();
    let table =
        "<Table>\n<!-- c -->\n<Row><Cell>k</Cell><Cell>k</Cell><Cell>v</Cell></Row>\n</Table>\n";
    crate::pak::write_pak(
        &loc.join("English_xml.pak"),
        &[("text__m.xml".to_owned(), table.as_bytes().to_vec())],
    )
    .unwrap();
    let (map, trivia) =
        load_one_language_with_trivia(dir.to_str().unwrap(), Language::ENGLISH).unwrap();
    assert_eq!(map["k"], "v");
    assert!(trivia.is_some(), "single source backs");
    // A second contributing file: merged keys, no backing.
    crate::pak::write_pak(
        &loc.join("English_xml.pak"),
        &[
            ("text__m.xml".to_owned(), table.as_bytes().to_vec()),
            (
                "other.xml".to_owned(),
                b"<Table><Row><Cell>k2</Cell><Cell>k2</Cell><Cell>v2</Cell></Row></Table>".to_vec(),
            ),
        ],
    )
    .unwrap();
    let (map, trivia) =
        load_one_language_with_trivia(dir.to_str().unwrap(), Language::ENGLISH).unwrap();
    assert_eq!(map.len(), 2);
    assert!(trivia.is_none(), "multi-file has no single source");
    let _ = std::fs::remove_dir_all(&dir);
}
