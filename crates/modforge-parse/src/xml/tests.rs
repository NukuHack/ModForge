//! Tests for `xml` (split out of `xml.rs` for readability).

use super::*;

#[test]
fn parse_and_render() {
    let doc = parse_str("<?xml version=\"1.0\"?><!DOCTYPE storm SYSTEM \"storm.dtd\"><a x=\"1&amp;2\"><b>hi &lt;there&gt;</b><c/></a>").unwrap();
    assert_eq!(doc.attr("x"), Some("1&2"));
    assert_eq!(doc.children[0].tag, "b");
    assert_eq!(doc.children[0].text, "hi <there>");
    let out = doc.render(0);
    assert!(out.contains("<c />"), "{out}");
    assert!(parse_str("<a><b></a>").is_none());
    assert!(parse_str("not xml").is_none());
    assert!(
        parse_str("<a/><b/>").is_none(),
        "second root dropped silently"
    );
    assert!(parse_str("<a></a><b></b>").is_none());
}

#[test]
fn lossy_shapes_detects_what_reserialize_drops() {
    // Clean canonical document: nothing lossy.
    assert!(lossy_shapes(
        b"<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<a x=\"1\">\n\t<b>hi</b>\n</a>\n"
    )
    .is_empty());
    // Comment-like text inside CDATA/attributes is not a
    // comment (event-based, no substring false positives),
    // but the CDATA itself is a shape.
    let shapes = lossy_shapes(b"<a x=\"<!--\"><![CDATA[<!-- not a comment -->]]></a>");
    assert_eq!(shapes, [LossyShape::CDataSections(1)]);
    let doc = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!DOCTYPE a>\r\n<!-- c --><?pi x?>\r\n<a x=\"1\tx\">lead<b/>tail &nbsp; &#65;</a>";
    let shapes = lossy_shapes(doc.as_bytes());
    for expected in [
        LossyShape::Crlf,
        LossyShape::Comments(1),
        LossyShape::ProcessingInstructions(1),
        LossyShape::Doctype,
        LossyShape::MixedText(1),
        LossyShape::AttributeWhitespace(1),
        LossyShape::EntityReferences(2),
        LossyShape::DeclarationEncoding("utf-8".to_owned()),
    ] {
        assert!(shapes.contains(&expected), "{expected:?} in {shapes:?}");
    }
    // BOM + UTF-16.
    let mut bytes = vec![0xFF, 0xFE];
    for u in "<a/>".encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(lossy_shapes(&bytes), [LossyShape::Bom, LossyShape::Utf16]);
    // Whitespace-trimmed text and outside-root text.
    let shapes = lossy_shapes(b"junk<a> hi </a>");
    assert!(shapes.contains(&LossyShape::OutsideRootText), "{shapes:?}");
    assert!(
        shapes.contains(&LossyShape::TextWhitespace(1)),
        "{shapes:?}"
    );
}

#[test]
fn fused_lossy_parse_matches_standalone_scan() {
    // Corpus warning counts pinned: the fused pass must
    // report exactly what the standalone scan reports,
    // shape for shape, on every document both accept.
    let docs = [
        "<a/>",
        "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<a x=\"1\">\n\t<b>hi</b>\n</a>\n",
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!DOCTYPE a>\r\n<!-- c --><?pi x?>\r\n<a x=\"1\tx\">lead<b/>tail &nbsp; &#65;</a>",
        "<a x=\"<!--\"><![CDATA[<!-- not a comment -->]]></a>",
        "<a> hi </a>",
        "<a><b/>mid<c/>tail</a>",
        "<a>&lt;&gt;&amp;&quot;&apos;&nbsp;&unknown;&#x41;</a>",
        "<a x=\"a\nb\" y=\"&#65;\"/>",
        "<!-- before --><a/><!-- after -->",
        "<?pi?><a><?pi inner?></a>",
        "<a><![CDATA[x]]><b/><![CDATA[y]]></a>",
        "\u{feff}<a/>",
        "<a>\r\n<b/>\r\n</a>",
        "<a>one<b>two</b>three<c>four</c>five</a>",
    ];
    for doc in docs {
        let (root, shapes) = parse_str_detailed_lossy(doc).unwrap();
        assert_eq!(shapes, lossy_shapes(doc.as_bytes()), "{doc:?}");
        assert_eq!(root, parse_str_detailed(doc).unwrap(), "{doc:?}");
    }
}

#[test]
fn bom_utf16() {
    let mut bytes = vec![0xFF, 0xFE];
    for u in "<a/>".encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(parse(&bytes).unwrap().tag, "a");
}
#[test]
fn summary_is_bounded_for_huge_nested_materials() {
    fn material(name: &str, children: Vec<XmlNode>) -> XmlNode {
        let mut node = XmlNode::new("Material");
        node.set_attr("Name", name);
        node.set_attr("TextureId", "121");
        node.set_attr("Specular", "#8E8E8E");
        node.set_attr("GrimeDiffuse", "#332F2F");
        node.set_attr("GrimeGloss", "0.65");
        node.set_attr("ScratchTextureId", "14");
        node.set_attr("ScratchSaturation", "0");
        node.set_attr("ScratchBrightness", "1.03");
        node.children = children;
        node
    }
    // ClothingMaterial-shaped: one Material with many nested
    // Materials, each with their own nested markings.
    let children: Vec<XmlNode> = (0..27)
        .map(|i| {
            material(
                &format!("coat_{i}"),
                (0..4)
                    .map(|j| material(&format!("coat_{i}_marking_{j}"), Vec::new()))
                    .collect(),
            )
        })
        .collect();
    let root = material("Fur_short", children);
    assert_eq!(root.descendant_count(), 27 + 27 * 4);
    let summary = root.summary();
    assert!(summary.chars().count() <= 261, "{summary}");
    assert!(summary.starts_with("Fur_short (TextureId=121"), "{summary}");
    assert!(summary.contains("+1 attrs"), "{summary}");
    assert!(summary.contains("27 children"), "{summary}");
    assert!(summary.contains("135 descendants"), "{summary}");
    assert!(summary.contains("coat_0, coat_1, coat_2, …"), "{summary}");
    assert!(!summary.contains("coat_26"), "{summary}");
    assert!(!summary.contains("marking"), "{summary}");
}

#[test]
fn summary_keeps_small_nodes_readable() {
    let mut leaf = XmlNode::new("PresetItem");
    leaf.set_attr("Name", "longswordTraining");
    leaf.set_attr("Amount", "1");
    assert_eq!(leaf.summary(), "longswordTraining (Amount=1)");

    let mut parent = XmlNode::new("Material");
    parent.set_attr("Name", "Fur_dog_black");
    parent.children = vec![leaf];
    assert_eq!(
        parent.summary(),
        "Fur_dog_black [longswordTraining (Amount=1)]"
    );
}

#[test]
fn parse_str_detailed_reports_line_column_and_reason() {
    // Valid document parses identically to the forgiving path.
    let doc = parse_str_detailed("<a x=\"1\">\n  <b>hi</b>\n</a>").unwrap();
    assert_eq!(doc, parse_str("<a x=\"1\">\n  <b>hi</b>\n</a>").unwrap());

    let err = parse_str_detailed("").unwrap_err();
    assert!(err.message.contains("empty document"), "{err}");
    assert_eq!((err.line, err.column), (1, 1));

    let err = parse_str_detailed("<a>\n<b>\n</a>").unwrap_err();
    assert!(err.message.contains("</b>"), "{err}");
    assert_eq!(err.line, 3, "{err}");

    let err = parse_str_detailed("<a>\n  <b>").unwrap_err();
    assert!(err.message.contains("unclosed element <b>"), "{err}");
    assert_eq!(err.line, 2, "{err}");

    let err = parse_str_detailed("<a/><b/>").unwrap_err();
    assert!(err.message.contains("second root element <b>"), "{err}");

    let err = parse_str_detailed("<a/> trailing").unwrap_err();
    assert!(err.message.contains("outside the root"), "{err}");
    // The forgiving loader keeps tolerating trailing junk.
    assert!(parse_str("<a/> trailing").is_some());

    let err = parse_str_detailed("<a x=\"1\" x=\"2\"/>").unwrap_err();
    assert!(err.message.contains("duplicate attribute `x`"), "{err}");

    let err = parse_str_detailed("</a>").unwrap_err();
    assert!(!err.message.is_empty(), "{err}");

    // Depth cap is an error, not a panic/stack overflow.
    let deep = "<a>".repeat(300);
    let err = parse_str_detailed(&deep).unwrap_err();
    assert!(err.message.contains("256"), "{err}");
    assert!(parse_str(&deep).is_none());
}
