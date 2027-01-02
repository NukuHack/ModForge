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

#[test]
fn blend_and_commands_trivia_edited_save() {
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\n<ParaGroup><!-- dims --><Dimensions><Param Name=\"speed\" Min=\"0\" Max=\"1\"/></Dimensions><ExampleList><Example AName=\"run\"/></ExampleList><FutureSection/></ParaGroup>\n";
    let mut blend = BlendSpace::parse_str(source).unwrap();
    assert!(blend.preserves_trivia());
    assert_eq!(blend.serialize(), source, "unedited byte identity");
    blend.sections[0].children[0].set_attr("Max", "2");
    assert_eq!(blend.serialize(), source.replace("Max=\"1\"", "Max=\"2\""));
    assert_eq!(BlendSpace::parse_str(&blend.serialize()), Some(blend));

    let comb = "<CombinedBlendSpace><BlendSpaces><BlendSpace AName=\"x\"/></BlendSpaces></CombinedBlendSpace>";
    let comb = BlendSpace::parse_str(comb).unwrap();
    assert!(comb.combined && comb.preserves_trivia());
    assert_eq!(comb.serialize(), comb.serialize());
    assert_eq!(BlendSpace::parse_str(&comb.serialize()), Some(comb));

    // Rooted commands.
    let source = "<Commands><!-- seq --><Wait seconds=\"1\"/><Console command=\"x\"/></Commands>\n";
    let mut commands = CommandList::parse_str(source).unwrap();
    assert!(!commands.rootless && commands.preserves_trivia());
    assert_eq!(commands.serialize(), source);
    commands.commands[0].set_attr("seconds", "5");
    assert_eq!(
        commands.serialize(),
        source.replace("seconds=\"1\"", "seconds=\"5\"")
    );

    // Rootless fragment keeps fragment form, comments and
    // text between commands survive edits and deletions.
    let fragment =
        "<Wait seconds=\"1\"/>\n<!-- pause -->\n<Console command=\"x\"/>\n<WaitSingleFrame/>\n";
    let mut commands = CommandList::parse_str(fragment).unwrap();
    assert!(commands.rootless && commands.preserves_trivia());
    assert_eq!(commands.serialize(), fragment, "fragment byte identity");
    commands.commands[0].set_attr("seconds", "3");
    commands.commands.push(XmlNode::new("WaitUntilReady"));
    let text = commands.serialize();
    assert_eq!(
        text,
        "<Wait seconds=\"3\"/>\n<!-- pause -->\n<Console command=\"x\"/>\n<WaitSingleFrame/>\n<WaitUntilReady />\n"
    );
    assert!(!text.contains("<Commands>"), "{text}");
    // Deleting the first command leaves the comment; the
    // result still verifies as the same fragment list.
    let mut commands = CommandList::parse_str(fragment).unwrap();
    commands.commands.remove(0);
    let text = commands.serialize();
    assert!(text.contains("<!-- pause -->"), "{text}");
    assert!(!text.contains("seconds"), "{text}");

    // Fallback shape.
    let fallback = CommandList::parse_str("<Commands><!-- a -- b --><Wait/></Commands>").unwrap();
    assert!(!fallback.preserves_trivia());
    assert_eq!(
        CommandList::parse_str(&fallback.serialize()),
        Some(fallback)
    );
}

#[test]
fn game_xml_trivia_patches_original() {
    // Stage 4: comments, mixed text, unknown child in
    // position and CRLF survive; only the edited attr
    // changes. Unedited is byte-identical.
    let source = "<?xml version=\"1.0\" encoding=\"us-ascii\"?>\r\n<!-- trees -->\r\n<BehaviorTrees>\r\n\t<BehaviorTree name=\"a\">text<Root id=\"1\" /></BehaviorTree>\r\n\t<UnknownSection keep=\"yes\" />\r\n\t<BehaviorTree name=\"b\"><Root id=\"2\" /></BehaviorTree>\r\n</BehaviorTrees>\r\n";
    let mut doc = GameXml::parse(source.as_bytes()).unwrap();
    assert!(doc.preserves_trivia());
    assert_eq!(doc.serialize_bytes(), source.as_bytes());
    assert_eq!(doc.entry_count(), 2);
    doc.root.children[0].set_attr("name", "a2");
    assert_eq!(doc.serialize(), source.replace("name=\"a\"", "name=\"a2\""));
    // Forgiving-loader-only shape: semantic model,
    // canonical serialize, no backing.
    let forgiving = "<BehaviorTrees><!-- a -- b --><BehaviorTree name=\"a\" /></BehaviorTrees>";
    let doc = GameXml::parse(forgiving.as_bytes()).unwrap();
    assert!(!doc.preserves_trivia());
    assert!(doc.serialize().contains("BehaviorTree"));
    assert!(GameXml::parse(b"<Nope />").is_none());
}

#[test]
fn skald_trivia_patches_original() {
    // Stage 4: extra child before <Skald>, a second
    // <Skald>, comments and entry order survive; only
    // the edited entry attr changes.
    let source = "<Database Name=\"quests\">\n<!-- graph -->\n<ExtraBefore />\n<Skald>\n<Quest name=\"q1\"><Nodes><Node id=\"1\" /></Nodes></Quest>\n<Dialog name=\"d1\" />\n</Skald>\n<Skald><Quest name=\"second\" /></Skald>\n</Database>\n";
    let mut db = SkaldDatabase::parse(source.as_bytes()).unwrap();
    assert!(db.preserves_trivia());
    assert_eq!(db.entries.len(), 2);
    assert_eq!(db.extra_children.len(), 2);
    assert_eq!(db.serialize_bytes(), source.as_bytes());
    db.entries[0].set_attr("name", "q1_edited");
    assert_eq!(
        db.serialize(),
        source.replace("name=\"q1\"", "name=\"q1_edited\"")
    );
    // Borrowed count agrees, wrong shapes decline.
    let root = crate::xml::parse_str(source).unwrap();
    assert_eq!(SkaldDatabase::entry_count_in_root(&root), Some(2));
    assert!(SkaldDatabase::parse(b"<Database />").is_none());
    assert!(SkaldDatabase::parse(b"<Nope />").is_none());
}

#[test]
fn anim_json_trivia_patches_original() {
    // Stage 5: key order, trailing commas, number
    // spelling, string escapes and unknown keys survive;
    // only the edited value changes.
    let source = "{\n  \"zeta\": 1.50,\n  \"entries\": [\n    {\"path\": \"a.dba\", \"weight\": 1e2, \"note\": \"caf\\u00e9\", \"custom\": true,},\n    {\"name\": \"b\", \"condition\": {\"inFolder\": {\"path\": \"x/\"},},},\n  ],\n  \"alpha\": [1, 2,],\n}\n";
    let mut doc = AnimJson::parse(source.as_bytes()).unwrap();
    assert!(doc.preserves_trivia());
    assert_eq!(doc.serialize_bytes(), source.as_bytes());
    doc.entries[0]["weight"] = serde_json::json!(2.5);
    let out = doc.serialize();
    assert_eq!(out, source.replace("\"weight\": 1e2", "\"weight\": 2.5"));
    // Add/remove entry and top-level key: trailing
    // commas stay consistent, order preserved.
    doc.entries.remove(1);
    doc.extra.retain(|(key, _)| key != "alpha");
    doc.extra
        .push(("omega".to_owned(), serde_json::json!({"n": 1})));
    let out = doc.serialize();
    let again = AnimJson::parse(out.as_bytes()).unwrap();
    assert_eq!(again, doc);
    assert!(
        out.find("\"zeta\"").unwrap() < out.find("\"entries\"").unwrap(),
        "{out}"
    );
    assert!(out.contains("1.50"), "number spelling kept: {out}");
    assert!(out.contains("caf\\u00e9"), "escape spelling kept: {out}");
    // Duplicate keys: model parses (last wins), no
    // backing, canonical serialize.
    let dup = AnimJson::parse(br#"{"entries": [], "entries": [{"name": "x"}]}"#).unwrap();
    assert!(!dup.preserves_trivia());
    assert_eq!(dup.entries.len(), 1);
    assert!(AnimJson::parse(b"{\"nope\": 1}").is_none());
    assert!(AnimJson::parse(b"not json").is_none());
}

#[test]
fn typed_summary_behavior_trees_rows_and_warnings() {
    let root = crate::xml::parse_str(
        r#"<BehaviorTrees Future="kept">
          <BehaviorTree name="guard" Custom="x"><Root><Node/></Root><Variables><Var name="a"/></Variables></BehaviorTree>
          <BehaviorTree name="guard"><Parameters><Param/></Parameters></BehaviorTree>
          <BehaviorTree><Root/></BehaviorTree>
          <Mystery/>
        </BehaviorTrees>"#,
    )
    .unwrap();
    let summary = typed_summary(&root, 10).unwrap();
    assert_eq!(summary.kind, TypedKind::BehaviorTrees);
    assert_eq!(summary.total_rows, 3);
    assert_eq!(summary.counts[0], ("trees".to_owned(), 3));
    assert_eq!(summary.rows[0].label, "guard");
    assert_eq!(summary.rows[0].path, [0]);
    assert!(summary.rows[0].fields.iter().any(|f| f.attr == "name"));
    assert!(!summary.rows[0].fields.iter().any(|f| f.attr == "Custom"));
    assert!(summary.warnings.iter().any(|w| w.contains("duplicate")));
    assert!(summary.warnings.iter().any(|w| w.contains("no <Root>")));
    assert!(summary.warnings.iter().any(|w| w.contains("no name/id")));
    let limited = typed_summary(&root, 1).unwrap();
    assert_eq!(limited.rows.len(), 1);
    assert_eq!(limited.total_rows, 3);
}

#[test]
fn typed_summary_level_objects_transforms_refs_and_ids() {
    let root = crate::xml::parse_str(
        r#"<Objects>
          <Entity Name="spawner" Id="e1" EntityClass="AnimalSpawner" Pos="1,2,3"/>
          <Entity Name="broken" Id="e1" Pos="here"/>
          <Object Name="rock" Type="Brush" Pos="0,0,0"><Brush File="Objects/rock.cgf" Material="Objects/rock.mtl"/></Object>
        </Objects>"#,
    )
    .unwrap();
    let summary = typed_summary(&root, 10).unwrap();
    assert_eq!(summary.kind, TypedKind::LevelObjects);
    assert_eq!(summary.total_rows, 3);
    assert_eq!(
        summary.counts,
        [("entities".to_owned(), 2), ("objects".to_owned(), 1)]
    );
    assert!(summary
        .warnings
        .iter()
        .any(|w| w.contains("duplicate object Id")));
    assert!(summary
        .warnings
        .iter()
        .any(|w| w.contains("not a numeric vector")));
    assert!(summary
        .warnings
        .iter()
        .any(|w| w.contains("no EntityClass")));
    let rock = &summary.rows[2];
    assert!(rock.refs.iter().any(|r| r.kind == SceneRefKind::Model));
    assert!(rock.fields.iter().any(|f| f.attr == "Pos" && f.numeric));
    // Edit through the row path; unknowns untouched.
    let mut edited = root;
    scene_row_mut(&mut edited, &rock.path)
        .unwrap()
        .set_attr("Pos", "4,5,6");
    assert_eq!(edited.children[2].attr("Pos"), Some("4,5,6"));
}

#[test]
fn typed_summary_database_sections_and_companions() {
    let root = crate::xml::parse_str(
        r#"<database name="items"><InventoryPresets version="1"><Preset id="a"/><Preset id="b"/></InventoryPresets><ItemClasses/><InventoryPresets/></database>"#,
    )
    .unwrap();
    let summary = typed_summary(&root, 10).unwrap();
    assert_eq!(summary.kind, TypedKind::DatabaseTable);
    assert_eq!(summary.title, "database items");
    assert_eq!(
        summary.counts,
        [("sections".to_owned(), 3), ("rows".to_owned(), 2)]
    );
    assert_eq!(summary.rows[0].detail, "2 row(s)");
    assert!(summary.rows[0].fields.iter().any(|f| f.attr == "version"));
    assert!(summary
        .warnings
        .iter()
        .any(|w| w.contains("duplicate database section")));
    assert!(summary.warnings.iter().any(|w| w.contains("is empty")));

    let root = crate::xml::parse_str(
        r#"<ControllerDef><FragmentDefs><Idle/><Idle/><Walk/></FragmentDefs><Tags><Tag name="t1" file="Animations/t.xml"/></Tags></ControllerDef>"#,
    )
    .unwrap();
    let summary = typed_summary(&root, 10).unwrap();
    assert_eq!(summary.kind, TypedKind::MannequinCompanion);
    assert_eq!(summary.total_rows, 4);
    assert_eq!(summary.rows[0].label, "Idle");
    assert_eq!(summary.rows[0].detail, "FragmentDefs");
    assert_eq!(summary.rows[3].path, [1, 0]);
    assert!(summary.warnings.iter().any(|w| w.contains("duplicate")));
    assert!(summary.rows[3]
        .refs
        .iter()
        .any(|r| r.value == "Animations/t.xml"));

    // Leaf-children root rows directly; unknown roots stay generic.
    let root = crate::xml::parse_str("<FragmentDefs><Idle/><Walk/></FragmentDefs>").unwrap();
    let summary = typed_summary(&root, 10).unwrap();
    assert_eq!(summary.total_rows, 2);
    assert_eq!(summary.rows[1].label, "Walk");
    assert!(typed_summary(&crate::xml::parse_str("<Database/>").unwrap(), 10).is_none());
    assert!(typed_summary(&crate::xml::parse_str("<Prefab/>").unwrap(), 10).is_none());
}

#[test]
fn skald_graph_nodes_edges_and_no_fabrication() {
    let root = crate::xml::parse_str(
        r#"<Database><Skald>
          <Quest name="q1">
            <Nodes>
              <Node id="start" next="mid"/>
              <Node id="mid"><Node id="inner" next="end"/></Node>
              <Node id="end"/>
              <Node id="end"/>
              <Node next="nowhere"/>
            </Nodes>
            <EdgeVertices><Edge from="start" to="end"/></EdgeVertices>
            <Text><Line id="not-a-node"/></Text>
          </Quest>
          <Dialog name="d1"><Dialogue><Line id="start" next="q1"/></Dialogue></Dialog>
        </Skald></Database>"#,
    )
    .unwrap();
    let graph = skald_graph(&root, 100).unwrap();
    // Entry + 4 identified Nodes (dup kept as a node) + dialog entry/line.
    assert_eq!(graph.total_nodes, 8);
    assert_eq!(graph.nodes[0].label, "q1");
    assert_eq!(graph.nodes[0].layer, 0);
    assert_eq!(graph.nodes[1].label, "start");
    assert_eq!(graph.nodes[1].path, [0, 0, 0, 0]);
    assert!(graph
        .warnings
        .iter()
        .any(|w| w.contains("duplicate node identity")));
    let edges: Vec<_> = graph
        .edges
        .iter()
        .map(|e| {
            (
                graph.nodes[e.from].label.as_str(),
                graph.nodes[e.to].label.as_str(),
                e.via.as_str(),
            )
        })
        .collect();
    assert!(edges.contains(&("start", "mid", "next")), "{edges:?}");
    assert!(edges.contains(&("inner", "end", "next")), "{edges:?}");
    assert!(edges.contains(&("start", "end", "to")), "{edges:?}");
    // Cross-entry reference (dialog line -> q1) and dangling
    // next="nowhere" fabricate nothing; Text ids are not nodes.
    assert!(!edges
        .iter()
        .any(|(from, to, _)| *from == "start" && *to == "q1"));
    assert!(!graph.nodes.iter().any(|n| n.label == "not-a-node"));
    // Cap bounds nodes; total still covers the document.
    let capped = skald_graph(&root, 2).unwrap();
    assert_eq!(capped.nodes.len(), 2);
    assert_eq!(capped.total_nodes, 8);
    assert!(skald_graph(&crate::xml::parse_str("<database/>").unwrap(), 10).is_none());
    assert!(skald_graph(&crate::xml::parse_str("<Database/>").unwrap(), 10).is_none());
}

/// The round-trip contract every `serialize()` in this
/// module is kept for, in one place: parse → serialize →
/// parse is the identity model, unedited trivia-backed
/// saves are byte-identical, and forgiving-loader-only
/// shapes (no trivia backing) still round-trip through
/// the canonical serializer. Deleting the per-format
/// serializers for a generic XML writer would break the
/// fallback and rootless-fragment arms of this test.
#[test]
fn every_format_parse_serialize_parse_identity() {
    macro_rules! identity {
        ($ty:ty, $source:expr) => {{
            let doc = <$ty>::parse($source.as_bytes()).unwrap();
            assert_eq!(doc.serialize_bytes(), $source.as_bytes(), "byte identity");
            assert_eq!(<$ty>::parse(doc.serialize().as_bytes()), Some(doc));
        }};
        (fallback $ty:ty, $source:expr) => {{
            let doc = <$ty>::parse($source.as_bytes()).unwrap();
            assert!(!doc.preserves_trivia());
            assert_eq!(<$ty>::parse(doc.serialize().as_bytes()), Some(doc));
        }};
    }
    identity!(
        BlendSpace,
        "<ParaGroup><!-- d --><Dimensions><Param Name=\"s\" Max=\"1\"/></Dimensions></ParaGroup>\n"
    );
    identity!(
        BlendSpace,
        "<CombinedBlendSpace><BlendSpaces><BlendSpace AName=\"x\"/></BlendSpaces></CombinedBlendSpace>"
    );
    identity!(
        Prefab,
        "<Prefab Id=\"p\"><!-- o --><Objects><Object Name=\"a\"/></Objects></Prefab>\n"
    );
    identity!(
        CharacterDefinition,
        "<CharacterDefinition><Model File=\"h.chr\"/></CharacterDefinition>\n"
    );
    identity!(
        CommandList,
        "<Commands><!-- c --><Wait seconds=\"1\"/></Commands>\n"
    );
    identity!(
        CommandList,
        "<Wait seconds=\"1\"/>\n<!-- p -->\n<Console command=\"x\"/>\n"
    );
    identity!(
        GameXml,
        "<BehaviorTrees><!-- t --><BehaviorTree name=\"a\"><Root id=\"1\"/></BehaviorTree></BehaviorTrees>\n"
    );
    identity!(
        SkaldDatabase,
        "<Database Name=\"q\"><!-- g --><Skald><Quest name=\"q1\"/></Skald></Database>\n"
    );
    identity!(
        AnimJson,
        "{\n  \"entries\": [{\"path\": \"a.dba\", \"weight\": 1e2,},],\n}\n"
    );
    // Forgiving-loader-only shapes: canonical fallback.
    identity!(fallback Prefab, "<!-- a -- b --><Prefab Id=\"x\"/>");
    identity!(fallback BlendSpace, "<!-- a -- b --><ParaGroup/>");
    identity!(fallback CharacterDefinition, "<!-- a -- b --><CharacterDefinition/>");
    identity!(fallback CommandList, "<Commands><!-- a -- b --><Wait/></Commands>");
    identity!(
        fallback GameXml,
        "<BehaviorTrees><!-- a -- b --><BehaviorTree name=\"a\"/></BehaviorTrees>"
    );
    identity!(
        fallback SkaldDatabase,
        "<!-- a -- b --><Database><Skald><Quest name=\"q\"/></Skald></Database>"
    );
    identity!(fallback AnimJson, "{\"entries\": [], \"entries\": [{\"name\": \"x\"}]}");
}
