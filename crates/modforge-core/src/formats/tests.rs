//! Tests for `formats` (split out of `formats.rs` for readability).

use super::*;

#[test]
fn known_shape_tables_stay_sorted_for_binary_search() {
    assert!(KNOWN_COMMANDS.is_sorted());
    assert!(GAME_XML_REGISTRY.iter().map(|s| s.root).is_sorted());
    for shape in GAME_XML_REGISTRY {
        assert!(shape.children.is_sorted(), "{}", shape.root);
        assert!(shape.rows.is_sorted(), "{}", shape.root);
        // Every registry root must find itself.
        assert_eq!(known_game_xml(shape.root).map(|s| s.root), Some(shape.root));
    }
    assert!(SKALD_SECTIONS.iter().map(|(kind, _)| *kind).is_sorted());
    for (kind, sections) in SKALD_SECTIONS {
        assert!(sections.is_sorted(), "{kind}");
    }
}

#[test]
fn blend_space_round_trips() {
    let text = r#"<?xml version="1.0" encoding="us-ascii"?>
<ParaGroup>
	<Dimensions>
		<Param Name="MoveSpeed" Min="0.8" Max="1.5" Cells="9" Scale="2" />
	</Dimensions>
	<ExampleList>
		<Example SetPara0="0.8" AName="walk" PlaybackScale="0.7" />
	</ExampleList>
	<Blendable>
		<Face p0="0" p1="0" />
	</Blendable>
</ParaGroup>
"#;
    let file = BlendSpace::parse(text.as_bytes()).unwrap();
    assert!(!file.combined);
    assert_eq!(file.animation_names(), ["walk"]);
    assert!(file.novel_shapes().is_empty(), "{:?}", file.novel_shapes());
    assert_eq!(BlendSpace::parse(file.serialize().as_bytes()), Some(file));

    let comb = BlendSpace::parse(
        r#"<CombinedBlendSpace><Dimensions><Param name="MoveSpeed" /></Dimensions><BlendSpaces><BlendSpace AName="a.bspace" /></BlendSpaces></CombinedBlendSpace>"#.as_bytes(),
    )
    .unwrap();
    assert!(comb.combined);
    assert_eq!(comb.animation_names(), ["a.bspace"]);
    assert!(BlendSpace::parse(b"<Nope />").is_none());
}

#[test]
fn prefab_and_commands_round_trip() {
    let prefab_root = crate::xml::parse_str(
        r#"<Prefab Id="abc"><Objects><Object EntityClass="AnimalSpawner" Id="x" Name="s" Type="Entity"><Properties RespawnDays="1" /></Object></Objects></Prefab>"#,
    )
    .unwrap();
    let prefab = Prefab::from_root(&prefab_root, false).unwrap();
    assert_eq!(prefab.attrs, [("Id".to_owned(), "abc".to_owned())]);
    assert_eq!(prefab.objects().len(), 1);
    assert!(prefab.novel_shapes().is_empty());
    let reparsed = crate::xml::parse_str(&prefab.serialize()).unwrap();
    assert_eq!(Prefab::from_root(&reparsed, false), Some(prefab));

    let commands = CommandList::parse_str(
        r#"<Commands><WaitUntilReady /><Wait seconds="5" /><Console command="goto x" /></Commands>"#,
    )
    .unwrap();
    assert_eq!(commands.commands.len(), 3);
    assert!(commands.novel_shapes().is_empty());
    assert_eq!(
        CommandList::parse_str(&commands.serialize()),
        Some(commands)
    );
}

#[test]
fn anim_json_shapes() {
    let parse =
        |bytes: &[u8]| AnimJson::from_value(&crate::services::parse_json_lenient(bytes).ok()?);
    let json = parse(
        br#"{"entries": [{"path": "a.dba", "condition": {"and": {"conditions": [{"inFolder": {"path": "a/"}}, {"nameContains": {"substring": "x"}}]}},},],}"#,
    )
    .unwrap();
    assert_eq!(json.entries.len(), 1);
    assert!(json.novel_shapes().is_empty(), "{:?}", json.novel_shapes());
    let novel = parse(br#"{"entries": [{"path": "a", "future": 1}], "extra": 2}"#).unwrap();
    assert_eq!(
        novel.novel_shapes(),
        ["entry key \"future\"", "top-level key \"extra\""]
    );
    assert!(parse(br#"{"nope": []}"#).is_none());
}
