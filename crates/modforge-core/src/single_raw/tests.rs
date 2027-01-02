//! Tests for `single_raw`: scoped extraction with wrapper
//! context, merge-manual validation, and splice-back with
//! byte-identical siblings (duplicate occurrences
//! included).

use super::*;
use crate::model::ItemEntry;

const TABLE: &str = "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n\
<database>\n\
  <!-- companions -->\n\
  <perk_companions version=\"1\">\n\
    <perk_companion perk_id=\"a\" forward_perk_id=\"x\" weight='1'/>\n\
    <perk_companion perk_id=\"b\" forward_perk_id=\"y\" weight=\"2\">\n\
      <!-- keep me -->\n\
      <child note=\"b\"/>\n\
    </perk_companion>\n\
    <perk_companion perk_id=\"c\" forward_perk_id=\"z\" weight=\"3\"/>\n\
  </perk_companions>\n\
  <perks>\n\
    <perk perk_id=\"b\"/>\n\
  </perks>\n\
</database>\n";

fn companion(id: &str) -> ModItem {
    ModItem::new(
        ItemEntry::by_class("PerkCompanion").unwrap(),
        id,
        "Tables.pak:Libs/Tables/perk_companion.xml",
    )
}

#[test]
fn extract_shows_wrapper_without_siblings() {
    let anchor = RowAnchor::for_item(&companion("b+y"));
    let scoped = extract_scoped(TABLE.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap();
    assert_eq!(scoped.wrapper, ["database", "perk_companions"]);
    assert_eq!(scoped.matches, 1);
    let text = scoped.text();
    assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<database>\n"));
    assert!(text.contains("  <perk_companions version=\"1\">\n"));
    assert!(text.contains("perk_id=\"b\""));
    assert!(text.contains("<!-- keep me -->"), "row trivia verbatim");
    assert!(text.ends_with("  </perk_companions>\n</database>\n"));
    // No siblings, no other groups.
    assert!(!text.contains("perk_id=\"a\""));
    assert!(!text.contains("perk_id=\"c\""));
    assert!(!text.contains("<perks>"));
    assert!(
        !text.contains("<!-- companions -->"),
        "sibling comment stays out"
    );
}

#[test]
fn edit_single_row_siblings_and_headers_byte_identical() {
    let anchor = RowAnchor::for_item(&companion("b+y"));
    let scoped = extract_scoped(TABLE.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap();
    let edited = scoped.text().replace("weight=\"2\"", "weight=\"9\"");
    let out = splice_item(
        TABLE.as_bytes(),
        &anchor,
        Occurrence::Nth(0),
        &edited,
        &companion("b+y"),
        &scoped,
    )
    .unwrap();
    let expected = TABLE.replace("weight=\"2\"", "weight=\"9\"");
    assert_eq!(String::from_utf8(out).unwrap(), expected);
}

#[test]
fn bare_row_and_group_fragment_forms_splice() {
    let anchor = RowAnchor::for_item(&companion("a+x"));
    let scoped = extract_scoped(TABLE.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap();
    for edited in [
        "<perk_companion perk_id=\"a\" forward_perk_id=\"x\" weight=\"7\"/>\n",
        "<perk_companions version=\"1\">\n  <perk_companion perk_id=\"a\" forward_perk_id=\"x\" weight=\"7\"/>\n</perk_companions>\n",
    ] {
        let out = splice_item(
            TABLE.as_bytes(),
            &anchor,
            Occurrence::Nth(0),
            edited,
            &companion("a+x"),
            &scoped,
        )
        .unwrap();
        let expected = TABLE.replace("weight='1'", "weight=\"7\"");
        assert_eq!(String::from_utf8(out).unwrap(), expected, "form: {edited}");
    }
}

#[test]
fn invalid_text_blocks_with_line_column_and_named_rules() {
    let anchor = RowAnchor::for_item(&companion("b+y"));
    let scoped = extract_scoped(TABLE.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap();
    let template = companion("b+y");
    // Parse error carries line/column (merge manual rules).
    let broken = scoped
        .text()
        .replace("</perk_companion>", "</perk_companoin>");
    let err = validate_item_text(&broken, &template, &scoped).unwrap_err();
    assert!(err.0.contains("line"), "{err}");
    // Missing id attribute.
    let no_id = "<perk_companion forward_perk_id=\"y\"/>";
    let err = validate_item_text(no_id, &template, &scoped).unwrap_err();
    assert!(err.0.contains("perk_id"), "{err}");
    // Wrong root/group.
    let wrong = "<database><perks><perk perk_id=\"b\"/></perks></database>";
    let _ = validate_item_text(wrong, &template, &scoped).unwrap_err();
    // Two rows: single-row rule, named.
    let two = "<perk_companion perk_id=\"b\" forward_perk_id=\"y\"/>\
               <perk_companion perk_id=\"c\" forward_perk_id=\"z\"/>";
    let err = validate_item_text(two, &template, &scoped).unwrap_err();
    assert!(err.0.contains("one"), "{err}");
    // Wrapper attribute edit: preserved context, named.
    let wrapper_edit = scoped.text().replace("version=\"1\"", "version=\"2\"");
    let err = validate_item_text(&wrapper_edit, &template, &scoped).unwrap_err();
    assert!(err.0.contains("wrapper"), "{err}");
    // Comment beside the row: belongs to the whole file.
    let beside = scoped
        .text()
        .replace("<perk_companion", "<!-- new -->\n    <perk_companion");
    let err = validate_item_text(&beside, &template, &scoped).unwrap_err();
    assert!(err.0.contains("whole file"), "{err}");
    // Splice refuses the same invalid text (save path).
    let _ = splice_item(
        TABLE.as_bytes(),
        &anchor,
        Occurrence::Nth(0),
        &broken,
        &template,
        &scoped,
    )
    .unwrap_err();
}

#[test]
fn duplicate_id_targets_the_named_occurrence() {
    let table = "<database><perk_companions>\n\
        <perk_companion perk_id=\"dup\" forward_perk_id=\"x\" weight=\"1\"/>\n\
        <perk_companion perk_id=\"mid\" forward_perk_id=\"x\" weight=\"0\"/>\n\
        <perk_companion perk_id=\"dup\" forward_perk_id=\"x\" weight=\"2\"/>\n\
        </perk_companions></database>\n";
    let anchor = RowAnchor::for_item(&companion("dup+x"));
    let scoped = extract_scoped(table.as_bytes(), &anchor, Occurrence::Nth(1)).unwrap();
    assert_eq!(scoped.matches, 2);
    assert_eq!(scoped.occurrence, 1);
    assert!(
        scoped.row.contains("weight=\"2\""),
        "second dup: {}",
        scoped.row
    );
    let edited = scoped.text().replace("weight=\"2\"", "weight=\"5\"");
    let out = splice_item(
        table.as_bytes(),
        &anchor,
        Occurrence::Nth(1),
        &edited,
        &companion("dup+x"),
        &scoped,
    )
    .unwrap();
    let expected = table.replace("weight=\"2\"", "weight=\"5\"");
    assert_eq!(String::from_utf8(out).unwrap(), expected);
    // First occurrence untouched by the second's edit, and
    // a vanished occurrence is a named refusal.
    let _ = extract_scoped(table.as_bytes(), &anchor, Occurrence::Nth(2)).unwrap_err();
}

#[test]
fn form_row_sync_keeps_row_comments_and_wrapper() {
    let anchor = RowAnchor::for_item(&companion("b+y"));
    let scoped = extract_scoped(TABLE.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap();
    let mut edited_row = scoped.row_projection.clone();
    for attr in &mut edited_row.attrs {
        if attr.0 == "weight" {
            attr.1 = "9".to_owned();
        }
    }
    let text = scoped_text_with_form_row(
        &scoped,
        &scoped.text(),
        "perk_companion",
        false,
        &scoped.row_projection,
        &edited_row,
    );
    assert!(text.contains("weight=\"9\""), "{text}");
    assert!(
        text.contains("<!-- keep me -->"),
        "comment survives form edit"
    );
    assert!(text.contains("<perk_companions version=\"1\">"));
    assert!(!text.contains("perk_id=\"a\""));
    // And it splices back byte-identical outside the row.
    let out = splice_item(
        TABLE.as_bytes(),
        &anchor,
        Occurrence::Nth(0),
        &text,
        &companion("b+y"),
        &scoped,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        TABLE.replace("weight=\"2\"", "weight=\"9\"")
    );
}

const LANG_TABLE: &str = "<?xml version=\"1.0\"?>\n<Table>\n\
  <Row><Cell>k1</Cell><Cell>k1</Cell><Cell>one</Cell></Row>\n\
  <Row><Cell>k2</Cell><Cell/><Cell>two &amp; more</Cell></Row>\n\
  <Row><Cell>k1</Cell><Cell>k1</Cell><Cell>one again</Cell></Row>\n\
</Table>\n";

#[test]
fn localization_entry_extract_edit_splice() {
    let anchor = RowAnchor::for_lang_key("k2");
    let scoped = extract_scoped(LANG_TABLE.as_bytes(), &anchor, Occurrence::Last).unwrap();
    assert_eq!(scoped.wrapper, ["Table"]);
    let text = scoped.text();
    assert!(text.contains("<Table>") && text.contains("</Table>"));
    assert!(text.contains("two &amp; more"), "verbatim row: {text}");
    assert!(!text.contains("one again"), "no siblings");
    let edited = text.replace("two &amp; more", "TWO");
    let validated = validate_lang_text(&edited, &scoped).unwrap();
    assert_eq!(
        (validated.key.as_str(), validated.value.as_str()),
        ("k2", "TWO")
    );
    let out = splice_lang(
        LANG_TABLE.as_bytes(),
        &anchor,
        Occurrence::Last,
        &edited,
        &scoped,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        LANG_TABLE.replace("two &amp; more", "TWO")
    );
    // Bare Row form also splices; invalid shapes refuse.
    let bare = "<Row><Cell>k2</Cell><Cell/><Cell>bare</Cell></Row>";
    let out = splice_lang(
        LANG_TABLE.as_bytes(),
        &anchor,
        Occurrence::Last,
        bare,
        &scoped,
    )
    .unwrap();
    assert!(String::from_utf8(out)
        .unwrap()
        .contains("<Cell>bare</Cell>"));
    let _ = validate_lang_text("<Row><Cell>k2</Cell></Row>", &scoped).unwrap_err();
    let _ = validate_lang_text(
        "<Table><Row><Cell></Cell><Cell/><Cell>v</Cell></Row></Table>",
        &scoped,
    )
    .unwrap_err();
    let two = "<Table><Row><Cell>k2</Cell><Cell/><Cell>v</Cell></Row>\
               <Row><Cell>k3</Cell><Cell/><Cell>w</Cell></Row></Table>";
    let _ = validate_lang_text(two, &scoped).unwrap_err();
}

#[test]
fn localization_duplicate_key_last_occurrence_is_the_pool_value() {
    let anchor = RowAnchor::for_lang_key("k1");
    let scoped = extract_scoped(LANG_TABLE.as_bytes(), &anchor, Occurrence::Last).unwrap();
    assert_eq!(scoped.matches, 2);
    assert_eq!(scoped.occurrence, 1);
    assert!(scoped.row.contains("one again"));
    let edited = scoped.text().replace("one again", "edited");
    let out = splice_lang(
        LANG_TABLE.as_bytes(),
        &anchor,
        Occurrence::Last,
        &edited,
        &scoped,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        LANG_TABLE.replace("one again", "edited")
    );
}

#[test]
fn lang_form_row_keeps_cells_and_middle_key() {
    let anchor = RowAnchor::for_lang_key("k1");
    let scoped = extract_scoped(LANG_TABLE.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap();
    let edited = lang_row_with(&scoped.row_projection, "k1_new", "new value");
    let text = scoped_text_with_form_row(
        &scoped,
        &scoped.text(),
        "Row",
        true,
        &scoped.row_projection,
        &edited,
    );
    assert!(
        text.contains("<Cell>k1_new</Cell><Cell>k1_new</Cell><Cell>new value</Cell>"),
        "{text}"
    );
    let validated = validate_lang_text(&text, &scoped).unwrap();
    assert_eq!(validated.key, "k1_new");
}

#[test]
fn trivia_refused_document_is_named_refusal() {
    // `--` inside a comment: forgiving loader tolerates,
    // trivia tree refuses; scoped raw names it instead of
    // reserializing siblings.
    let table = "<database><perk_companions><!-- a -- b -->\
        <perk_companion perk_id=\"a\" forward_perk_id=\"x\"/>\
        </perk_companions></database>";
    let anchor = RowAnchor::for_item(&companion("a+x"));
    let err = extract_scoped(table.as_bytes(), &anchor, Occurrence::Nth(0)).unwrap_err();
    assert!(err.0.contains("whole-file Raw"), "{err}");
    // Missing row is named too.
    let gone = RowAnchor::for_item(&companion("zzz+x"));
    let _ = extract_scoped(TABLE.as_bytes(), &gone, Occurrence::Nth(0)).unwrap_err();
}
