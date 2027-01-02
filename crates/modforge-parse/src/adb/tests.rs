//! Tests for `adb` (split out of `adb.rs` for readability).

use super::*;

#[test]
fn known_shape_tables_stay_sorted_for_binary_search() {
    assert!(KNOWN_COLLIDER_MODES.is_sorted());
    assert!(KNOWN_PROCEDURALS.iter().map(|(kind, _)| *kind).is_sorted());
}

// Synthetic document covering every shape in the vanilla
// examples: groups, optional FragTags, multi-animation layers,
// empty-type procedurals, params/no-params, blend list with
// variants, unknown elements/attributes.
const SAMPLE: &str = r#"<?xml version="1.0" encoding="us-ascii"?>
<AnimDB FragDef="Animations/Mannequin/ADB/test_fragmentids.xml" TagDef="Animations/Mannequin/ADB/test_tags.xml" FutureAttr="kept">
	<FragmentList>
		<Door>
			<Fragment BlendOutDuration="0.2" GUID="1240edb0-1bc5-4cd8-9ba1-83b108d2ab3a" Tags="run+Scope_Looking" FragTags="doorTypeRight+left">
				<AnimLayer>
					<Blend ExitTime="0" StartTime="0" Duration="0.35" />
					<Animation name="door_open" />
					<Blend ExitTime="-1" StartTime="0" Duration="0.2" terminal="1" />
					<Animation name="door_loop" flags="Loop" />
				</AnimLayer>
				<ProcLayer>
					<Blend ExitTime="1.192093e-07" StartTime="0" Duration="0.3" />
					<Procedural type="ColliderMode">
						<ProceduralParams>
							<ColliderMode value="Interactive" />
						</ProceduralParams>
					</Procedural>
				</ProcLayer>
				<ProcLayer>
					<Blend ExitTime="0" StartTime="0" Duration="0" />
					<Procedural type="" />
				</ProcLayer>
				<FutureLayer answer="42"><Nested x="1" /></FutureLayer>
			</Fragment>
			<Fragment BlendOutDuration="0" GUID="00007ff8-2db3-1370-0000-000000000000" Tags="">
				<ProcLayer />
			</Fragment>
		</Door>
		<Idle>
			<Fragment BlendOutDuration="0.1" GUID="abc" Tags="Scope_LookPose">
				<AnimLayer><Blend ExitTime="0" StartTime="0" Duration="0" /></AnimLayer>
			</Fragment>
		</Idle>
	</FragmentList>
	<FragmentBlendList>
		<Blend from="Door" to="MotionMovement">
			<Variant from="l_basket" to="walk+l_basket" fromFrag="LeftOut">
				<Fragment BlendOutDuration="0.2" GUID="def" selectTime="0" startTime="-0.5900002" enterTime="0">
					<AnimLayer>
						<Blend ExitTime="-1" StartTime="0" Duration="0.4" terminal="1" />
					</AnimLayer>
				</Fragment>
			</Variant>
		</Blend>
	</FragmentBlendList>
	<FutureSection><Whatever /></FutureSection>
</AnimDB>
"#;

#[test]
fn parses_groups_fragments_layers_and_blends() {
    let db = AnimDb::parse_str(SAMPLE).unwrap();
    assert_eq!(
        db.frag_def.as_deref(),
        Some("Animations/Mannequin/ADB/test_fragmentids.xml")
    );
    assert_eq!(db.extra_attrs, [("FutureAttr".into(), "kept".into())]);
    let groups: Vec<&str> = db.groups().map(|g| g.id.as_str()).collect();
    assert_eq!(groups, ["Door", "Idle"]);
    assert_eq!(db.fragment_count(), 4);
    assert_eq!(
        db.animation_names().collect::<Vec<_>>(),
        ["door_open", "door_loop"]
    );

    let door = db.groups().next().unwrap();
    let fragment = door.fragments().next().unwrap();
    assert_eq!(
        fragment.guid.as_deref(),
        Some("1240edb0-1bc5-4cd8-9ba1-83b108d2ab3a")
    );
    assert_eq!(
        split_tags(fragment.tags.as_deref()),
        ["run", "Scope_Looking"]
    );
    assert_eq!(
        split_tags(fragment.frag_tags.as_deref()),
        ["doorTypeRight", "left"]
    );
    assert_eq!(
        parse_number(fragment.blend_out_duration.as_deref()),
        Some(0.2)
    );
    assert_eq!(fragment.layers.len(), 4);
    assert!(matches!(fragment.layers[3], Layer::Unknown(_)));

    let Layer::Proc(proc_layer) = &fragment.layers[1] else {
        panic!("expected proc layer");
    };
    let ProcEntry::Procedural(procedural) = &proc_layer.entries[1] else {
        panic!("expected procedural");
    };
    assert_eq!(procedural.kind, "ColliderMode");
    assert_eq!(
        procedural
            .params
            .iter()
            .find(|param| param.name == "ColliderMode")
            .and_then(|param| param.value.as_deref()),
        Some("Interactive")
    );

    let blend = db.blends().next().unwrap();
    assert_eq!(
        (blend.from.as_str(), blend.to.as_str()),
        ("Door", "MotionMovement")
    );
    let variant = &blend.variants[0];
    assert_eq!(variant.from_frag.as_deref(), Some("LeftOut"));
    assert_eq!(
        variant.fragments[0].start_time.as_deref(),
        Some("-0.5900002")
    );
}

#[test]
fn serialize_round_trips_semantically_and_keeps_raw_numbers() {
    let db = AnimDb::parse_str(SAMPLE).unwrap();
    let text = db.serialize();
    assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<AnimDB "));
    assert!(text.contains("ExitTime=\"1.192093e-07\""), "{text}");
    assert!(text.contains("startTime=\"-0.5900002\""), "{text}");
    assert!(text.contains("<FutureLayer answer=\"42\">"), "{text}");
    assert_eq!(AnimDb::parse_str(&text), Some(db));
}

#[test]
fn novel_shapes_reports_only_what_differs_from_examples() {
    let db = AnimDb::parse_str(SAMPLE).unwrap();
    assert_eq!(
        db.novel_shapes(),
        [
            "AnimDB attribute @FutureAttr",
            "unknown AnimDB section <FutureSection>",
            "unknown layer <FutureLayer>",
        ]
    );
    let novel = AnimDb::parse_str(
        r#"<AnimDB><FragmentList><Idle><Fragment><ProcLayer><Procedural type="Teleport"><ProceduralParams><Where value="x" /></ProceduralParams></Procedural></ProcLayer></Fragment></Idle></FragmentList></AnimDB>"#,
    )
    .unwrap();
    let shapes = novel.novel_shapes();
    for expected in [
        "AnimDB without FragDef",
        "AnimDB without TagDef",
        "group Fragment without Tags",
        "ProcLayer entry sequence",
        "procedural type \"Teleport\"",
    ] {
        assert!(
            shapes.iter().any(|s| s == expected),
            "{expected} in {shapes:?}"
        );
    }
}

#[test]
fn forgiving_inside_the_skeleton_strict_about_the_root() {
    // Missing everything optional still parses.
    let db = AnimDb::parse_str("<AnimDB><FragmentList><Idle><Fragment><AnimLayer /></Fragment></Idle></FragmentList></AnimDB>").unwrap();
    assert_eq!(db.fragment_count(), 1);
    assert_eq!(db.frag_def, None);
    // Wrong root / malformed XML do not.
    assert!(AnimDb::parse_str("<NotAnimDb />").is_none());
    assert!(AnimDb::parse_str("<AnimDB><FragmentList>").is_none());
    assert!(AnimDb::parse(b"not xml").is_none());
    assert!(AnimDb::parse(&[0xff, 0xfe, 0x3c, 0x00]).is_none());
}
#[test]
fn collect_loose_and_pak_adbs() {
    let dir = crate::util::temp_dir("adb");
    std::fs::create_dir_all(dir.join("Animations")).unwrap();
    std::fs::write(dir.join("Animations/loose.adb"), SAMPLE).unwrap();
    std::fs::write(dir.join("Animations/bad.adb"), b"not xml").unwrap();
    crate::pak::write_pak(
        &dir.join("Animations.pak"),
        &[
            (
                "Animations/Mannequin/ADB/packed.adb".to_owned(),
                SAMPLE.as_bytes().to_vec(),
            ),
            ("Animations/readme.txt".to_owned(), b"hi".to_vec()),
        ],
    )
    .unwrap();
    let (entries, skipped) = collect_adbs(&dir);
    assert_eq!(skipped, 1, "bad.adb");
    assert_eq!(entries.len(), 2);
    let packed = entries
        .iter()
        .find(|e| e.source == "Animations.pak")
        .unwrap();
    assert_eq!(packed.inner, "Animations/Mannequin/ADB/packed.adb");
    assert!(packed.loose.is_none());
    assert!(packed.db.fragment_count() > 0);
    // Raw re-read for unedited clone/save-as.
    assert_eq!(
        crate::pak::Collected::read_raw(packed).unwrap(),
        SAMPLE.as_bytes()
    );
    let loose = entries.iter().find(|e| e.loose.is_some()).unwrap();
    assert_eq!(loose.inner, "Animations/loose.adb");
    // Single file / single pak roots.
    let (one, skipped) = collect_adbs(&dir.join("Animations/loose.adb"));
    assert_eq!((one.len(), skipped), (1, 0));
    let (one, skipped) = collect_adbs(&dir.join("Animations.pak"));
    assert_eq!((one.len(), skipped), (1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_str_detailed_round_trip_and_errors() {
    let (db, warnings) = AnimDb::parse_str_detailed(SAMPLE).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let (back, _) = AnimDb::parse_str_detailed(&db.serialize()).unwrap();
    assert_eq!(db, back);

    let err = AnimDb::parse_str_detailed("<Material/>").unwrap_err();
    assert!(
        err.message.contains("expected root element <AnimDB>"),
        "{err}"
    );
    let err = AnimDb::parse_str_detailed("<AnimDB>\n<FragmentList>").unwrap_err();
    assert!(err.message.contains("unclosed"), "{err}");
    assert_eq!(err.line, 2, "{err}");

    // Trivia carries comments and root text: no warnings.
    let (_, warnings) = AnimDb::parse_str_detailed("<!-- c --><AnimDB>loose</AnimDB>").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    // Fallback shape keeps the stage-1 warnings.
    let (_, warnings) =
        AnimDb::parse_str_detailed("<!-- a -- b --><AnimDB>loose</AnimDB>").unwrap();
    assert!(
        warnings.iter().any(|w| w.contains("comment")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("directly inside <AnimDB>")),
        "{warnings:?}"
    );
}

#[test]
fn from_root_owned_matches_borrowed() {
    let doc = r#"<AnimDB FragDef="f" Extra="e"><FragmentList X="1"><GroupA G="g"><Fragment GUID="u" Tags="t"><AnimLayer><Animation name="a"/><Blend ExitTime="1"><Kid> text </Kid></Blend><Odd o="1"> hi </Odd></AnimLayer><ProcLayer><Procedural type="p"><ProceduralParams><Param value="v"/></ProceduralParams><Odd/></Procedural></ProcLayer><Mystery> m </Mystery></Fragment></GroupA></FragmentList><FragmentBlendList><Blend from="a" to="b"><Variant from="x"><Fragment GUID="v"/></Variant><Odd/></Blend></FragmentBlendList><SubADBs><SubADB File="s.adb"><FragmentID Name="f1"/><FragmentID Name="f2" Extra="e"/></SubADB></SubADBs><UnknownSection> u </UnknownSection></AnimDB>"#;
    let root = crate::xml::parse_str(doc).unwrap();
    let borrowed = AnimDb::from_root(&root).unwrap();
    let owned = AnimDb::from_root_owned(root).unwrap();
    assert_eq!(borrowed.serialize(), owned.serialize());
    // Parsed = trivia-carried: unedited serialize is the
    // original bytes; semantics match the canonical model.
    let parsed = AnimDb::parse_str(doc).unwrap();
    assert!(parsed.preserves_trivia());
    assert_eq!(parsed.serialize(), doc);
    assert_eq!(parsed, owned);
}

#[test]
fn fragment_count_in_root_matches_typed() {
    let doc = r"<AnimDB><FragmentList><G><Fragment/><Fragment/><Odd/></G><H><Fragment/></H></FragmentList><FragmentBlendList><Blend><Variant><Fragment/></Variant><Variant><Fragment/><Fragment/></Variant><Odd/></Blend><Odd/></FragmentBlendList><Unknown/></AnimDB>";
    let root = crate::xml::parse_str(doc).unwrap();
    assert_eq!(
        AnimDb::fragment_count_in_root(&root),
        AnimDb::from_root(&root).map(|db| db.fragment_count())
    );
    let wrong = crate::xml::parse_str("<Nope/>").unwrap();
    assert_eq!(AnimDb::fragment_count_in_root(&wrong), None);
}

#[test]
fn trivia_edited_save_preserves_comments_mixed_and_interleaved() {
    // Known attrs out of canonical order, interleaved
    // unknown in the blend list, mixed text, a dropped
    // ProceduralParams attribute, CRLF, foreign encoding.
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\r\n<AnimDB TagDef='t' FragDef=\"f\">note<FragmentList><Door><!-- door frag --><Fragment GUID=\"g1\" BlendOutDuration=\"0.2\"><ProcLayer><Procedural type=\"ColliderMode\"><ProceduralParams Dropped=\"gone\"><ColliderMode value=\"Interactive\"/></ProceduralParams></Procedural></ProcLayer></Fragment></Door></FragmentList><FragmentBlendList><Odd x=\"1\"/><Blend from=\"Door\" to=\"Idle\"><Variant from=\"\" to=\"\"><Fragment GUID=\"g2\"/></Variant></Blend></FragmentBlendList></AnimDB>\r\n";
    let mut db = AnimDb::parse_str(source).unwrap();
    assert!(db.preserves_trivia());
    assert_eq!(db.serialize(), source, "unedited byte identity");
    db.frag_def = Some("edited".to_owned());
    assert_eq!(
        db.serialize(),
        source.replace("FragDef=\"f\"", "FragDef=\"edited\"")
    );
    // Deleting the fragment keeps its comment in place;
    // the dropped wrapper attribute survives other edits.
    let mut db = AnimDb::parse_str(source).unwrap();
    if let AnimDbSection::FragmentList(list) = &mut db.sections[0] {
        list.groups[0].children.clear();
    }
    let text = db.serialize();
    assert!(text.contains("<!-- door frag -->"), "{text}");
    assert!(!text.contains("GUID=\"g1\""), "{text}");
    assert_eq!(AnimDb::parse_str(&text), Some(db));
}

#[test]
fn trivia_fallback_shapes_named() {
    let source = "<!-- a -- b --><AnimDB FragDef=\"f\"/>";
    let db = AnimDb::parse_str(source).unwrap();
    assert!(!db.preserves_trivia());
    assert!(!crate::xml::lossy_warnings(source.as_bytes()).is_empty());
    let text = db.serialize();
    assert!(
        text.starts_with("<?xml version=\"1.0\" encoding=\"us-ascii\"?>"),
        "{text}"
    );
    assert_eq!(AnimDb::parse_str(&text), Some(db));
}

#[test]
fn inherit_trivia_merge_shape() {
    // Merged model built from scratch, backing inherited
    // from vanilla: deleted group comment stays, moved
    // group carries its comment, inserted group canonical.
    let vanilla = AnimDb::parse_str(
        "<AnimDB>\n<FragmentList>\n<!-- about A -->\n<A><Fragment GUID=\"a\"/></A>\n<!-- about B -->\n<B><Fragment GUID=\"b\"/></B>\n<!-- about C -->\n<C><Fragment GUID=\"c\"/></C>\n</FragmentList>\n</AnimDB>\n",
    )
    .unwrap();
    let mut merged = vanilla.clone();
    if let AnimDbSection::FragmentList(list) = &mut merged.sections[0] {
        list.groups.retain(|group| group.id != "B");
        list.groups.reverse();
        list.groups.push(FragmentGroup {
            id: "New".to_owned(),
            ..Default::default()
        });
    }
    // Simulate merge construction: fresh model, inherited backing.
    let mut fresh = AnimDb {
        sections: merged.sections.clone(),
        ..Default::default()
    };
    assert!(!fresh.preserves_trivia());
    fresh.inherit_trivia(&vanilla);
    let text = fresh.serialize();
    assert!(
        text.contains("<!-- about B -->"),
        "deleted keeps comment: {text}"
    );
    assert!(!text.contains("<B>"), "{text}");
    let c_comment = text.find("about C").unwrap();
    let c_group = text.find("<C>").unwrap();
    let a_comment = text.find("about A").unwrap();
    assert!(
        c_comment < c_group && c_group < a_comment,
        "move carries: {text}"
    );
    assert!(text.contains("<New />"), "{text}");
    assert_eq!(AnimDb::parse_str(&text), Some(fresh));
}
