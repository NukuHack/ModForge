//! Tests for `storm` (split out of `storm.rs` for readability).

use super::*;

#[test]
fn round_trip() {
    let xml = r#"<storm category="clothes"><common><source path="a.xml"/></common>
    <tasks><task name="t" class="C"><source path="x"/><source path="y"/></task></tasks>
    <rules><rule name="r1" mode="m" comment="c"><conditions><hasName name="n"/></conditions>
    <operations><setUnderwear name="u"/></operations></rule></rules></storm>"#;
    let storm = Storm::parse_bytes(xml.as_bytes());
    assert_eq!(storm.category.as_deref(), Some("clothes"));
    assert_eq!(storm.common_sources, vec!["a.xml"]);
    assert_eq!(storm.tasks[0].attr("sources"), Some("x,y"));
    assert_eq!(storm.rules[0].name(), Some("r1"));
    assert_eq!(storm.rules[0].selectors[0].tag, "hasName");
    // Stage 4: unedited serialize is the original
    // document byte-for-byte, `<conditions>` included.
    assert!(storm.preserves_trivia());
    let out = storm.serialize();
    assert_eq!(out, xml);
    let again = Storm::parse_bytes(out.as_bytes());
    assert_eq!(again.rules.len(), 1);
    assert_eq!(again.tasks[0].attr("sources"), Some("x,y"));
    assert_eq!(Storm::parse_bytes(b"garbage"), Storm::default());
}

#[test]
fn unknown_nodes_survive_round_trip() {
    // Everything ModForge does not model must come back out verbatim:
    // root attrs, unknown sections, unknown children of known
    // sections/rules/tasks, and nested custom-selector content.
    let xml = r#"<storm category="c" version="9"><common><source path="a.xml"/><include path="b.xml"/></common>
    <tasks><task name="t"><source path="x"/><note text="keep"/></task><group name="g"/></tasks>
    <customSelectors><mine><nested deep="1">text</nested></mine></customSelectors>
    <rules><rule name="r"><selectors><isMan/></selectors><operations/><future flag="1"/></rule><comment/></rules>
    <brandNewSection><child/></brandNewSection></storm>"#;
    let storm = Storm::parse_bytes(xml.as_bytes());
    let out = storm.serialize();
    for kept in [
        "version=\"9\"",
        "<include path=\"b.xml\" />",
        "<note text=\"keep\" />",
        "<group name=\"g\" />",
        "<nested deep=\"1\">text</nested>",
        "<future flag=\"1\" />",
        "<comment />",
        "<brandNewSection>",
    ] {
        assert!(out.contains(kept), "lost {kept} in:\n{out}");
    }
    // Stable: re-parsing the output serializes identically.
    let again = Storm::parse_bytes(out.as_bytes());
    assert_eq!(again.serialize(), out);
}

#[test]
fn parse_str_detailed_round_trip_and_errors() {
    let xml = r#"<storm category="clothes"><rules><rule name="r1"><conditions><hasName name="n"/></conditions><operations><setUnderwear name="u"/></operations></rule></rules><customThing x="1"/></storm>"#;
    let (storm, warnings) = Storm::parse_str_detailed(xml).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let (back, _) = Storm::parse_str_detailed(&storm.serialize()).unwrap();
    assert_eq!(storm.serialize(), back.serialize());

    let err = Storm::parse_str_detailed("<perk/>").unwrap_err();
    assert!(
        err.message.contains("expected root element <storm>"),
        "{err}"
    );
    // Malformed is an error here, never an empty storm.
    let _ = Storm::parse_str_detailed("<storm><rules>").unwrap_err();
}

#[test]
fn from_root_owned_matches_borrowed() {
    let doc = r#"<storm category=" cat " Extra="e"><common><source path="a.xml"/><source> b.xml </source><source path=""/><odd> o </odd></common><tasks><task id="1"><source path="x"/><kid> k </kid><source>y</source><source path=""/></task><oddTask/></tasks><customselectors><sel><nested> n </nested></sel></customselectors><customoperations><op/></customoperations><rules><rule id="r"><selectors><s1/></selectors><conditions><c1/></conditions><operations><o1/></operations><extra> e </extra></rule><oddRule/></rules><unknownSection> u </unknownSection></storm>"#;
    let root = crate::xml::parse_str(doc).unwrap();
    let borrowed = Storm::from_root(&root);
    let owned = Storm::from_root_owned(root);
    assert_eq!(borrowed.serialize(), owned.serialize());
    assert_eq!(
        Storm::parse_bytes(doc.as_bytes()).serialize(),
        owned.serialize()
    );
}

#[test]
fn trivia_edited_save_patches_original() {
    let xml = "<!DOCTYPE storm SYSTEM \"storm.dtd\">\n<!-- tuned -->\r\n<storm category='c'>\r\n<rules>\r\n<rule name=\"r\" comment=\"keep\"><conditions><hasName name=\"n\"/></conditions><operations><setUnderwear name=\"u\"/></operations></rule>\r\n</rules>\r\n</storm>\r\n";
    let mut storm = Storm::parse_bytes(xml.as_bytes());
    assert!(storm.preserves_trivia());
    assert_eq!(storm.serialize_bytes(), xml.as_bytes());
    storm.rules[0].set_attr("name", "r2");
    let out = storm.serialize();
    assert_eq!(out, xml.replace("name=\"r\"", "name=\"r2\""));
    // Forgiving-loader-only shape (invalid comment)
    // falls back canonical, never silently.
    let fallback =
        Storm::parse_bytes(b"<!-- a -- b --><storm><rules><rule name=\"r\"/></rules></storm>");
    assert!(!fallback.preserves_trivia());
    assert!(fallback.serialize().contains("<rule name=\"r\""));
    assert!(fallback.trivia_document_bytes().is_none());
}
