use super::*;
use std::fmt::Write as _;

/// Synthetic shape corpus: every entry must render
/// byte-identical unedited and project to the semantic
/// model the existing parser produces.
const SHAPES: &[(&str, &str)] = &[
    ("bare root", "<root/>"),
    ("paired empty", "<root></root>"),
    ("paired space", "<root> </root>"),
    ("self-closing spacing", "<root  \n/>"),
    (
        "declaration",
        "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<root/>\n",
    ),
    (
        "declaration variants",
        "<?xml version='1.1' encoding='windows-1250' standalone='yes'?><root/>",
    ),
    ("bom", "\u{feff}<?xml version=\"1.0\"?><root/>"),
    ("crlf", "<?xml version=\"1.0\"?>\r\n<root>\r\n\t<a/>\r\n</root>\r\n"),
    ("cr only", "<root>\r<a/>\r</root>"),
    ("comment before root", "<!-- helper --><root/>"),
    ("comment after root", "<root/><!-- tail -->"),
    (
        "comments everywhere",
        "<!-- a --><root><!-- b --><a/><!-- c --></root><!-- d -->",
    ),
    ("pi before root", "<?target data?><root/>"),
    ("pi after root", "<root/><?target?>"),
    ("pi inside", "<root><?go now?><a/></root>"),
    ("doctype", "<!DOCTYPE root><root/>"),
    (
        "doctype subset",
        "<!DOCTYPE root [ <!ENTITY x \"a>b\"> <!-- c > --> ]><root>&x;</root>",
    ),
    (
        "doctype conditional in subset",
        "<!DOCTYPE root [ <![INCLUDE[ <!ENTITY x \"y\"> ]]> ]><root/>",
    ),
    ("attr order and quoting", "<root b='2' a=\"1\" c = '3' d= \"4\" />"),
    ("attr newline spacing", "<root\n\ta=\"1\"\n\tb=\"2\"\n/>"),
    ("attr entities", "<root a=\"&quot;&amp;&#65;&#x42;\" b='&apos;'/>"),
    ("attr tab newline", "<root a=\"p\tq\nr\"/>"),
    ("text entities", "<root>&lt;tag&gt; &amp; &#65; &#x42; &nbsp;end</root>"),
    ("unknown entity text", "<root>&custom; stays</root>"),
    ("cdata", "<root><![CDATA[<not> & markup]]></root>"),
    ("cdata beside text", "<root>pre<![CDATA[mid]]>post</root>"),
    // Literal CRLF/CR in text normalize to LF in
    // the semantic projection; raw bytes render back.
    ("crlf in text", "<root>line one\r\nline two\rline three</root>"),
    ("cr character reference", "<root>a&#13;b</root>"),
    ("mixed text", "<root>before<a/>between<b/>after</root>"),
    (
        "mixed with comment",
        "<root>before<!-- note --><a/>after</root>",
    ),
    (
        "interleaved unknowns",
        "<root><known a=\"1\"/><mystery x=\"y\">deep<deeper/></mystery><known a=\"2\"/></root>",
    ),
    ("namespaced names", "<x:root xmlns:x=\"urn:y\"><x:a-b.c_d/></x:root>"),
    ("deep nesting", "<a><b><c><d><e>text</e></d></c></b></a>"),
    ("close tag spacing", "<root><a></a  ></root >"),
    ("unicode", "<root a=\"příliš\">žluťoučký 🐾</root>"),
    ("empty attr and text", "<root a=\"\"><a></a></root>"),
    (
        "table shape",
        "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<database>\n\t<perks>\n\t\t<!-- keep -->\n\t\t<perk perk_id=\"p1\" price=\"10\" />\n\t</perks>\n</database>\n",
    ),
    ("blank lines", "<root>\n\n\n<a/>\n\n</root>"),
    ("trailing whitespace", "<root/>  \n\t"),
    ("leading whitespace", "  \n<root/>"),
];

#[test]
fn shape_corpus_byte_identity_and_projection() {
    for (name, source) in SHAPES {
        let doc =
            TriviaDoc::parse_str(source).unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
        assert_eq!(doc.render(), *source, "{name}: unedited render differs");
        // Render -> parse is a fixed point.
        let again = TriviaDoc::parse_str(&doc.render()).unwrap();
        assert_eq!(again, doc, "{name}: reparse differs");
        // Semantic identity with the existing model.
        if let Some(semantic) = super::super::parse_str(source) {
            let expected = super::super::clean_node(&semantic);
            assert!(
                doc.root().unwrap().projection_eq(&expected),
                "{name}: projection_eq disagrees with to_xml_node"
            );
            let mut mutated = expected.clone();
            mutated.tag.push('x');
            assert!(!doc.root().unwrap().projection_eq(&mutated), "{name}");
            assert_eq!(
                doc.root().unwrap().to_xml_node(),
                expected,
                "{name}: projection differs from semantic model"
            );
        }
    }
}

#[test]
fn byte_identity_encodings() {
    let text = "<?xml version=\"1.0\" encoding=\"utf-16\"?>\r\n<root a=\"ž\">text</root>";
    for encoding in [TriviaEncoding::Utf16Le, TriviaEncoding::Utf16Be] {
        let mut bytes = match encoding {
            TriviaEncoding::Utf16Le => vec![0xFF, 0xFE],
            _ => vec![0xFE, 0xFF],
        };
        for unit in text.encode_utf16() {
            let pair = match encoding {
                TriviaEncoding::Utf16Le => unit.to_le_bytes(),
                _ => unit.to_be_bytes(),
            };
            bytes.extend_from_slice(&pair);
        }
        let doc = TriviaDoc::parse_bytes(&bytes).unwrap();
        assert_eq!(doc.encoding(), encoding);
        assert!(doc.has_bom());
        assert_eq!(doc.declaration_encoding().as_deref(), Some("utf-16"));
        assert_eq!(doc.render_bytes(), bytes, "unedited bytes differ");
        // An edit re-encodes in the same encoding.
        let mut edited = doc;
        edited.root_mut().unwrap().set_attr("a", "y").unwrap();
        let reparsed = TriviaDoc::parse_bytes(&edited.render_bytes()).unwrap();
        assert_eq!(reparsed.root().unwrap().attr("a").as_deref(), Some("y"));
    }
    let bom_utf8 = b"\xEF\xBB\xBF<root/>";
    let doc = TriviaDoc::parse_bytes(bom_utf8).unwrap();
    assert_eq!(doc.render_bytes(), bom_utf8);
    assert_eq!(
        TriviaDoc::parse_bytes(b"<root/>").unwrap().render_bytes(),
        b"<root/>"
    );
    assert_eq!(
        TriviaDoc::parse_bytes(&[0xFF, 0xFE, 0x3C])
            .unwrap_err()
            .kind,
        TriviaErrorKind::InvalidUtf16
    );
    assert_eq!(
        TriviaDoc::parse_bytes(b"<root>\xff</root>")
            .unwrap_err()
            .kind,
        TriviaErrorKind::InvalidUtf8
    );
}

#[test]
fn attr_edits_touch_only_the_value() {
    let mut doc = TriviaDoc::parse_str("<root  b = '2'   a=\"1\" c=\"&quot;x&quot;\" />").unwrap();
    let root = doc.root_mut().unwrap();
    root.set_attr("a", "9").unwrap();
    assert_eq!(
        doc.render(),
        "<root  b = '2'   a=\"9\" c=\"&quot;x&quot;\" />"
    );
    // New attribute appends; untouched spelling survives.
    doc.root_mut().unwrap().set_attr("d", "a\"b\tc").unwrap();
    assert_eq!(
        doc.render(),
        "<root  b = '2'   a=\"9\" c=\"&quot;x&quot;\" d=\"a&quot;b&#9;c\" />"
    );
    assert!(doc.root_mut().unwrap().remove_attr("b"));
    assert_eq!(
        doc.render(),
        "<root   a=\"9\" c=\"&quot;x&quot;\" d=\"a&quot;b&#9;c\" />"
    );
    assert!(!doc.root_mut().unwrap().remove_attr("nope"));
    assert_eq!(
        doc.root_mut()
            .unwrap()
            .set_attr("bad name", "x")
            .unwrap_err()
            .kind,
        TriviaErrorKind::InvalidName
    );
    // Decoded view.
    assert_eq!(doc.root().unwrap().attr("c").as_deref(), Some("\"x\""));
    assert_eq!(doc.root().unwrap().attr("d").as_deref(), Some("a\"b\tc"));
}

#[test]
fn text_and_child_edits_preserve_neighbours() {
    let source = "<root>before<!-- note --><a x=\"1\"/>mid<![CDATA[raw]]>after</root>";
    let mut doc = TriviaDoc::parse_str(source).unwrap();
    assert_eq!(doc.root().unwrap().text_content(), "beforemidrawafter");
    doc.root_mut().unwrap().set_text("new <text>");
    assert_eq!(
        doc.render(),
        "<root>new &lt;text&gt;<!-- note --><a x=\"1\"/></root>"
    );

    // Self-closing gains a child -> paired; paired loses
    // children -> stays paired.
    let mut doc = TriviaDoc::parse_str("<root><a /></root>").unwrap();
    let a = doc
        .root_mut()
        .unwrap()
        .children_mut()
        .iter_mut()
        .find_map(TriviaNode::as_element_mut)
        .unwrap();
    a.push_child(TriviaNode::comment(" inside ").unwrap());
    assert_eq!(doc.render(), "<root><a><!-- inside --></a></root>");
    let a = doc
        .root_mut()
        .unwrap()
        .children_mut()
        .iter_mut()
        .find_map(TriviaNode::as_element_mut)
        .unwrap();
    a.remove_child(0).unwrap();
    assert_eq!(doc.render(), "<root><a></a></root>");

    // set_text on self-closing, then clear it.
    let mut doc = TriviaDoc::parse_str("<root/>").unwrap();
    doc.root_mut().unwrap().set_text("hi");
    assert_eq!(doc.render(), "<root>hi</root>");
    doc.root_mut().unwrap().set_text("");
    assert_eq!(doc.render(), "<root></root>");
}

#[test]
fn comment_attachment_rules() {
    let source = "<root>\n<!-- for a -->\n<a/> <!-- trailing -->\n<!-- for b -->\n<b/>\n</root>";
    let mut doc = TriviaDoc::parse_str(source).unwrap();
    let root = doc.root().unwrap();
    // children: ws, comment, ws, a, ws, comment, ws,
    // comment, ws, b, ws
    assert_eq!(root.attached_range(3), 1..6);
    assert_eq!(root.attached_range(9), 7..10);
    // Plain remove leaves comments behind.
    let mut plain = doc.clone();
    plain.root_mut().unwrap().remove_child(3).unwrap();
    assert!(plain.render().contains("<!-- for a -->"));
    assert!(plain.render().contains("<!-- trailing -->"));
    // Attached remove takes them.
    let removed = doc.root_mut().unwrap().remove_child_attached(3).unwrap();
    assert_eq!(removed.len(), 5);
    assert_eq!(doc.render(), "<root>\n\n<!-- for b -->\n<b/>\n</root>");
    // Attached move carries the block.
    let mut doc = TriviaDoc::parse_str(source).unwrap();
    let b_index = doc
        .root()
        .unwrap()
        .children()
        .iter()
        .position(|n| n.as_element().is_some_and(|el| el.tag() == "b"))
        .unwrap();
    doc.root_mut()
        .unwrap()
        .move_child_attached(b_index, 3)
        .unwrap();
    let rendered = doc.render();
    assert!(
        rendered.find("<!-- for b -->").unwrap() < rendered.find("<b/>").unwrap()
            && rendered.find("<b/>").unwrap() < rendered.find("<!-- for a -->").unwrap(),
        "{rendered}"
    );
    // Exact move does not carry comments.
    let mut doc = TriviaDoc::parse_str(source).unwrap();
    doc.root_mut().unwrap().move_child(9, 3).unwrap();
    let rendered = doc.render();
    assert!(
        rendered.find("<b/>").unwrap() < rendered.find("<a/>").unwrap()
            && rendered.find("<!-- for b -->").unwrap() > rendered.find("<a/>").unwrap(),
        "{rendered}"
    );
    // Out-of-bounds is a named error, never a panic.
    let root = doc.root_mut().unwrap();
    assert_eq!(
        root.remove_child(99).unwrap_err().kind,
        TriviaErrorKind::IndexOutOfBounds
    );
    assert_eq!(
        root.move_child(0, 99).unwrap_err().kind,
        TriviaErrorKind::IndexOutOfBounds
    );
    assert_eq!(
        root.insert_child(99, TriviaNode::text("x"))
            .unwrap_err()
            .kind,
        TriviaErrorKind::IndexOutOfBounds
    );
}

#[test]
fn defensive_named_errors() {
    let cases: &[(&str, TriviaErrorKind)] = &[
        ("<!-- a -- b --><root/>", TriviaErrorKind::InvalidComment),
        ("<!-- a ---><root/>", TriviaErrorKind::InvalidComment),
        (
            "<root><![INCLUDE[<a/>]]></root>",
            TriviaErrorKind::UnsupportedMarkup,
        ),
        ("<![CDATA[x]]><root/>", TriviaErrorKind::CDataOutsideRoot),
        ("text<root/>", TriviaErrorKind::TextOutsideRoot),
        ("<root/>text", TriviaErrorKind::TextOutsideRoot),
        ("<a/><b/>", TriviaErrorKind::SecondRoot),
        ("", TriviaErrorKind::NoRoot),
        ("<!-- only -->", TriviaErrorKind::NoRoot),
        (
            "<a><b></a></b>",
            TriviaErrorKind::MismatchedClose {
                expected: "b".to_owned(),
                found: "a".to_owned(),
            },
        ),
        (
            "</a>",
            TriviaErrorKind::StrayClose {
                tag: "a".to_owned(),
            },
        ),
        (
            "<a><b>",
            TriviaErrorKind::UnclosedElement {
                tag: "b".to_owned(),
            },
        ),
        (
            "<a x=\"1\" x=\"2\"/>",
            TriviaErrorKind::DuplicateAttribute {
                name: "x".to_owned(),
            },
        ),
        ("<a>&bare</a>", TriviaErrorKind::InvalidEntity),
        ("<a>&#xD800;</a>", TriviaErrorKind::InvalidEntity),
        ("<a>&#0;</a>", TriviaErrorKind::InvalidEntity),
        (
            "<?xml version=\"1.0\"?><?xml v?><a/>",
            TriviaErrorKind::ReservedPiTarget,
        ),
        (
            " <?xml version=\"1.0\"?><a/>",
            TriviaErrorKind::ReservedPiTarget,
        ),
        ("<a/><!DOCTYPE a>", TriviaErrorKind::DoctypeAfterRoot),
        (
            "<a>]]></a>",
            TriviaErrorKind::UnexpectedChar { what: "text" },
        ),
        (
            "<a x=\"<\"/>",
            TriviaErrorKind::UnexpectedChar {
                what: "attribute value",
            },
        ),
        (
            "<!-- open",
            TriviaErrorKind::Unterminated { what: "comment" },
        ),
        ("<a", TriviaErrorKind::Unterminated { what: "tag" }),
        ("<1a/>", TriviaErrorKind::InvalidName),
    ];
    for (source, kind) in cases {
        assert_eq!(
            TriviaDoc::parse_str(source).unwrap_err().kind,
            *kind,
            "{source:?}"
        );
    }
    // Depth cap: named error, no stack overflow.
    let deep = "<a>".repeat(MAX_TRIVIA_DEPTH + 10);
    assert_eq!(
        TriviaDoc::parse_str(&deep).unwrap_err().kind,
        TriviaErrorKind::TooDeep
    );
    let at_cap = format!(
        "{}x{}",
        "<a>".repeat(MAX_TRIVIA_DEPTH),
        "</a>".repeat(MAX_TRIVIA_DEPTH)
    );
    assert_eq!(TriviaDoc::parse_str(&at_cap).unwrap().render(), at_cap);
}

#[test]
fn constructors_validate() {
    assert_eq!(
        TriviaNode::comment("a -- b").unwrap_err().kind,
        TriviaErrorKind::InvalidComment
    );
    TriviaNode::cdata("a ]]> b").unwrap_err();
    assert_eq!(
        TriviaNode::pi("xml", "x").unwrap_err().kind,
        TriviaErrorKind::ReservedPiTarget
    );
    TriviaNode::element("bad name").unwrap_err();
    let mut el = TriviaElement::new("row").unwrap();
    el.set_attr("id", "1").unwrap();
    el.push_child(TriviaNode::text("a & b"));
    let mut doc = TriviaDoc::parse_str("<root/>").unwrap();
    doc.root_mut().unwrap().push_child(TriviaNode::Element(el));
    assert_eq!(doc.render(), "<root><row id=\"1\">a &amp; b</row></root>");
}

// ── Projection sync ─────────────────────────────────────────

fn sync(source: &str, edit: impl FnOnce(&mut XmlNode)) -> String {
    let mut doc = TriviaDoc::parse_str(source).unwrap();
    let baseline = doc.root().unwrap().to_xml_node();
    let mut current = baseline.clone();
    edit(&mut current);
    assert!(doc.sync_from_projection(&baseline, &current));
    assert_eq!(
        doc.root().unwrap().to_xml_node(),
        current,
        "projection after sync must equal the edited model"
    );
    doc.render()
}

#[test]
fn sync_preserves_comments_mixed_text_and_unknowns() {
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\r\n<root>\r\n\t<!-- keep me -->\r\n\t<known a='1'>before<mystery/>after</known>\r\n</root>\r\n";
    let rendered = sync(source, |root| {
        root.children[0].set_attr("a", "2");
    });
    assert_eq!(
        rendered,
        source.replace("a='1'", "a='2'"),
        "only the touched attribute value may change"
    );
    // Text edit: comment and unknown child stay in place.
    let rendered = sync("<root><!-- c --><row>old<unknown/></row></root>", |root| {
        root.children[0].text = "new".to_owned();
    });
    assert_eq!(rendered, "<root><!-- c --><row>new<unknown/></row></root>");
    // Attr removal + addition + reorder.
    let rendered = sync("<root a=\"1\" b='2' c=\"3\"/>", |root| {
        root.attrs = vec![
            ("c".to_owned(), "3".to_owned()),
            ("a".to_owned(), "9".to_owned()),
            ("d".to_owned(), "4".to_owned()),
        ];
    });
    assert_eq!(rendered, "<root c=\"3\" a=\"9\" d=\"4\"/>");
    // Root rename keeps children/comments.
    let rendered = sync("<old><!-- c --><a/></old>", |root| {
        root.tag = "new".to_owned();
    });
    assert_eq!(rendered, "<new><!-- c --><a/></new>");
}

#[test]
fn sync_insert_remove_move_children() {
    let source = "<root>\n\t<!-- for a -->\n\t<a id=\"a\"/>\n\t<b id=\"b\"/>\n</root>";
    // Delete a: its comment stays (never silent loss).
    let rendered = sync(source, |root| {
        root.children.remove(0);
    });
    assert_eq!(
        rendered,
        "<root>\n\t<!-- for a -->\n\t\n\t<b id=\"b\"/>\n</root>"
    );
    // Insert between, with replicated indentation.
    let rendered = sync(source, |root| {
        let mut row = XmlNode::new("row");
        row.set_attr("id", "x");
        root.children.insert(1, row);
    });
    assert_eq!(
        rendered,
        "<root>\n\t<!-- for a -->\n\t<a id=\"a\"/>\n\t<row id=\"x\" />\n\t<b id=\"b\"/>\n</root>"
    );
    // Insert before the first: ahead of its attached
    // comment, so the comment still describes <a>.
    let rendered = sync(source, |root| {
        root.children.insert(0, XmlNode::new("row"));
    });
    assert_eq!(
        rendered,
        "<root>\n\t<row />\n\t<!-- for a -->\n\t<a id=\"a\"/>\n\t<b id=\"b\"/>\n</root>"
    );
    // Move b before a: b has no comment; a's comment
    // travels with a.
    let rendered = sync(source, |root| {
        root.children.swap(0, 1);
    });
    assert_eq!(
        rendered,
        "<root>\n\t<b id=\"b\"/>\n\t<!-- for a -->\n\t<a id=\"a\"/>\n</root>"
    );
    // Consecutive inserts keep their order.
    let rendered = sync("<root><a/></root>", |root| {
        root.children.insert(1, XmlNode::new("x"));
        root.children.insert(2, XmlNode::new("y"));
    });
    assert_eq!(rendered, "<root><a/><x /><y /></root>");
    // Insert into empty paired / self-closing roots.
    assert_eq!(
        sync("<root>\n</root>", |root| {
            root.children.push(XmlNode::new("a"));
        }),
        "<root><a />\n</root>"
    );
    assert_eq!(
        sync("<root/>", |root| {
            root.children.push(XmlNode::new("a"));
        }),
        "<root><a /></root>"
    );
    // Renamed child: remove+insert, comment stays adjacent.
    let rendered = sync(source, |root| {
        root.children[0].tag = "renamed".to_owned();
    });
    assert!(rendered.contains("<!-- for a -->"), "{rendered}");
    assert!(rendered.contains("<renamed id=\"a\" />"), "{rendered}");
}

// ── Seeded fuzz ─────────────────────────────────────────────

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[test]
fn truncation_and_flip_fuzz_never_panics_and_partitions() {
    let bases: Vec<&str> = SHAPES.iter().map(|(_, source)| *source).collect();
    let mut rng = Rng(0x5eed_1234_5678_9abc);
    for _ in 0..4000 {
        let base = bases[rng.below(bases.len())];
        let mut mutated = base.as_bytes().to_vec();
        match rng.below(3) {
            0 => mutated.truncate(rng.below(mutated.len() + 1)),
            1 => {
                if !mutated.is_empty() {
                    let at = rng.below(mutated.len());
                    mutated[at] = b"<>\"'/=!?-[]&;# \n\tabc"[rng.below(18)];
                }
            }
            _ => {
                if mutated.len() > 1 {
                    let at = rng.below(mutated.len());
                    mutated.remove(at);
                }
            }
        }
        // Byte-level entry point too (BOM/UTF-16 sniffing).
        if let Ok(doc) = TriviaDoc::parse_bytes(&mutated) {
            assert_eq!(
                doc.render_bytes(),
                mutated,
                "accepted input must render byte-identical"
            );
        }
        if let Ok(text) = std::str::from_utf8(&mutated)
            && let Ok(doc) = TriviaDoc::parse_str(text)
        {
            assert_eq!(doc.render(), text);
            let again = TriviaDoc::parse_str(&doc.render()).unwrap();
            assert_eq!(again, doc);
        }
    }
}

#[test]
fn generated_docs_and_random_projection_edits() {
    let mut rng = Rng(0xabcd_ef01_2345_6789);
    for _round in 0..300 {
        // Generate a document from shape pieces.
        let mut source = String::new();
        if rng.below(2) == 0 {
            source.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
        }
        if rng.below(3) == 0 {
            source.push_str("<!-- header -->\n");
        }
        source.push_str("<root>\n");
        let rows = 1 + rng.below(6);
        for row in 0..rows {
            if rng.below(3) == 0 {
                let _ = writeln!(source, "\t<!-- row {row} -->");
            }
            match rng.below(4) {
                0 => {
                    let _ = writeln!(source, "\t<row id=\"r{row}\" v='{row}'/>");
                }
                1 => {
                    let _ = writeln!(
                        source,
                        "\t<row id=\"r{row}\">text {row}<unknown a=\"&amp;\"/></row>"
                    );
                }
                2 => {
                    let _ = writeln!(
                        source,
                        "\t<row id=\"r{row}\">pre<![CDATA[<raw>]]>post</row>"
                    );
                }
                _ => {
                    let _ = writeln!(source, "\t<other id=\"r{row}\"><?pi d?></other>");
                }
            }
        }
        source.push_str("</root>\n");
        let mut doc = TriviaDoc::parse_str(&source).unwrap();
        assert_eq!(doc.render(), source);
        let baseline = doc.root().unwrap().to_xml_node();
        let mut current = baseline.clone();
        // Random projection edits.
        for _ in 0..=rng.below(4) {
            if current.children.is_empty() {
                break;
            }
            let at = rng.below(current.children.len());
            match rng.below(6) {
                0 => current.children[at].set_attr("v", format!("{}", rng.below(100))),
                1 => {
                    current.children[at].attrs.retain(|(name, _)| name != "v");
                }
                2 => current.children[at].text = format!("edited {}", rng.below(100)),
                3 => {
                    let mut row = XmlNode::new("inserted");
                    row.set_attr("id", format!("i{}", rng.below(1000)));
                    current.children.insert(at, row);
                }
                4 => {
                    current.children.remove(at);
                }
                _ => {
                    let to = rng.below(current.children.len());
                    let row = current.children.remove(at);
                    current.children.insert(to, row);
                }
            }
        }
        let comments_before = source.matches("<!--").count();
        assert!(doc.sync_from_projection(&baseline, &current));
        assert_eq!(
            doc.root().unwrap().to_xml_node(),
            current,
            "sync projection identity failed for {source:?}"
        );
        let rendered = doc.render();
        assert_eq!(
            rendered.matches("<!--").count(),
            comments_before,
            "comments must survive sync: {rendered}"
        );
        // Rendered output reparses to the same projection.
        let reparsed = TriviaDoc::parse_str(&rendered).unwrap();
        assert_eq!(reparsed.root().unwrap().to_xml_node(), current);
        assert_eq!(reparsed.render(), rendered);
    }
}

// ── Typed-projection diff sync (stage 3) ───────────────────

fn typed_node(tag: &str, attrs: &[(&str, &str)], children: Vec<XmlNode>) -> XmlNode {
    XmlNode {
        tag: tag.to_owned(),
        attrs: attrs
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect(),
        children,
        text: String::new(),
    }
}

#[test]
fn typed_sync_preserves_what_the_model_cannot_see() {
    // Typed projection: known attrs first, extra child
    // after typed ones, direct text dropped, an empty
    // default invented, a wrapper attribute dropped.
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\r\n<!-- head -->\r\n<Root B='2' A=\"1\">mixed<!-- keep --><Extra x=\"1\"/>between<Typed Name=\"t\" Dropped=\"gone\"/>tail</Root>\r\n";
    let baseline = typed_node(
        "Root",
        &[("A", "1"), ("B", "2")],
        vec![
            typed_node("Typed", &[("Name", "t"), ("Missing", "")], vec![]),
            typed_node("Extra", &[("x", "1")], vec![]),
        ],
    );
    let backing = TypedTrivia::parse_str(source, baseline.clone()).expect("gate passes");
    // Unedited: byte-identical, no invented default.
    let (text, bytes) = backing
        .render(&baseline, |_| panic!("unedited skips verify"))
        .unwrap();
    assert_eq!(text, source);
    assert_eq!(bytes, source.as_bytes());
    // Edited attr: only that value changes; order, quoting,
    // comments, mixed text, interleaved extra, dropped
    // attribute and encoding spelling all survive.
    let mut current = baseline.clone();
    current.children[0].set_attr("Name", "edited");
    let (text, _) = backing.render(&current, |_| true).unwrap();
    assert_eq!(text, source.replace("Name=\"t\"", "Name=\"edited\""));
    // Setting the invented default adds it; removing a
    // known attribute removes only it.
    let mut current = baseline.clone();
    current.children[0].set_attr("Missing", "now");
    current.attrs.retain(|(name, _)| name != "B");
    let (text, _) = backing.render(&current, |_| true).unwrap();
    assert!(text.contains("Missing=\"now\""), "{text}");
    assert!(!text.contains("B='2'"), "{text}");
    assert!(text.contains("Dropped=\"gone\""), "{text}");
    // Verification failure is a named fallback, cached.
    let mut current = baseline;
    current.set_attr("A", "9");
    assert!(backing.render(&current, |_| false).is_none());
    assert!(backing.render(&current, |_| panic!("cached")).is_none());
}

#[test]
fn typed_sync_delete_keeps_comments_move_carries_them() {
    let source = "<Root>\n\t<!-- about a -->\n\t<Item Name=\"a\"/>\n\t<!-- about b -->\n\t<Item Name=\"b\"/>\n</Root>\n";
    let baseline = typed_node(
        "Root",
        &[],
        vec![
            typed_node("Item", &[("Name", "a")], vec![]),
            typed_node("Item", &[("Name", "b")], vec![]),
        ],
    );
    let backing = TypedTrivia::parse_str(source, baseline.clone()).unwrap();
    // Delete a: its comment stays in place.
    let mut current = baseline.clone();
    current.children.remove(0);
    let (text, _) = backing.render(&current, |_| true).unwrap();
    assert!(text.contains("<!-- about a -->"), "{text}");
    assert!(!text.contains("Name=\"a\""), "{text}");
    assert!(text.contains("<!-- about b -->"), "{text}");
    // Move b before a: comments travel with their items.
    let mut current = baseline.clone();
    current.children.reverse();
    let (text, _) = backing.render(&current, |_| true).unwrap();
    let b_comment = text.find("about b").unwrap();
    let b_item = text.find("Name=\"b\"").unwrap();
    let a_comment = text.find("about a").unwrap();
    let a_item = text.find("Name=\"a\"").unwrap();
    assert!(
        b_comment < b_item && b_item < a_comment && a_comment < a_item,
        "{text}"
    );
    // Insert between: canonical node, neighbours untouched.
    let mut current = baseline;
    current
        .children
        .insert(1, typed_node("Item", &[("Name", "new")], vec![]));
    let (text, _) = backing.render(&current, |_| true).unwrap();
    assert!(text.contains("<Item Name=\"new\" />"), "{text}");
    assert!(text.contains("<!-- about a -->"), "{text}");
    assert!(text.contains("<!-- about b -->"), "{text}");
}

#[test]
fn typed_gate_rejects_unaccounted_shapes() {
    let baseline = typed_node("Root", &[("A", "1")], vec![typed_node("Item", &[], vec![])]);
    // Extra element the projection does not account for.
    assert!(
        TypedTrivia::parse_str("<Root A=\"1\"><Item/><Other/></Root>", baseline.clone()).is_none()
    );
    // Attribute value the projection disagrees with.
    assert!(TypedTrivia::parse_str("<Root A=\"2\"><Item/></Root>", baseline.clone()).is_none());
    // Non-empty projection text the document does not have.
    let mut texty = baseline.clone();
    texty.text = "hello".to_owned();
    assert!(TypedTrivia::parse_str("<Root A=\"1\"><Item/></Root>", texty).is_none());
    // Forgiving-loader-only shape: invalid comment.
    assert!(
        TypedTrivia::parse_str("<!-- a -- b --><Root A=\"1\"><Item/></Root>", baseline).is_none()
    );
}

#[test]
fn typed_fragment_keeps_fragment_form() {
    let source = "<!-- cmds -->\n<Wait seconds=\"1\"/>\n<Console command=\"x\"/>\n";
    let baseline = typed_node(
        "",
        &[],
        vec![
            typed_node("Wait", &[("seconds", "1")], vec![]),
            typed_node("Console", &[("command", "x")], vec![]),
        ],
    );
    let backing = TypedTrivia::parse_fragment_str(source, baseline.clone()).unwrap();
    assert!(backing.doc().is_rootless());
    let (text, _) = backing.render(&baseline, |_| panic!("unedited")).unwrap();
    assert_eq!(text, source);
    let mut current = baseline;
    current.children[0].set_attr("seconds", "5");
    current
        .children
        .push(typed_node("WaitSingleFrame", &[], vec![]));
    let (text, _) = backing.render(&current, |_| true).unwrap();
    assert_eq!(
        text,
        "<!-- cmds -->\n<Wait seconds=\"5\"/>\n<Console command=\"x\"/>\n<WaitSingleFrame />\n"
    );
}
