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
    assert_eq!(
        MaterialFile::parse_str(doc).unwrap().serialize(),
        owned.serialize()
    );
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
