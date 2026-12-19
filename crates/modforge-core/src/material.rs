//! Materials (`.mtl`): CryEngine material definitions.
//!
//! ```xml
//! <Material MtlFlags="524288" Shader="Illum" GenMask="1"
//!           StringGenMask="%ALLOW_POM" SurfaceType="mat_fabric"
//!           MatTemplate="" Diffuse="0,0,0" Specular="0,0,0"
//!           Shininess="10" Opacity="1">
//!   <Textures>
//!     <Texture Map="Diffuse" File="textures/defaults/black.dds">
//!       <TexMod TexMod_TexGenType="0" TileU="1" TileV="1" />
//!     </Texture>
//!   </Textures>
//!   <PublicParams FresnelPower="4" IndirectColor="0.25,0.25,0.25" />
//! </Material>
//! ```
//!
//! A multi-material instead carries `<SubMaterials>` with nested
//! `<Material Name="…">` children. The model keeps attribute lists
//! verbatim and in file order (the editor edits them in place),
//! preserves unknown elements, and round-trips semantically:
//! `MaterialFile::parse_str(&file.serialize()) == Some(file)`.
//! [`MaterialFile::novel_shapes`] reports anything outside the
//! shapes seen in the vanilla `Materials/` examples this parser
//! was built from, for the accepted-but-unused audit.

use crate::xml::XmlNode;

/// One parsed `.mtl` document.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialFile {
    /// Whether the file carried an `<?xml …?>` declaration
    /// (most vanilla files do, a few do not).
    pub has_declaration: bool,
    pub root: Material,
}

/// One `<Material>` (root or sub-material).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Material {
    /// Attributes verbatim, in file order.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<MaterialChild>,
}

/// A child element of a [`Material`].
#[derive(Debug, Clone, PartialEq)]
pub enum MaterialChild {
    Textures(Textures),
    SubMaterials(SubMaterials),
    /// `<PublicParams … />`: shader parameters as attributes.
    PublicParams(Vec<(String, String)>),
    /// `<VertexDeform …>` (may carry `<WaveX>`/`<WaveY>` children).
    VertexDeform {
        attrs: Vec<(String, String)>,
        children: Vec<XmlNode>,
    },
    /// `<FeatureSlots Slot00="…" … />`: named feature slots.
    FeatureSlots(Vec<(String, String)>),
    /// `<Decals><Decal Offset Rotation Scale TextureId /></Decals>`.
    Decals(Decals),
    /// `<MaterialPropagationFlags flags="…" />`.
    MaterialPropagationFlags(Vec<(String, String)>),
    Unknown(XmlNode),
}

/// `<Textures>` wrapper.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Textures {
    pub extra_attrs: Vec<(String, String)>,
    pub textures: Vec<Texture>,
    pub extra_children: Vec<XmlNode>,
}

/// One `<Texture Map="…" File="…">`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Texture {
    pub attrs: Vec<(String, String)>,
    pub tex_mod: Option<TexMod>,
    pub extra_children: Vec<XmlNode>,
}

/// `<TexMod … />` texture-coordinate modifier.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TexMod {
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

/// `<Decals>` wrapper.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decals {
    pub extra_attrs: Vec<(String, String)>,
    /// `<Decal>` attribute sets, verbatim.
    pub decals: Vec<Vec<(String, String)>>,
    pub extra_children: Vec<XmlNode>,
}

/// `<SubMaterials>` wrapper of a multi-material. Entries keep
/// file order: `<MaterialRef>` slots delegate to another `.mtl`
/// and interleave with inline `<Material>` entries.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubMaterials {
    pub extra_attrs: Vec<(String, String)>,
    pub entries: Vec<SubEntry>,
}

/// One `<SubMaterials>` entry.
#[derive(Debug, Clone, PartialEq)]
pub enum SubEntry {
    Material(Material),
    /// `<MaterialRef Name="objects/…/overlay" />`.
    Ref(Vec<(String, String)>),
    Unknown(XmlNode),
}

impl SubMaterials {
    pub fn materials(&self) -> impl Iterator<Item = &Material> {
        self.entries.iter().filter_map(|entry| match entry {
            SubEntry::Material(material) => Some(material),
            _ => None,
        })
    }
    pub fn materials_mut(&mut self) -> impl Iterator<Item = &mut Material> {
        self.entries.iter_mut().filter_map(|entry| match entry {
            SubEntry::Material(material) => Some(material),
            _ => None,
        })
    }
    /// Referenced material paths from `<MaterialRef>` slots.
    #[must_use]
    pub fn refs(&self) -> Vec<&str> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                SubEntry::Ref(attrs) => attr_in(attrs, "Name"),
                _ => None,
            })
            .collect()
    }
}

fn attr_in<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn set_attr_in(attrs: &mut Vec<(String, String)>, name: &str, value: String) {
    crate::xml::set_attr_in(attrs, name, value);
}

/// Unknown subtrees keep structure/attrs/text; whitespace-only
/// text is indentation, dropping it makes round-trip an identity.
fn clean_node(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: node.tag.clone(),
        attrs: node.attrs.clone(),
        children: node.children.iter().map(clean_node).collect(),
        text: node.text.trim().to_owned(),
    }
}

impl MaterialFile {
    /// Parse `.mtl` bytes. `None` when malformed or root is not
    /// `<Material>`.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        Self::parse_str(&text)
    }

    /// Parse `.mtl` text; see [`Self::parse`].
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let has_declaration = text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with("<?xml");
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration)
    }

    /// Build from an already-parsed XML root.
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "Material" {
            return None;
        }
        Some(MaterialFile {
            has_declaration,
            root: material_from_node(root),
        })
    }

    /// Root + sub-materials, root first.
    #[must_use]
    pub fn materials(&self) -> Vec<&Material> {
        let mut out = vec![&self.root];
        for child in &self.root.children {
            if let MaterialChild::SubMaterials(sub) = child {
                out.extend(sub.materials());
            }
        }
        out
    }

    /// The `index`-th material (0 = root) across every
    /// `<SubMaterials>` block, matching [`Self::materials`].
    pub fn material_mut(&mut self, index: usize) -> Option<&mut Material> {
        if index == 0 {
            return Some(&mut self.root);
        }
        let mut remaining = index;
        for child in &mut self.root.children {
            if let MaterialChild::SubMaterials(sub) = child {
                let count = sub.materials().count();
                if remaining <= count {
                    return sub.materials_mut().nth(remaining - 1);
                }
                remaining -= count;
            }
        }
        None
    }

    /// Material count including sub-materials.
    #[must_use]
    pub fn material_count(&self) -> usize {
        self.materials().len()
    }

    /// Every texture file referenced, in file order.
    #[must_use]
    pub fn texture_files(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for material in self.materials() {
            for texture in material.textures() {
                if let Some(file) = texture.file()
                    && !file.is_empty()
                {
                    out.push(file);
                }
            }
        }
        out
    }

    /// The document as an XML tree.
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        material_to_node(&self.root)
    }

    /// Serialize in the vanilla layout (tab indentation,
    /// self-closing leaves, declaration iff the source had one).
    #[must_use]
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        if self.has_declaration {
            out.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
        }
        render_node(&self.to_xml_node(), 0, &mut out);
        out.push('\n');
        out
    }
}

impl Material {
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        attr_in(&self.attrs, name)
    }
    pub fn set_attr(&mut self, name: &str, value: impl Into<String>) {
        set_attr_in(&mut self.attrs, name, value.into());
    }
    /// `Name` attribute (sub-materials; roots are named by file).
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.attr("Name")
    }
    #[must_use]
    pub fn shader(&self) -> Option<&str> {
        self.attr("Shader")
    }
    #[must_use]
    pub fn surface_type(&self) -> Option<&str> {
        self.attr("SurfaceType")
    }
    /// Textures across every `<Textures>` child.
    pub fn textures(&self) -> impl Iterator<Item = &Texture> {
        self.children.iter().flat_map(|child| match child {
            MaterialChild::Textures(textures) => textures.textures.iter(),
            _ => [].iter(),
        })
    }
    /// `<PublicParams>` attributes, if present.
    #[must_use]
    pub fn public_params(&self) -> Option<&[(String, String)]> {
        self.children.iter().find_map(|child| match child {
            MaterialChild::PublicParams(attrs) => Some(attrs.as_slice()),
            _ => None,
        })
    }
    pub fn public_params_mut(&mut self) -> Option<&mut Vec<(String, String)>> {
        self.children.iter_mut().find_map(|child| match child {
            MaterialChild::PublicParams(attrs) => Some(attrs),
            _ => None,
        })
    }
}

impl Texture {
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        attr_in(&self.attrs, name)
    }
    pub fn set_attr(&mut self, name: &str, value: impl Into<String>) {
        set_attr_in(&mut self.attrs, name, value.into());
    }
    /// `Map` attribute (`Diffuse`, `Bumpmap`, …).
    #[must_use]
    pub fn map(&self) -> Option<&str> {
        self.attr("Map")
    }
    /// `File` attribute (texture path, usually `.tif`).
    #[must_use]
    pub fn file(&self) -> Option<&str> {
        self.attr("File")
    }
}

fn material_from_node(node: &XmlNode) -> Material {
    Material {
        attrs: node.attrs.clone(),
        children: node.children.iter().map(child_from_node).collect(),
    }
}

fn child_from_node(node: &XmlNode) -> MaterialChild {
    match node.tag.as_str() {
        "Textures" => {
            let mut textures = Vec::new();
            let mut extra_children = Vec::new();
            for child in &node.children {
                if child.tag == "Texture" {
                    textures.push(texture_from_node(child));
                } else {
                    extra_children.push(clean_node(child));
                }
            }
            MaterialChild::Textures(Textures {
                extra_attrs: node.attrs.clone(),
                textures,
                extra_children,
            })
        }
        "SubMaterials" => MaterialChild::SubMaterials(SubMaterials {
            extra_attrs: node.attrs.clone(),
            entries: node
                .children
                .iter()
                .map(|child| match child.tag.as_str() {
                    "Material" => SubEntry::Material(material_from_node(child)),
                    "MaterialRef" if child.children.is_empty() => {
                        SubEntry::Ref(child.attrs.clone())
                    }
                    _ => SubEntry::Unknown(clean_node(child)),
                })
                .collect(),
        }),
        "FeatureSlots" if node.children.is_empty() => {
            MaterialChild::FeatureSlots(node.attrs.clone())
        }
        "MaterialPropagationFlags" if node.children.is_empty() => {
            MaterialChild::MaterialPropagationFlags(node.attrs.clone())
        }
        "Decals" => {
            let mut decals = Vec::new();
            let mut extra_children = Vec::new();
            for child in &node.children {
                if child.tag == "Decal" && child.children.is_empty() {
                    decals.push(child.attrs.clone());
                } else {
                    extra_children.push(clean_node(child));
                }
            }
            MaterialChild::Decals(Decals {
                extra_attrs: node.attrs.clone(),
                decals,
                extra_children,
            })
        }
        "PublicParams" if node.children.is_empty() => {
            MaterialChild::PublicParams(node.attrs.clone())
        }
        "VertexDeform" => MaterialChild::VertexDeform {
            attrs: node.attrs.clone(),
            children: node.children.iter().map(clean_node).collect(),
        },
        _ => MaterialChild::Unknown(clean_node(node)),
    }
}

fn texture_from_node(node: &XmlNode) -> Texture {
    let mut tex_mod = None;
    let mut extra_children = Vec::new();
    for child in &node.children {
        if child.tag == "TexMod" && tex_mod.is_none() {
            tex_mod = Some(TexMod {
                attrs: child.attrs.clone(),
                children: child.children.iter().map(clean_node).collect(),
            });
        } else {
            extra_children.push(clean_node(child));
        }
    }
    Texture {
        attrs: node.attrs.clone(),
        tex_mod,
        extra_children,
    }
}

fn node_with(tag: &str, attrs: &[(String, String)], children: Vec<XmlNode>) -> XmlNode {
    let mut node = XmlNode::new(tag);
    node.attrs = attrs.to_vec();
    node.children = children;
    node
}

fn material_to_node(material: &Material) -> XmlNode {
    node_with(
        "Material",
        &material.attrs,
        material.children.iter().map(child_to_node).collect(),
    )
}

fn child_to_node(child: &MaterialChild) -> XmlNode {
    match child {
        MaterialChild::Textures(textures) => {
            let mut children: Vec<XmlNode> =
                textures.textures.iter().map(texture_to_node).collect();
            children.extend(textures.extra_children.iter().cloned());
            node_with("Textures", &textures.extra_attrs, children)
        }
        MaterialChild::SubMaterials(sub) => node_with(
            "SubMaterials",
            &sub.extra_attrs,
            sub.entries
                .iter()
                .map(|entry| match entry {
                    SubEntry::Material(material) => material_to_node(material),
                    SubEntry::Ref(attrs) => node_with("MaterialRef", attrs, Vec::new()),
                    SubEntry::Unknown(node) => node.clone(),
                })
                .collect(),
        ),
        MaterialChild::FeatureSlots(attrs) => node_with("FeatureSlots", attrs, Vec::new()),
        MaterialChild::MaterialPropagationFlags(attrs) => {
            node_with("MaterialPropagationFlags", attrs, Vec::new())
        }
        MaterialChild::Decals(decals) => {
            let mut children: Vec<XmlNode> = decals
                .decals
                .iter()
                .map(|attrs| node_with("Decal", attrs, Vec::new()))
                .collect();
            children.extend(decals.extra_children.iter().cloned());
            node_with("Decals", &decals.extra_attrs, children)
        }
        MaterialChild::PublicParams(attrs) => node_with("PublicParams", attrs, Vec::new()),
        MaterialChild::VertexDeform { attrs, children } => {
            node_with("VertexDeform", attrs, children.clone())
        }
        MaterialChild::Unknown(node) => node.clone(),
    }
}

fn texture_to_node(texture: &Texture) -> XmlNode {
    let mut children = Vec::new();
    if let Some(tex_mod) = &texture.tex_mod {
        children.push(node_with(
            "TexMod",
            &tex_mod.attrs,
            tex_mod.children.clone(),
        ));
    }
    children.extend(texture.extra_children.iter().cloned());
    node_with("Texture", &texture.attrs, children)
}

/// Tab-indented rendering matching the vanilla files.
fn render_node(node: &XmlNode, depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push('\t');
    }
    out.push('<');
    out.push_str(&node.tag);
    for (name, value) in &node.attrs {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(&crate::util::escape_xml(value));
        out.push('"');
    }
    let text = node.text.trim();
    if node.children.is_empty() && text.is_empty() {
        out.push_str(" />");
        return;
    }
    out.push('>');
    if node.children.is_empty() {
        out.push_str(&crate::util::escape_xml(text));
    } else {
        out.push('\n');
        if !text.is_empty() {
            for _ in 0..=depth {
                out.push('\t');
            }
            out.push_str(&crate::util::escape_xml(text));
            out.push('\n');
        }
        for child in &node.children {
            render_node(child, depth + 1, out);
            out.push('\n');
        }
        for _ in 0..depth {
            out.push('\t');
        }
    }
    out.push_str("</");
    out.push_str(&node.tag);
    out.push('>');
}

// ── Novel shapes vs the vanilla Materials/ examples ───────────────────────

const KNOWN_MATERIAL_ATTRS: &[&str] = &[
    "AlphaTest",
    "CloakAmount",
    "CustomSortPriority",
    "Diffuse",
    "Emissive",
    "Emittance",
    "FurAmount",
    "GenMask",
    "GlowAmount",
    "HeatAmountScaled",
    "LayerAct",
    "MatTemplate",
    "MtlFlags",
    "Name",
    "Opacity",
    "RelativeAlphaTestShadows",
    "Shader",
    "Shininess",
    "Specular",
    "StringGenMask",
    "SurfaceType",
    "VoxelCoverage",
    "vertModifType",
];
const KNOWN_SHADERS: &[&str] = &[
    "BBSimple",
    "Distanceclouds",
    "Eye",
    "Glass",
    "Hair",
    "HumanSkin",
    "Humanskin",
    "Illum",
    "MultiLayeredMaterials",
    "Multilayeredmaterials",
    "NoDraw",
    "Nodraw",
    "Particleimposter",
    "Particles",
    "Terrain.Layer",
    "Vegetation",
    "Water",
    "Waterfall",
    "Watervolume",
];
const KNOWN_TEXTURE_ATTRS: &[&str] = &["File", "Filter", "IsTileU", "IsTileV", "Map", "TexType"];
const KNOWN_TEXTURE_MAPS: &[&str] = &[
    "Bumpmap",
    "Custom",
    "Decal",
    "Detail",
    "Diffuse",
    "Emittance",
    "Environment",
    "Heightmap",
    "Opacity",
    "Specular",
    "SubSurface",
    "[1] Custom",
];
const KNOWN_PUBLIC_PARAMS: &[&str] = &[
    "AlphaBlendMul",
    "AlphaBlendMultiplier",
    "AlphaTestSoftening",
    "AlphaTransparency",
    "AmbientColorMultiplier",
    "AmbientMultiplier",
    "AmbientSpecMult",
    "AnimAmplitude",
    "AnimAmplitudeWav0",
    "AnimAmplitudeWav2",
    "AnimFrequency",
    "AnimOffset",
    "AnimPhase",
    "AnimSpeed",
    "AnisotropicShape",
    "Attenuation",
    "BackDiffuseLightening",
    "BackDiffuseMultiplier",
    "BackFaceBrightnessMult",
    "BackLightScale",
    "BackViewDep",
    "BlendFactor",
    "BlendFalloff",
    "BlendLayer2Specular",
    "BlendLayer2Tiling",
    "BlendMaskTiling",
    "BlendTerrainCol",
    "BlendTerrainColDist",
    "BlendTerrainCol_Albedo",
    "BlendTerrainCol_Normal",
    "BlendTerrainCol_Reflectance",
    "BlendTerrainCol_Smoothness",
    "BlendTerrainCol_Transmittance",
    "BloodBreakup",
    "BloodColor",
    "BloodDistances",
    "BloodDistances1",
    "BloodDistances2",
    "BloodGloss",
    "BloodMaskHardness",
    "BloodNormalBlend",
    "BloodNormalScale",
    "BloodNormalTiling",
    "BloodSource0",
    "BloodSource1",
    "BloodSource2",
    "BloodSource3",
    "BloodSource4",
    "BloodSource5",
    "BloodSpec",
    "BloodSpecular",
    "BloodSphereMaskOverride",
    "BloodTintBorder",
    "BloodTintCenter",
    "BlurAmount",
    "BumpAnimSpeed",
    "BumpMapTile",
    "BumpScale",
    "BumpScaleLayer0",
    "BumpScaleLayer1",
    "BumpTilling",
    "CapOpacityFalloff",
    "ClothingSystemDebug",
    "CloudinessReducesGloss",
    "ColorizingBrightness",
    "ColorizingHue",
    "ColorizingSaturation",
    "CorneaOpacity",
    "CorneaReflectionFresnelCap",
    "CorneaRefraction",
    "CorneaSmoothness",
    "DebugUVScale",
    "DecalAlphaMult",
    "DecalAngleBasedFading",
    "DecalDiffuseOpacity",
    "DecalFalloff",
    "DecalNormalOpacity",
    "DecalSpecularOpacity",
    "DepthScaleFactor",
    "Detail2BumpScale",
    "Detail2DiffuseScale",
    "Detail2GlossScale",
    "DetailBumpMapTile",
    "DetailBumpScale",
    "DetailDiffuseScale",
    "DetailFadeoutDistance",
    "DetailGlossScale",
    "DetailNormalsScale",
    "DetailTextureStrength",
    "DetailTextureStrengthFade",
    "DetailTilling",
    "DiffOccStrength",
    "DiffuseRange",
    "DiffuseWrap",
    "DirOverlayBumpScale",
    "DirOverlayThresholdMax",
    "DirOverlayThresholdMin",
    "DirOverlayTilingU",
    "DirOverlayTilingV",
    "DirOverlayX",
    "DirOverlayY",
    "DirOverlayZ",
    "DirtColor",
    "DirtGloss",
    "DirtGlossFactor",
    "DirtIntensity",
    "DirtMapAlphaInfluence",
    "DirtSpec",
    "DirtStrength",
    "DirtTiling",
    "DirtTint",
    "EmittanceMapGamma",
    "EnvCubeReflMul",
    "EnvCubeScale",
    "EnvProbeDiffuseMultiplier",
    "EnvProbeSpecularMultiplier",
    "Exposure",
    "FoamAmount",
    "FoamCrestAmount",
    "FoamDeform",
    "FoamMultiplier",
    "FoamSoftIntersectionFactor",
    "FoamTilling",
    "FogColor",
    "FogCutoffEnd",
    "FogDensity",
    "FresnelBias",
    "FresnelHighlightColor",
    "FresnelPower",
    "FresnelScale",
    "GlintMul",
    "GlobalIlluminationAmount",
    "GlossFromDiffuseAmount",
    "GlossFromDiffuseBrightness",
    "GlossFromDiffuseContrast",
    "GlossFromDiffuseOffset",
    "GlossMapBias",
    "GlossMapChannelB",
    "GlossMapExponent",
    "GlossMapScale",
    "GlossMapTilling",
    "GradientScale",
    "GrimeDiffuse",
    "GrimeGloss",
    "GrimeLevel",
    "GrimeLevelOverride",
    "GrimeMaskHardness",
    "GrimeOpacity",
    "GrimeSpecular",
    "HairColor",
    "HeightBias",
    "HeightScale",
    "HideMask",
    "IndirectColor",
    "IrisColor",
    "IrisDepth",
    "IrisSSS",
    "IrisScattering",
    "IrisShadowing",
    "Layer0ReflectivityScale",
    "Layer1ReflectivityScale",
    "Layer1Smoothness",
    "Layer1Thickness",
    "Layer2ReflectivityScale",
    "Layer2Smoothness",
    "Layer2Thickness",
    "MacroBumpScale",
    "MacroDiffuseScale",
    "MacroGlossScale",
    "MacroSpecularScale",
    "MaskBrightness1",
    "MaskBrightness2",
    "MaskBrightness3",
    "MaskHue1",
    "MaskHue2",
    "MaskHue3",
    "MaskSaturation1",
    "MaskSaturation2",
    "MaskSaturation3",
    "MaterialAtlasDebug",
    "Melanin",
    "NormalMapBumpiness",
    "NormalViewDependency",
    "NormalsFlatten",
    "NormalsScale",
    "ObmDisplacement",
    "Opacity",
    "OverlayTilingU",
    "OverlayTilingV",
    "Phase",
    "PomDisplacement",
    "PrimarySpecColor",
    "PrimarySpecPow",
    "PrimarySpecShift",
    "PupilDilation",
    "PupilDynDilation",
    "PupilX",
    "PupilY",
    "RainTilling",
    "RealtimeReflMul",
    "ReflectionBumpScale",
    "ReflectionLerpScale",
    "ReflectionScale",
    "RefrBumpScale",
    "RefractionBumpScale",
    "RefractionOffsetScale",
    "RimMultiplier",
    "RipplesNormalsScale",
    "RockDarkeningPrePostDetail",
    "RockDarkeningSoftEdge",
    "RockDarkeningStrength",
    "RockDarkeningThreshold",
    "SSSIndex",
    "ScleraSSS",
    "ScratchIntensity",
    "ScratchLevelOverride",
    "ScratchMaskHardness",
    "ScratchNormalScale",
    "ScratchSeed",
    "SecondPassDistance",
    "SecondPassUVScale",
    "SecondaryHighlightColor",
    "SecondaryHighlightShiftAmount",
    "SecondaryHighlightWidth",
    "SecondarySpecColor",
    "SecondarySpecPow",
    "SecondarySpecShift",
    "SelfShadowSoftening",
    "SelfShadowStrength",
    "ShiftVariation",
    "SilPomDisplacement",
    "SilPomNumSteps",
    "SilPomStepSizeViewDep",
    "SndUVsTileU",
    "SndUVsTileV",
    "SoftDepthTestDistRatio",
    "SoftDepthTestRange",
    "SoftIntersection",
    "SoftIntersectionFactor",
    "SoftParticlesScale",
    "SoftParticlesVolumeScale",
    "SpecMapChannelB",
    "SpecMapChannelG",
    "SpecMapChannelR",
    "SpecOccStrength",
    "SpecularMul",
    "SpeedLayer0",
    "SpeedLayer1",
    "StepSize",
    "StrandWidth",
    "SubSurfaceScatteringScale",
    "SubsurfaceScatteringAmount",
    "SunColorMultiplier",
    "SunMultiplier",
    "Thickness",
    "ThicknessAbsorption",
    "ThicknessScale",
    "ThinHairThreshold",
    "Tilling",
    "TillingLayer0",
    "TillingLayer1",
    "TintCloudiness",
    "TintColor",
    "TranslucencyMultiplier",
    "TransmittanceColor",
    "VertexAlphaBlendFactor",
    "VertexWaveScale",
    "WaterFlowSpeed",
    "WeaponBloodBlendFactor",
    "WeaponBloodBlendFalloff",
    "WeaponBloodColor",
    "WeaponBloodGloss",
    "WeaponBloodSpecular",
    "WeaponBloodTexScale",
    "WeaponQualityZone0",
    "WeaponQualityZone1",
    "WeaponQualityZone2",
    "WeaponQualityZone3",
    "WeaponQualityZone4",
    "WeaponQualityZone5",
    "WeaponQualityZone6",
    "WeaponQualityZone7",
    "WeaponRustBlend",
    "WeaponRustBlendFactor",
    "WeaponRustBlendFalloff",
    "WeaponRustTexScale",
    "WrinklesBlend",
    "ZoneBlood1",
    "ZoneBlood2",
    "ZoneBlood3",
    "ZoneBlood4",
    "ZoneBlood5",
    "ZoneBlood6",
    "ZoneBlood7",
    "ZoneBlood8",
    "ZoneBlood9",
    "bendDetailBranchAmplitude",
    "bendDetailBranchXYAmplitude",
    "bendDetailBranchXYFreq",
    "bendDetailBranchZAmplitude",
    "bendDetailBranchZFreq",
    "bendDetailBranchZOffset",
    "bendDetailFrequency",
    "bendDetailLeafAmplitude",
    "bendTriangleWaveMultiplier",
    "ssrBorderSizeY",
];
const KNOWN_TEXMOD_ATTRS: &[&str] = &[
    "OffsetU",
    "OffsetV",
    "RotateU",
    "RotateV",
    "RotateW",
    "TexMod_RotateType",
    "TexMod_TexGenType",
    "TexMod_UOscillatorAmplitude",
    "TexMod_UOscillatorPhase",
    "TexMod_UOscillatorRate",
    "TexMod_UOscillatorType",
    "TexMod_URotateAmplitude",
    "TexMod_URotateCenter",
    "TexMod_URotatePhase",
    "TexMod_URotateRate",
    "TexMod_VOscillatorAmplitude",
    "TexMod_VOscillatorPhase",
    "TexMod_VOscillatorRate",
    "TexMod_VOscillatorType",
    "TexMod_VRotateAmplitude",
    "TexMod_VRotateCenter",
    "TexMod_VRotatePhase",
    "TexMod_VRotateRate",
    "TexMod_WRotateAmplitude",
    "TexMod_WRotateCenter",
    "TexMod_WRotatePhase",
    "TexMod_WRotateRate",
    "TexMod_bTexGenProjected",
    "TileU",
    "TileV",
];
const KNOWN_VERTEX_DEFORM_ATTRS: &[&str] = &["DividerX", "DividerY", "NoiseScale", "Type"];

impl MaterialFile {
    /// Shapes differing from the vanilla `Materials/` examples:
    /// unknown elements/attributes, new shaders/texture maps/
    /// public params. Deduplicated, sorted; empty = nothing new.
    /// Values (colors, paths, numbers) are data, never reported.
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        novel_material(&self.root, true, &mut out);
        out.into_iter().collect()
    }
}

fn novel_attrs(
    attrs: &[(String, String)],
    known: &[&str],
    what: &str,
    out: &mut std::collections::BTreeSet<String>,
) {
    for (name, _) in attrs {
        if !known.contains(&name.as_str()) {
            out.insert(format!("{what} attribute @{name}"));
        }
    }
}

fn novel_material(
    material: &Material,
    is_root: bool,
    out: &mut std::collections::BTreeSet<String>,
) {
    novel_attrs(&material.attrs, KNOWN_MATERIAL_ATTRS, "Material", out);
    if let Some(shader) = material.shader()
        && !KNOWN_SHADERS.contains(&shader)
    {
        out.insert(format!("Shader {shader:?}"));
    }
    for child in &material.children {
        match child {
            MaterialChild::Textures(textures) => {
                novel_attrs(&textures.extra_attrs, &[], "Textures", out);
                for node in &textures.extra_children {
                    out.insert(format!("unknown element <{}> in Textures", node.tag));
                }
                for texture in &textures.textures {
                    novel_attrs(&texture.attrs, KNOWN_TEXTURE_ATTRS, "Texture", out);
                    if let Some(map) = texture.map()
                        && !KNOWN_TEXTURE_MAPS.contains(&map)
                    {
                        out.insert(format!("Texture Map {map:?}"));
                    }
                    if let Some(tex_mod) = &texture.tex_mod {
                        novel_attrs(&tex_mod.attrs, KNOWN_TEXMOD_ATTRS, "TexMod", out);
                        for node in &tex_mod.children {
                            out.insert(format!("unknown element <{}> in TexMod", node.tag));
                        }
                    }
                    for node in &texture.extra_children {
                        out.insert(format!("unknown element <{}> in Texture", node.tag));
                    }
                }
            }
            MaterialChild::SubMaterials(sub) => {
                if !is_root {
                    out.insert("nested SubMaterials".to_owned());
                }
                novel_attrs(&sub.extra_attrs, &[], "SubMaterials", out);
                for entry in &sub.entries {
                    match entry {
                        SubEntry::Material(sub_material) => {
                            novel_material(sub_material, false, out);
                        }
                        SubEntry::Ref(attrs) => {
                            novel_attrs(attrs, &["Name"], "MaterialRef", out);
                        }
                        SubEntry::Unknown(node) => {
                            out.insert(format!("unknown element <{}> in SubMaterials", node.tag));
                        }
                    }
                }
            }
            MaterialChild::PublicParams(attrs) => {
                novel_attrs(attrs, KNOWN_PUBLIC_PARAMS, "PublicParams", out);
            }
            MaterialChild::VertexDeform { attrs, children } => {
                novel_attrs(attrs, KNOWN_VERTEX_DEFORM_ATTRS, "VertexDeform", out);
                for node in children {
                    if node.tag != "WaveX" && node.tag != "WaveY" {
                        out.insert(format!("unknown element <{}> in VertexDeform", node.tag));
                    }
                }
            }
            MaterialChild::FeatureSlots(attrs) => {
                for (name, _) in attrs {
                    if !name.starts_with("Slot") {
                        out.insert(format!("FeatureSlots attribute @{name}"));
                    }
                }
            }
            MaterialChild::MaterialPropagationFlags(attrs) => {
                novel_attrs(attrs, &["flags"], "MaterialPropagationFlags", out);
            }
            MaterialChild::Decals(decals) => {
                novel_attrs(&decals.extra_attrs, &[], "Decals", out);
                for attrs in &decals.decals {
                    novel_attrs(
                        attrs,
                        &["Offset", "Rotation", "Scale", "TextureId"],
                        "Decal",
                        out,
                    );
                }
                for node in &decals.extra_children {
                    out.insert(format!("unknown element <{}> in Decals", node.tag));
                }
            }
            MaterialChild::Unknown(node) => {
                out.insert(format!("unknown element <{}> in Material", node.tag));
            }
        }
    }
}

/// A material found on disk or in a pak, for browsing/editing.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectedMaterial {
    /// Path inside its source (`Materials/decals/arrow.mtl`).
    pub inner: String,
    /// Display source: pak file name, or empty for loose files.
    pub source: String,
    /// Loose file on disk when editable in place.
    pub loose: Option<std::path::PathBuf>,
    /// Pak the entry lives in, when not loose (raw re-read
    /// for the Generic detail/clone without reserializing).
    pub pak: Option<std::path::PathBuf>,
    /// File size in bytes (entry size in a pak, file size loose).
    pub size: u64,
    pub file: MaterialFile,
}

impl CollectedMaterial {
    /// `source:inner`, or just `inner` for loose files.
    #[must_use]
    pub fn location(&self) -> String {
        if self.source.is_empty() {
            self.inner.clone()
        } else {
            format!("{}:{}", self.source, self.inner)
        }
    }
}

fn is_mtl(name: &str) -> bool {
    crate::util::ends_with_ignore_case(name, ".mtl")
}

/// Collect every parseable `.mtl` under `root`: a single `.mtl`
/// file, a single `.pak`, or a directory tree (loose files plus
/// `.mtl` entries inside every `.pak`, recursively — a game
/// `Data/` folder works). Sorted by location. Returns the
/// materials plus how many `.mtl`/pak sources were skipped as
/// unreadable/unparseable, so callers can surface the loss.
#[must_use]
pub fn collect_materials(root: &std::path::Path) -> (Vec<CollectedMaterial>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0usize;
    if root.is_file() {
        if is_mtl(&root.to_string_lossy()) {
            if let Ok(bytes) = std::fs::read(root)
                && let Some(file) = MaterialFile::parse(&bytes)
            {
                out.push(CollectedMaterial {
                    inner: root
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                    source: String::new(),
                    loose: Some(root.to_path_buf()),
                    pak: None,
                    size: bytes.len() as u64,
                    file,
                });
            }
        } else {
            skipped += collect_from_pak(root, &mut out, usize::MAX);
        }
        if out.is_empty() && skipped == 0 {
            skipped = 1;
        }
        out.sort_by(|a, b| {
            a.source
                .bytes()
                .map(|c| c.to_ascii_lowercase())
                .cmp(b.source.bytes().map(|c| c.to_ascii_lowercase()))
                .then_with(|| {
                    a.inner
                        .bytes()
                        .map(|c| c.to_ascii_lowercase())
                        .cmp(b.inner.bytes().map(|c| c.to_ascii_lowercase()))
                })
        });
        return (out, skipped);
    }
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    // Work items: every pak plus every loose .mtl. Paks are
    // processed in parallel across cores, largest first so the
    // big central directories (Textures: 65k entries) start
    // immediately instead of tailing the queue. Sequential
    // per-pak processing — each re-walking its central
    // directory several times — was the insanely slow load.
    enum Task {
        Pak(std::path::PathBuf),
        Loose(std::path::PathBuf),
    }
    let mut tasks: Vec<(u64, Task)> = Vec::new();
    for path in files {
        let name = path.to_string_lossy();
        if is_mtl(&name) {
            tasks.push((0, Task::Loose(path)));
        } else if crate::util::ends_with_ignore_case(&name, ".pak") {
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            tasks.push((size, Task::Pak(path)));
        }
    }
    tasks.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    let root = root.to_path_buf();
    let next = std::sync::atomic::AtomicUsize::new(0);
    // Paks in parallel across cores, entries sequential per
    // pak: entry-parallel workers each re-open the pak and
    // re-parse its central directory, which measured far
    // slower than the decompress+parse it parallelized.
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(tasks.len().max(1));
    let entry_budget = 1;
    let results: Vec<(Vec<CollectedMaterial>, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((_, task)) = tasks.get(slot) else {
                            break;
                        };
                        let mut entries = Vec::new();
                        let skipped = match task {
                            Task::Pak(path) => collect_from_pak(path, &mut entries, entry_budget),
                            Task::Loose(path) => {
                                let bytes = std::fs::read(path).ok();
                                let size = bytes.as_ref().map_or(0, |b| b.len() as u64);
                                let parsed = bytes.and_then(|bytes| MaterialFile::parse(&bytes));
                                match parsed {
                                    Some(file) => {
                                        entries.push(CollectedMaterial {
                                            inner: path
                                                .strip_prefix(&root)
                                                .unwrap_or(path)
                                                .to_string_lossy()
                                                .replace('\\', "/"),
                                            source: String::new(),
                                            loose: Some(path.clone()),
                                            pak: None,
                                            size,
                                            file,
                                        });
                                        0
                                    }
                                    None => 1,
                                }
                            }
                        };
                        mine.push((entries, skipped));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for (entries, task_skipped) in results {
        out.extend(entries);
        skipped += task_skipped;
    }
    out.sort_by(|a, b| {
        a.source
            .bytes()
            .map(|c| c.to_ascii_lowercase())
            .cmp(b.source.bytes().map(|c| c.to_ascii_lowercase()))
            .then_with(|| {
                a.inner
                    .bytes()
                    .map(|c| c.to_ascii_lowercase())
                    .cmp(b.inner.bytes().map(|c| c.to_ascii_lowercase()))
            })
    });
    (out, skipped)
}

/// Collect one pak's materials, decompressing+parsing entries
/// with a worker budget (see `collect_materials`).
fn collect_from_pak(
    pak: &std::path::Path,
    out: &mut Vec<CollectedMaterial>,
    entry_budget: usize,
) -> usize {
    let source = pak
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    if entry_budget <= 1 {
        let Ok(entries) = crate::pak::read_entries_filtered(pak, is_mtl) else {
            return 1;
        };
        let mut skipped = 0;
        for entry in entries {
            match MaterialFile::parse(&entry.data) {
                Some(file) => out.push(CollectedMaterial {
                    inner: entry.name,
                    source: source.clone(),
                    loose: None,
                    pak: Some(pak.to_path_buf()),
                    size: entry.data.len() as u64,
                    file,
                }),
                None => skipped += 1,
            }
        }
        return skipped;
    }
    if crate::pak::entry_count(pak).is_err() {
        return 1;
    }
    let parsed = crate::pak::map_entries_parallel_budget(
        pak,
        is_mtl,
        |name, data| {
            MaterialFile::parse(data).map(|file| CollectedMaterial {
                inner: name.to_owned(),
                source: source.clone(),
                loose: None,
                pak: Some(pak.to_path_buf()),
                size: data.len() as u64,
                file,
            })
        },
        entry_budget,
    );
    let mut skipped = 0;
    for entry in parsed {
        match entry {
            Some(material) => out.push(material),
            None => skipped += 1,
        }
    }
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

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
            file.texture_files(),
            [
                "textures/defaults/black.dds",
                "textures/defaults/black_ddna.tif"
            ]
        );
        assert_eq!(
            file.root.public_params().map(<[(String, String)]>::len),
            Some(2)
        );
        assert!(file.novel_shapes().is_empty(), "{:?}", file.novel_shapes());
        assert_eq!(MaterialFile::parse_str(&file.serialize()), Some(file));

        let multi = MaterialFile::parse_str(MULTI).unwrap();
        assert!(!multi.has_declaration);
        assert_eq!(multi.material_count(), 2);
        assert_eq!(multi.materials()[1].name(), Some("id_01"));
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
}
