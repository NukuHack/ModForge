//! Tests for `material` (split out of `material.rs` for readability).

use super::*;

#[test]
fn known_shape_tables_stay_sorted_for_binary_search() {
    for table in [
        KNOWN_MATERIAL_ATTRS,
        KNOWN_SHADERS,
        KNOWN_TEXTURE_ATTRS,
        KNOWN_TEXTURE_MAPS,
        KNOWN_PUBLIC_PARAMS,
        KNOWN_TEXMOD_ATTRS,
        KNOWN_VERTEX_DEFORM_ATTRS,
    ] {
        assert!(table.is_sorted(), "{table:?}");
    }
}

const SAMPLE: &str = r#"<?xml version="1.0" encoding="us-ascii"?>
<Material MtlFlags="524288" Shader="Illum" GenMask="1" StringGenMask="%ALLOW_POM" SurfaceType="mat_fabric" MatTemplate="" Diffuse="0,0,0" Specular="0,0,0" Shininess="10" Opacity="1">
	<Textures>
		<Texture Map="Diffuse" File="textures/defaults/black.dds">
			<TexMod TexMod_TexGenType="0" TileU="2" TileV="2" />
		</Texture>
		<Texture Map="Bumpmap" File="textures/defaults/black_ddna.tif" />
	</Textures>
	<PublicParams FresnelPower="4" IndirectColor="0.25,0.25,0.25" />
</Material>
"#;

const MULTI: &str = r#"<Material MtlFlags="524544" vertModifType="0">
  <SubMaterials>
<Material Name="id_01" Shader="Illum" Diffuse="1,1,1">
  <Textures><Texture Map="Diffuse" File="textures/defaults/white_diff.tif" /></Textures>
  <PublicParams SSSIndex="0" />
</Material>
  </SubMaterials>
  <PublicParams EmittanceMapGamma="1" />
</Material>
"#;

#[test]
fn parses_and_round_trips() {
    let file = MaterialFile::parse_str(SAMPLE).unwrap();
    assert!(file.has_declaration);
    assert_eq!(file.root.shader(), Some("Illum"));
    assert_eq!(file.root.surface_type(), Some("mat_fabric"));
    assert_eq!(file.material_count(), 1);
    assert_eq!(
        file.texture_files().collect::<Vec<_>>(),
        [
            "textures/defaults/black.dds",
            "textures/defaults/black_ddna.tif"
        ]
    );
    assert_eq!(
        file.root.children.iter().find_map(|child| match child {
            MaterialChild::PublicParams(attrs) => Some(attrs.len()),
            _ => None,
        }),
        Some(2)
    );
    assert!(file.novel_shapes().is_empty(), "{:?}", file.novel_shapes());
    assert_eq!(MaterialFile::parse_str(&file.serialize()), Some(file));

    let multi = MaterialFile::parse_str(MULTI).unwrap();
    assert!(!multi.has_declaration);
    assert_eq!(multi.material_count(), 2);
    assert_eq!(
        multi.materials().nth(1).and_then(Material::name),
        Some("id_01")
    );
    assert_eq!(MaterialFile::parse_str(&multi.serialize()), Some(multi));
}

#[test]
fn editing_attrs_in_place() {
    let mut file = MaterialFile::parse_str(SAMPLE).unwrap();
    file.root.set_attr("Diffuse", "1,0,0");
    file.root.set_attr("AlphaTest", "0.5");
    let texture = file.root.textures().next().unwrap().clone();
    assert_eq!(texture.map(), Some("Diffuse"));
    let text = file.serialize();
    assert!(text.contains("Diffuse=\"1,0,0\""), "{text}");
    assert!(text.contains("AlphaTest=\"0.5\""), "{text}");
}

#[test]
fn novel_shapes_and_rejection() {
    let novel = MaterialFile::parse_str(
        r#"<Material Shader="FutureShader" FutureAttr="1"><Textures><Texture Map="FutureMap" File="x.tif" /></Textures><PublicParams FutureParam="1" /><FutureChild /></Material>"#,
    )
    .unwrap();
    assert_eq!(
        novel.novel_shapes(),
        [
            "Material attribute @FutureAttr",
            "PublicParams attribute @FutureParam",
            "Shader \"FutureShader\"",
            "Texture Map \"FutureMap\"",
            "unknown element <FutureChild> in Material",
        ]
    );
    assert!(MaterialFile::parse_str("<NotMaterial />").is_none());
    assert!(MaterialFile::parse_str("<Material>").is_none());
    assert!(MaterialFile::parse(b"not xml").is_none());
}

#[test]
fn parse_str_detailed_round_trip_and_errors() {
    let text = r#"<?xml version="1.0" encoding="us-ascii"?>
<Material Name="m" Shader="Illum" CustomAttr="keep">
  <Textures><Texture Map="Diffuse" File="a.dds"/></Textures>
  <UnknownThing foo="bar"/>
</Material>
"#;
    let (file, warnings) = MaterialFile::parse_str_detailed(text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let (back, _) = MaterialFile::parse_str_detailed(&file.serialize()).unwrap();
    assert_eq!(file, back);
    assert!(file.serialize().contains("CustomAttr=\"keep\""));
    assert!(file.serialize().contains("UnknownThing"));

    let err = MaterialFile::parse_str_detailed("<AnimDB/>").unwrap_err();
    assert!(
        err.message.contains("expected root element <Material>"),
        "{err}"
    );
    let err = MaterialFile::parse_str_detailed("<Material>\n<Textures>").unwrap_err();
    assert!(err.message.contains("unclosed"), "{err}");
}

#[test]
fn from_root_owned_matches_borrowed() {
    let doc = r#"<Material Name="m"><Textures><Texture Map="Diffuse"><TexMod A="1"><Kid> t </Kid></TexMod><Odd/></Texture><OddTex/></Textures><SubMaterials><Material Name="sub"/><MaterialRef Name="r"/><MaterialRef Name="x"><Kid/></MaterialRef></SubMaterials><FeatureSlots A="1"/><PublicParams B="2"><Kid/></PublicParams><Decals><Decal D="1"/><Decal D="2"><Kid/></Decal></Decals><VertexDeform V="1"><Kid> v </Kid></VertexDeform><Mystery> m </Mystery></Material>"#;
    let root = crate::xml::parse_str(doc).unwrap();
    let borrowed = MaterialFile::from_root(&root, false).unwrap();
    let owned = MaterialFile::from_root_owned(root, false).unwrap();
    assert_eq!(borrowed.serialize(), owned.serialize());
    // A parsed file carries trivia: unedited serialize is
    // the original bytes, not the canonical layout a
    // root-built model writes. Semantics agree.
    let parsed = MaterialFile::parse_str(doc).unwrap();
    assert!(parsed.preserves_trivia());
    assert_eq!(parsed.serialize(), doc);
    assert_eq!(parsed, owned);
}

#[test]
fn material_count_in_root_matches_typed() {
    let doc = r#"<Material><SubMaterials><Material Name="a"/><MaterialRef Name="r"/><Material Name="b"><SubMaterials><Material Name="nested"/></SubMaterials></Material></SubMaterials><SubMaterials><Material Name="c"/></SubMaterials></Material>"#;
    let root = crate::xml::parse_str(doc).unwrap();
    assert_eq!(
        MaterialFile::material_count_in_root(&root),
        MaterialFile::from_root(&root, false).map(|f| f.material_count())
    );
    let wrong = crate::xml::parse_str("<Nope/>").unwrap();
    assert_eq!(MaterialFile::material_count_in_root(&wrong), None);
}

#[test]
fn trivia_edited_save_preserves_comments_mixed_and_interleaved() {
    // Interleaved unknown inside Textures (typed model
    // reorders it after the textures), mixed text, a
    // comment, CRLF and a non-us-ascii declaration.
    let source = "<?xml version=\"1.0\" encoding=\"windows-1250\"?>\r\n<!-- mat -->\r\n<Material Shader='Illum' Diffuse=\"0,0,0\">note<Textures><Texture Map=\"Diffuse\" File=\"a.tif\"/><!-- between --><Odd x=\"1\"/>mid<Texture Map=\"Bumpmap\" File=\"b.tif\"/></Textures><PublicParams FresnelPower=\"4\"/></Material>\r\n";
    let mut file = MaterialFile::parse_str(source).unwrap();
    assert!(file.preserves_trivia());
    assert_eq!(file.serialize(), source, "unedited byte identity");
    assert_eq!(file.serialize_bytes(), source.as_bytes());
    file.root.set_attr("Diffuse", "1,0,0");
    let expected = source.replace("Diffuse=\"0,0,0\"", "Diffuse=\"1,0,0\"");
    assert_eq!(file.serialize(), expected);
    // Deleting a texture keeps its attached comment.
    let mut file = MaterialFile::parse_str(source).unwrap();
    if let MaterialChild::Textures(textures) = &mut file.root.children[0] {
        textures.textures.remove(1);
    }
    let text = file.serialize();
    assert!(text.contains("<!-- between -->"), "{text}");
    assert!(!text.contains("Bumpmap"), "{text}");
    assert!(text.contains("<Odd x=\"1\"/>"), "{text}");
    assert_eq!(MaterialFile::parse_str(&text), Some(file));
}

#[test]
fn trivia_utf16_and_bom_round_trip() {
    let text = "<Material Shader=\"Illum\"><!-- c --><Textures/></Material>";
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut file = MaterialFile::parse(&bytes).unwrap();
    assert!(file.preserves_trivia());
    assert_eq!(file.serialize_bytes(), bytes);
    file.root.set_attr("Shader", "Glass");
    let edited = file.serialize_bytes();
    assert!(edited.starts_with(&[0xFF, 0xFE]));
    assert_eq!(MaterialFile::parse(&edited), Some(file));
}

#[test]
fn trivia_fallback_shapes_named() {
    // Invalid `--` in a comment: forgiving loader accepts,
    // trivia refuses -> canonical serializer + warnings.
    let source = "<!-- a -- b --><Material Shader=\"Illum\"/>";
    let file = MaterialFile::parse_str(source).unwrap();
    assert!(!file.preserves_trivia());
    assert!(!crate::xml::lossy_warnings(source.as_bytes()).is_empty());
    let text = file.serialize();
    assert!(!text.contains("a -- b"), "{text}");
    assert_eq!(MaterialFile::parse_str(&text), Some(file));
    let (_, warnings) = MaterialFile::parse_str_detailed(source).unwrap();
    assert!(!warnings.is_empty(), "stage-1 warnings unchanged");
    // A trivia-carried file reports no lossy warnings.
    let (_, warnings) =
        MaterialFile::parse_str_detailed("<!-- ok --><Material Shader=\"Illum\"/>").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn collected_lossy_empty_when_trivia_carries() {
    let dir = crate::util::temp_dir("mtl-trivia-collect");
    std::fs::write(
        dir.join("a.mtl"),
        "<!-- c -->\r\n<Material Shader=\"Illum\"/>\r\n",
    )
    .unwrap();
    std::fs::write(dir.join("b.mtl"), "<!-- a -- b --><Material/>").unwrap();
    let (collected, skipped) = collect_materials(&dir);
    assert_eq!(skipped, 0);
    assert_eq!(collected.len(), 2);
    let a = collected
        .iter()
        .find(|c| c.inner.ends_with("a.mtl"))
        .unwrap();
    assert!(a.file.preserves_trivia());
    assert!(a.lossy.is_empty(), "{:?}", a.lossy);
    let b = collected
        .iter()
        .find(|c| c.inner.ends_with("b.mtl"))
        .unwrap();
    assert!(!b.file.preserves_trivia());
    assert!(!b.lossy.is_empty(), "fallback keeps stage-1 warnings");
    let _ = std::fs::remove_dir_all(&dir);
}
