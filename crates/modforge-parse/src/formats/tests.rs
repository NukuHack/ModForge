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
    let parse = |bytes: &[u8]| AnimJson::from_value(&parse_json_lenient(bytes).ok()?);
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

#[test]
fn borrowed_counts_match_typed_models() {
    // Scan counting must agree with building the typed
    // model, including wrong-root declines.
    let docs = [
        "<ParaGroup><ExampleList><Example AName=\"a\"/><Example/></ExampleList><BlendSpaces><BlendSpace AName=\"b\"/></BlendSpaces></ParaGroup>",
        "<CombinedBlendSpace><BlendSpaces><BlendSpace AName=\"b\"/><BlendSpace AName=\"c\"/></BlendSpaces></CombinedBlendSpace>",
        "<Prefab Id=\"p\"><Objects><Object/><Object/></Objects><Tags><Tag/></Tags><Objects><Object/></Objects></Prefab>",
        "<Commands><Wait seconds=\"1\"/><Console command=\"x\"/></Commands>",
        "<CharacterDefinition><AttachmentList><Attachment/><Attachment/></AttachmentList><AttachmentList/></CharacterDefinition>",
        "<Database><Skald><Quest/><Dialog/></Skald><Skald><Quest/></Skald></Database>",
        "<Database><Other/></Database>",
        "<ActionMaps><actionmap><action/><action/></actionmap><actionmap/></ActionMaps>",
        "<ActionMaps/>",
        "<Nope><Kid/></Nope>",
    ];
    for doc in docs {
        let root = crate::xml::parse_str(doc).unwrap();
        assert_eq!(
            BlendSpace::animation_count_in_root(&root),
            BlendSpace::from_root(&root, true).map(|f| f.animation_names().len()),
            "{doc}"
        );
        assert_eq!(
            Prefab::object_count_in_root(&root),
            Prefab::from_root(&root, true).map(|f| f.objects().len()),
            "{doc}"
        );
        assert_eq!(
            CommandList::command_count_in_root(&root),
            CommandList::from_root(&root, true).map(|f| f.commands.len()),
            "{doc}"
        );
        assert_eq!(
            CharacterDefinition::attachment_count_in_root(&root),
            CharacterDefinition::from_root(&root, true).map(|f| f.attachments().len()),
            "{doc}"
        );
        assert_eq!(
            SkaldDatabase::entry_count_in_root(&root),
            SkaldDatabase::from_root(&root, true).map(|f| f.entries.len()),
            "{doc}"
        );
        assert_eq!(
            GameXml::entry_count_in_root(&root),
            GameXml::from_root(&root, true).map(|f| f.entry_count()),
            "{doc}"
        );
    }
    for json in [
        r#"{"entries":[1,2,3],"extra":{"a":1}}"#,
        r#"{"entries":[]}"#,
        r#"{"other":[]}"#,
        r#"{"entries":{}}"#,
        r"[1,2]",
    ] {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(
            AnimJson::entry_count_in_value(&value),
            AnimJson::from_value(&value).map(|f| f.entries.len()),
            "{json}"
        );
    }
}

#[test]
fn scene_summary_prefab_rows_refs_and_warnings() {
    let root = crate::xml::parse_str(
        r#"<Prefab Id="p1" Future="kept"><Objects>
          <Object Name="rock" Type="Brush" Pos="1,2,3" Rotate="0,0,0,1" Scale="2" Custom="x">
            <Brush File="Objects/rock.cgf" Material="Objects/rock.mtl"/>
            <Properties Texture="Objects/rock_dif.dds"/>
          </Object>
          <Object Name="spawner" Type="Entity" EntityClass="AnimalSpawner" Pos="here"/>
        </Objects><Tags><Tag Name="t"/></Tags><Mystery><Thing/></Mystery></Prefab>"#,
    )
    .unwrap();
    let summary = scene_summary(&root, 10).unwrap();
    assert_eq!(summary.kind, SceneKind::Prefab);
    assert_eq!(summary.title, "Prefab Id=p1");
    assert_eq!(summary.total_rows, 2);
    assert_eq!(
        summary.counts,
        [("objects".to_owned(), 2), ("tags".to_owned(), 1)]
    );
    // Root whitelist only: Future stays raw-tree territory.
    assert_eq!(summary.root_fields.len(), 1);
    let rock = &summary.rows[0];
    assert_eq!(rock.path, [0, 0]);
    assert_eq!(rock.label, "rock");
    assert!(rock.fields.iter().any(|f| f.attr == "Pos" && f.numeric));
    assert!(!rock.fields.iter().any(|f| f.attr == "Custom"));
    let kinds: Vec<_> = rock
        .refs
        .iter()
        .map(|r| (r.kind, r.value.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (SceneRefKind::Model, "Objects/rock.cgf"),
            (SceneRefKind::Material, "Objects/rock.mtl"),
            (SceneRefKind::Texture, "Objects/rock_dif.dds"),
        ]
    );
    assert_eq!(
        summary.warnings,
        [r#"object spawner: Pos="here" is not a numeric vector"#]
    );
    // Limit bounds rows, not counts/warnings.
    let limited = scene_summary(&root, 1).unwrap();
    assert_eq!(limited.rows.len(), 1);
    assert_eq!(limited.total_rows, 2);
    assert_eq!(limited.warnings, summary.warnings);
    // In-place edit through the row path; unknown shapes ride along.
    let mut edited = root;
    let object = scene_row_mut(&mut edited, &rock.path).unwrap();
    object.set_attr("Pos", "4,5,6");
    assert_eq!(edited.children[0].children[0].attr("Pos"), Some("4,5,6"));
    assert_eq!(edited.attr("Future"), Some("kept"));
    assert!(scene_row_mut(&mut edited, &[9, 9]).is_none());
}

#[test]
fn scene_summary_cdf_model_attachments_and_duplicates() {
    let root = crate::xml::parse_str(
        r#"<CharacterDefinition>
          <Model File="Objects/Characters/henry.chr"/>
          <AttachmentList>
            <Attachment Type="CA_SKIN" AName="body" Binding="Objects/Characters/body.skin" Material="body_mat"/>
            <Attachment Type="CA_BONE" AName="body" Binding="Objects/hat.cgf"/>
            <Attachment Type="CA_FACE" AName="face"/>
          </AttachmentList>
          <Modifiers><Element/></Modifiers>
        </CharacterDefinition>"#,
    )
    .unwrap();
    let summary = scene_summary(&root, 10).unwrap();
    assert_eq!(summary.kind, SceneKind::CharacterDefinition);
    assert_eq!(summary.total_rows, 4);
    assert_eq!(
        summary.counts,
        [("attachments".to_owned(), 3), ("modifiers".to_owned(), 1)]
    );
    assert_eq!(summary.rows[0].label, "Model");
    assert_eq!(summary.rows[0].path, [0]);
    assert_eq!(summary.rows[0].refs[0].kind, SceneRefKind::Model);
    let body = &summary.rows[1];
    assert_eq!(body.path, [1, 0]);
    assert_eq!(body.detail, "CA_SKIN");
    assert!(
        body.refs
            .iter()
            .any(|r| r.kind == SceneRefKind::Material && r.value == "body_mat"),
        "bare material name still classifies: {:?}",
        body.refs
    );
    assert_eq!(summary.warnings, [r#"duplicate attachment AName "body""#]);

    let bare = crate::xml::parse_str("<CharacterDefinition/>").unwrap();
    assert_eq!(
        scene_summary(&bare, 10).unwrap().warnings,
        ["character definition has no <Model>"]
    );
    let empty = crate::xml::parse_str(r#"<Prefab Id="x"/>"#).unwrap();
    assert_eq!(
        scene_summary(&empty, 10).unwrap().warnings,
        ["prefab has no objects"]
    );
    assert!(scene_summary(&crate::xml::parse_str("<Nope/>").unwrap(), 10).is_none());
}

#[test]
fn valid_transform_shapes() {
    for ok in ["1", "1,2,3", "0 0 0 1", "-1.5,2e3,.5", " 1 , 2 "] {
        assert!(valid_transform(ok), "{ok}");
    }
    for bad in ["", "here", "1,2,3,4,5", "1,,x", "NaN", "inf", "1;2"] {
        assert!(!valid_transform(bad), "{bad}");
    }
}

#[test]
fn prefab_cdf_trivia_edited_save_and_scene_fields() {
    // Typed scene-field edit (object Pos) patches into the
    // original bytes; comments/mixed text/encoding survive.
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\r\n<Prefab Id='p1'>note<Objects><!-- hero --><Object Name=\"hero\" Pos=\"1,2,3\" Rotate=\"0,0,0,1\"><Brush File=\"x.cgf\"/></Object><Object Name=\"side\" Pos=\"4,5,6\"/></Objects><FutureSection x=\"1\"/></Prefab>\r\n";
    let mut prefab = Prefab::parse_str(source).unwrap();
    assert!(prefab.preserves_trivia());
    assert_eq!(prefab.serialize(), source, "unedited byte identity");
    prefab.sections[0].children[0].set_attr("Pos", "9,9,9");
    assert_eq!(
        prefab.serialize(),
        source.replace("Pos=\"1,2,3\"", "Pos=\"9,9,9\"")
    );
    // Deleting an object keeps its comment.
    let mut prefab = Prefab::parse_str(source).unwrap();
    prefab.sections[0].children.remove(0);
    let text = prefab.serialize();
    assert!(text.contains("<!-- hero -->"), "{text}");
    assert_eq!(Prefab::parse_str(&text), Some(prefab));

    // The GUI scene-field path edits the GenericXml DOM in
    // place (scene_row_mut); that save is trivia-backed too.
    let mut doc = crate::files::GenericXml::parse_str(source).unwrap();
    let summary = scene_summary(&doc.root, 10).unwrap();
    let row = scene_row_mut(&mut doc.root, &summary.rows[0].path).unwrap();
    row.set_attr("Pos", "7,7,7");
    assert_eq!(
        doc.serialize(),
        source.replace("Pos=\"1,2,3\"", "Pos=\"7,7,7\"")
    );

    let cdf_source = "<CharacterDefinition><!-- body --><Model File=\"hero.chr\" Material=\"hero\"/><AttachmentList><Attachment Type=\"CA_BONE\" AName=\"hat\" Binding=\"head\"/></AttachmentList></CharacterDefinition>\n";
    let mut cdf = CharacterDefinition::parse_str(cdf_source).unwrap();
    assert!(cdf.preserves_trivia());
    assert_eq!(cdf.serialize(), cdf_source);
    cdf.sections[1].children[0].set_attr("Binding", "neck");
    assert_eq!(
        cdf.serialize(),
        cdf_source.replace("Binding=\"head\"", "Binding=\"neck\"")
    );

    // Fallback shape: canonical + no trivia claim.
    let fallback = Prefab::parse_str("<!-- a -- b --><Prefab Id=\"x\"/>").unwrap();
    assert!(!fallback.preserves_trivia());
    assert_eq!(Prefab::parse_str(&fallback.serialize()), Some(fallback));
}
