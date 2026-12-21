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
