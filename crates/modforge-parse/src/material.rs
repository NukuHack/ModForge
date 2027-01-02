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
//! Round-trip stage 3: a parsed file also carries its trivia
//! tree when the typed projection accounts for the document
//! (see `xml::trivia::TypedTrivia`), so an edited save patches
//! only the edits into the original bytes — comments, mixed
//! text, interleaved unknowns, declaration encoding, BOM,
//! CRLF and UTF-16 survive; unedited serialize is byte-
//! identical. Shapes only the forgiving loader accepts fall
//! back to the canonical serializer with stage-1 warnings.
//! [`MaterialFile::novel_shapes`] reports anything outside the
//! shapes seen in the vanilla `Materials/` examples this parser
//! was built from, for the accepted-but-unused audit.

use crate::xml::trivia::TypedTrivia;
use crate::xml::{attr_in, clean_node_owned, has_declaration, XmlNode};

/// One parsed `.mtl` document.
#[derive(Debug, Clone)]
pub struct MaterialFile {
    /// Whether the file carried an `<?xml …?>` declaration
    /// (most vanilla files do, a few do not).
    pub has_declaration: bool,
    pub root: Material,
    /// Original document as a trivia tree; `None` on
    /// canonical fallback (forgiving-loader-only shapes,
    /// or a model built from a root without source text).
    trivia: Option<TypedTrivia>,
}

/// Semantic equality: same declaration presence and same
/// typed model. Original layout/trivia is not identity —
/// an edited file equals its reparse.
impl PartialEq for MaterialFile {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration && self.root == other.root
    }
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
}

impl MaterialFile {
    /// Parse `.mtl` bytes. `None` when malformed or root is not
    /// `<Material>`.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let mut file =
            Self::from_root_owned(crate::xml::parse_str(&text)?, has_declaration(&text))?;
        file.trivia = TypedTrivia::parse_bytes(bytes, file.to_node());
        Some(file)
    }

    /// Parse `.mtl` text; see [`Self::parse`].
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let mut file = Self::from_root_owned(crate::xml::parse_str(text)?, has_declaration(text))?;
        file.trivia = TypedTrivia::parse_str(text, file.to_node());
        Some(file)
    }

    /// Text-editor parse: detailed errors (line/column),
    /// wrong-root named, lossy shapes as warnings.
    pub fn parse_str_detailed(
        text: &str,
    ) -> Result<(Self, Vec<String>), crate::xml::XmlParseError> {
        let (mut file, mut warnings) =
            crate::xml::parse_typed_detailed_owned(text, "Material", |root| {
                Self::from_root_owned(root, has_declaration(text))
            })?;
        file.trivia = TypedTrivia::parse_str(text, file.to_node());
        if file.preserves_trivia() {
            // The trivia tree carries comments/mixed text/
            // layout through an edited save; nothing drops.
            warnings.clear();
        }
        Ok((file, warnings))
    }

    /// Build from an already-parsed XML root (clones it;
    /// prefer [`Self::from_root_owned`] when the root is
    /// freshly parsed and disposable).
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        Self::from_root_owned(root.clone(), has_declaration)
    }

    /// Build consuming an already-parsed XML root:
    /// attributes and unknown subtrees move into the
    /// model instead of cloning.
    #[must_use]
    pub fn from_root_owned(root: XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "Material" {
            return None;
        }
        Some(MaterialFile {
            has_declaration,
            root: material_from_node(root),
            trivia: None,
        })
    }

    /// Root + sub-materials, root first. Iterator, not a Vec:
    /// the detail pane walks this every frame.
    pub fn materials(&self) -> impl Iterator<Item = &Material> {
        std::iter::once(&self.root).chain(
            self.root
                .children
                .iter()
                .filter_map(|child| match child {
                    MaterialChild::SubMaterials(sub) => Some(sub),
                    _ => None,
                })
                .flat_map(SubMaterials::materials),
        )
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

    /// [`Self::material_count`] from a borrowed root:
    /// scan counting built the whole typed model just to
    /// count. `None` for a wrong root, exactly like
    /// [`Self::from_root`].
    #[must_use]
    pub fn material_count_in_root(root: &XmlNode) -> Option<usize> {
        if root.tag != "Material" {
            return None;
        }
        Some(
            1 + root
                .children
                .iter()
                .filter(|child| child.tag == "SubMaterials")
                .flat_map(|child| child.children.iter())
                .filter(|entry| entry.tag == "Material")
                .count(),
        )
    }

    /// Material count including sub-materials.
    #[must_use]
    pub fn material_count(&self) -> usize {
        self.materials().count()
    }

    /// Every texture file referenced, in file order.
    /// Iterator, not a Vec: search matching runs this per
    /// material and only needs `any`.
    pub fn texture_files(&self) -> impl Iterator<Item = &str> {
        self.materials()
            .flat_map(Material::textures)
            .filter_map(|texture| texture.file().filter(|file| !file.is_empty()))
    }

    /// Whether an edited save preserves the original
    /// document's trivia instead of reserializing canonically.
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }

    /// The typed projection as an [`XmlNode`] tree, in the
    /// canonical serializer's order (typed children, then
    /// extra children). This is the baseline/current pair
    /// trivia diff sync patches between.
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        material_to_node(&self.root)
    }

    /// Serialize: through the trivia tree when it carries
    /// the document (unedited = original bytes, edited =
    /// edits patched into the original layout/encoding),
    /// else the vanilla canonical layout (tab indentation,
    /// self-closing leaves, declaration iff the source
    /// had one).
    #[must_use]
    pub fn serialize(&self) -> String {
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
        self.serialize_canonical()
    }

    /// Bytes an edited save/clone writes: the trivia
    /// render in the original encoding/BOM, or the
    /// canonical serializer's UTF-8 on fallback.
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        if let Some((_, bytes)) = self.trivia_render() {
            return bytes;
        }
        self.serialize_canonical().into_bytes()
    }

    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        let trivia = self.trivia.as_ref()?;
        if self.has_declaration != trivia.doc().has_declaration() {
            return None;
        }
        trivia.render_lazy(
            |node| material_eq_node(&self.root, node),
            || self.to_node(),
            |text| {
                crate::xml::parse_str(text)
                    .and_then(|root| Self::from_root_owned(root, has_declaration(text)))
                    .is_some_and(|again| again == *self)
            },
        )
    }

    fn serialize_canonical(&self) -> String {
        let mut out = String::with_capacity(material_estimate(&self.root).saturating_add(64));
        if self.has_declaration {
            out.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
        }
        render_material(
            &mut crate::xml::XmlWriter::tab(&mut out, true),
            &self.root,
            0,
        );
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
        crate::xml::set_attr_in(&mut self.attrs, name, value.into());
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
}

impl Texture {
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        attr_in(&self.attrs, name)
    }
    pub fn set_attr(&mut self, name: &str, value: impl Into<String>) {
        crate::xml::set_attr_in(&mut self.attrs, name, value.into());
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

fn material_from_node(node: XmlNode) -> Material {
    Material {
        attrs: node.attrs,
        children: node.children.into_iter().map(child_from_node).collect(),
    }
}

fn child_from_node(node: XmlNode) -> MaterialChild {
    match node.tag.as_str() {
        "Textures" => {
            let mut textures = Vec::new();
            let mut extra_children = Vec::new();
            for child in node.children {
                if child.tag == "Texture" {
                    textures.push(texture_from_node(child));
                } else {
                    extra_children.push(clean_node_owned(child));
                }
            }
            MaterialChild::Textures(Textures {
                extra_attrs: node.attrs,
                textures,
                extra_children,
            })
        }
        "SubMaterials" => MaterialChild::SubMaterials(SubMaterials {
            extra_attrs: node.attrs,
            entries: node
                .children
                .into_iter()
                .map(|child| match child.tag.as_str() {
                    "Material" => SubEntry::Material(material_from_node(child)),
                    "MaterialRef" if child.children.is_empty() => SubEntry::Ref(child.attrs),
                    _ => SubEntry::Unknown(clean_node_owned(child)),
                })
                .collect(),
        }),
        "FeatureSlots" if node.children.is_empty() => MaterialChild::FeatureSlots(node.attrs),
        "MaterialPropagationFlags" if node.children.is_empty() => {
            MaterialChild::MaterialPropagationFlags(node.attrs)
        }
        "Decals" => {
            let mut decals = Vec::new();
            let mut extra_children = Vec::new();
            for child in node.children {
                if child.tag == "Decal" && child.children.is_empty() {
                    decals.push(child.attrs);
                } else {
                    extra_children.push(clean_node_owned(child));
                }
            }
            MaterialChild::Decals(Decals {
                extra_attrs: node.attrs,
                decals,
                extra_children,
            })
        }
        "PublicParams" if node.children.is_empty() => MaterialChild::PublicParams(node.attrs),
        "VertexDeform" => MaterialChild::VertexDeform {
            attrs: node.attrs,
            children: node.children.into_iter().map(clean_node_owned).collect(),
        },
        _ => MaterialChild::Unknown(clean_node_owned(node)),
    }
}

fn texture_from_node(node: XmlNode) -> Texture {
    let mut tex_mod = None;
    let mut extra_children = Vec::new();
    for child in node.children {
        if child.tag == "TexMod" && tex_mod.is_none() {
            tex_mod = Some(TexMod {
                attrs: child.attrs,
                children: child.children.into_iter().map(clean_node_owned).collect(),
            });
        } else {
            extra_children.push(clean_node_owned(child));
        }
    }
    Texture {
        attrs: node.attrs,
        tex_mod,
        extra_children,
    }
}

fn node(tag: &str, attrs: &[(String, String)], children: Vec<XmlNode>) -> XmlNode {
    XmlNode {
        tag: tag.to_owned(),
        attrs: attrs.to_vec(),
        children,
        text: String::new(),
    }
}

/// Typed projection of a material, in canonical render
/// order (see [`MaterialFile::to_node`]).
fn material_to_node(material: &Material) -> XmlNode {
    node(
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
            node("Textures", &textures.extra_attrs, children)
        }
        MaterialChild::SubMaterials(sub) => node(
            "SubMaterials",
            &sub.extra_attrs,
            sub.entries
                .iter()
                .map(|entry| match entry {
                    SubEntry::Material(material) => material_to_node(material),
                    SubEntry::Ref(attrs) => node("MaterialRef", attrs, Vec::new()),
                    SubEntry::Unknown(node) => node.clone(),
                })
                .collect(),
        ),
        MaterialChild::PublicParams(attrs) => node("PublicParams", attrs, Vec::new()),
        MaterialChild::VertexDeform { attrs, children } => {
            node("VertexDeform", attrs, children.clone())
        }
        MaterialChild::FeatureSlots(attrs) => node("FeatureSlots", attrs, Vec::new()),
        MaterialChild::Decals(decals) => {
            let mut children: Vec<XmlNode> = decals
                .decals
                .iter()
                .map(|attrs| node("Decal", attrs, Vec::new()))
                .collect();
            children.extend(decals.extra_children.iter().cloned());
            node("Decals", &decals.extra_attrs, children)
        }
        MaterialChild::MaterialPropagationFlags(attrs) => {
            node("MaterialPropagationFlags", attrs, Vec::new())
        }
        MaterialChild::Unknown(node) => node.clone(),
    }
}

fn texture_to_node(texture: &Texture) -> XmlNode {
    let mut children = Vec::new();
    if let Some(tex_mod) = &texture.tex_mod {
        children.push(node("TexMod", &tex_mod.attrs, tex_mod.children.clone()));
    }
    children.extend(texture.extra_children.iter().cloned());
    node("Texture", &texture.attrs, children)
}

/// Allocation-free typed-model vs projection equality
/// (the unedited/cache-hit serialize check; building the
/// projection tree per dirty check measured ~12x the
/// canonical serialize on a large `.adb`).
fn material_eq_node(material: &Material, node: &XmlNode) -> bool {
    node.tag == "Material"
        && node.text.is_empty()
        && node.attrs == material.attrs
        && node.children.len() == material.children.len()
        && material
            .children
            .iter()
            .zip(&node.children)
            .all(|(child, node)| child_eq_node(child, node))
}

fn leaf_eq_node(tag: &str, attrs: &[(String, String)], node: &XmlNode) -> bool {
    node.tag == tag && node.text.is_empty() && node.attrs == attrs && node.children.is_empty()
}

fn child_eq_node(child: &MaterialChild, node: &XmlNode) -> bool {
    match child {
        MaterialChild::Textures(textures) => {
            node.tag == "Textures"
                && node.text.is_empty()
                && node.attrs == textures.extra_attrs
                && node.children.len() == textures.textures.len() + textures.extra_children.len()
                && textures
                    .textures
                    .iter()
                    .zip(&node.children)
                    .all(|(texture, node)| texture_eq_node(texture, node))
                && node.children[textures.textures.len()..] == textures.extra_children[..]
        }
        MaterialChild::SubMaterials(sub) => {
            node.tag == "SubMaterials"
                && node.text.is_empty()
                && node.attrs == sub.extra_attrs
                && node.children.len() == sub.entries.len()
                && sub
                    .entries
                    .iter()
                    .zip(&node.children)
                    .all(|(entry, node)| match entry {
                        SubEntry::Material(material) => material_eq_node(material, node),
                        SubEntry::Ref(attrs) => leaf_eq_node("MaterialRef", attrs, node),
                        SubEntry::Unknown(unknown) => unknown == node,
                    })
        }
        MaterialChild::PublicParams(attrs) => leaf_eq_node("PublicParams", attrs, node),
        MaterialChild::VertexDeform { attrs, children } => {
            node.tag == "VertexDeform"
                && node.text.is_empty()
                && node.attrs == *attrs
                && node.children == *children
        }
        MaterialChild::FeatureSlots(attrs) => leaf_eq_node("FeatureSlots", attrs, node),
        MaterialChild::Decals(decals) => {
            node.tag == "Decals"
                && node.text.is_empty()
                && node.attrs == decals.extra_attrs
                && node.children.len() == decals.decals.len() + decals.extra_children.len()
                && decals
                    .decals
                    .iter()
                    .zip(&node.children)
                    .all(|(attrs, node)| leaf_eq_node("Decal", attrs, node))
                && node.children[decals.decals.len()..] == decals.extra_children[..]
        }
        MaterialChild::MaterialPropagationFlags(attrs) => {
            leaf_eq_node("MaterialPropagationFlags", attrs, node)
        }
        MaterialChild::Unknown(unknown) => unknown == node,
    }
}

fn texture_eq_node(texture: &Texture, node: &XmlNode) -> bool {
    if node.tag != "Texture" || !node.text.is_empty() || node.attrs != texture.attrs {
        return false;
    }
    let typed = usize::from(texture.tex_mod.is_some());
    if node.children.len() != typed + texture.extra_children.len() {
        return false;
    }
    if let Some(tex_mod) = &texture.tex_mod {
        let node = &node.children[0];
        if node.tag != "TexMod"
            || !node.text.is_empty()
            || node.attrs != tex_mod.attrs
            || node.children != tex_mod.children
        {
            return false;
        }
    }
    node.children[typed..] == texture.extra_children[..]
}

/// Direct typed rendering for `serialize` (no deep-cloned
/// `XmlNode` tree), including extra-children-after-typed
/// order.
/// Rough serialized size of a material tree, for the
/// output reserve (saturating; estimate, not exact).
fn material_estimate(material: &Material) -> usize {
    fn nodes(nodes: &[XmlNode]) -> usize {
        nodes
            .iter()
            .map(crate::xml::render_estimate)
            .fold(0usize, usize::saturating_add)
    }
    let mut size = 64usize.saturating_add(crate::xml::attrs_estimate(&material.attrs));
    for child in &material.children {
        size = size.saturating_add(48);
        size = size.saturating_add(match child {
            MaterialChild::Textures(textures) => {
                let mut s = crate::xml::attrs_estimate(&textures.extra_attrs)
                    .saturating_add(nodes(&textures.extra_children));
                for texture in &textures.textures {
                    s = s
                        .saturating_add(48)
                        .saturating_add(crate::xml::attrs_estimate(&texture.attrs))
                        .saturating_add(nodes(&texture.extra_children));
                    if let Some(tex_mod) = &texture.tex_mod {
                        s = s
                            .saturating_add(32)
                            .saturating_add(crate::xml::attrs_estimate(&tex_mod.attrs))
                            .saturating_add(nodes(&tex_mod.children));
                    }
                }
                s
            }
            MaterialChild::SubMaterials(sub) => {
                let mut s = crate::xml::attrs_estimate(&sub.extra_attrs);
                for entry in &sub.entries {
                    s = s.saturating_add(match entry {
                        SubEntry::Material(m) => material_estimate(m),
                        SubEntry::Ref(attrs) => {
                            32usize.saturating_add(crate::xml::attrs_estimate(attrs))
                        }
                        SubEntry::Unknown(node) => crate::xml::render_estimate(node),
                    });
                }
                s
            }
            MaterialChild::PublicParams(attrs)
            | MaterialChild::FeatureSlots(attrs)
            | MaterialChild::MaterialPropagationFlags(attrs) => crate::xml::attrs_estimate(attrs),
            MaterialChild::VertexDeform { attrs, children } => {
                crate::xml::attrs_estimate(attrs).saturating_add(nodes(children))
            }
            MaterialChild::Decals(decals) => {
                let mut s = crate::xml::attrs_estimate(&decals.extra_attrs)
                    .saturating_add(nodes(&decals.extra_children));
                for attrs in &decals.decals {
                    s = s
                        .saturating_add(32)
                        .saturating_add(crate::xml::attrs_estimate(attrs));
                }
                s
            }
            MaterialChild::Unknown(node) => crate::xml::render_estimate(node),
        });
    }
    size
}

fn attrs_of(attrs: &[(String, String)]) -> impl Iterator<Item = (&str, &str)> {
    attrs.iter().map(|(n, v)| (n.as_str(), v.as_str()))
}

fn render_material(w: &mut crate::xml::XmlWriter<'_>, material: &Material, depth: usize) {
    w.element(
        depth,
        "Material",
        attrs_of(&material.attrs),
        "",
        !material.children.is_empty(),
        |w| {
            for child in &material.children {
                render_child(w, child, depth + 1);
                w.newline();
            }
        },
    );
}

fn render_child(w: &mut crate::xml::XmlWriter<'_>, child: &MaterialChild, depth: usize) {
    match child {
        MaterialChild::Textures(textures) => w.element(
            depth,
            "Textures",
            attrs_of(&textures.extra_attrs),
            "",
            !textures.textures.is_empty() || !textures.extra_children.is_empty(),
            |w| {
                for texture in &textures.textures {
                    render_texture(w, texture, depth + 1);
                    w.newline();
                }
                w.nodes(&textures.extra_children, depth + 1);
            },
        ),
        MaterialChild::SubMaterials(sub) => w.element(
            depth,
            "SubMaterials",
            attrs_of(&sub.extra_attrs),
            "",
            !sub.entries.is_empty(),
            |w| {
                for entry in &sub.entries {
                    match entry {
                        SubEntry::Material(material) => {
                            render_material(w, material, depth + 1);
                        }
                        SubEntry::Ref(attrs) => {
                            w.element(depth + 1, "MaterialRef", attrs_of(attrs), "", false, |_| {});
                        }
                        SubEntry::Unknown(node) => w.node(node, depth + 1),
                    }
                    w.newline();
                }
            },
        ),
        MaterialChild::FeatureSlots(attrs) => {
            w.element(depth, "FeatureSlots", attrs_of(attrs), "", false, |_| {});
        }
        MaterialChild::MaterialPropagationFlags(attrs) => {
            w.element(
                depth,
                "MaterialPropagationFlags",
                attrs_of(attrs),
                "",
                false,
                |_| {},
            );
        }
        MaterialChild::Decals(decals) => w.element(
            depth,
            "Decals",
            attrs_of(&decals.extra_attrs),
            "",
            !decals.decals.is_empty() || !decals.extra_children.is_empty(),
            |w| {
                for attrs in &decals.decals {
                    w.element(depth + 1, "Decal", attrs_of(attrs), "", false, |_| {});
                    w.newline();
                }
                w.nodes(&decals.extra_children, depth + 1);
            },
        ),
        MaterialChild::PublicParams(attrs) => {
            w.element(depth, "PublicParams", attrs_of(attrs), "", false, |_| {});
        }
        MaterialChild::VertexDeform { attrs, children } => w.element(
            depth,
            "VertexDeform",
            attrs_of(attrs),
            "",
            !children.is_empty(),
            |w| w.nodes(children, depth + 1),
        ),
        MaterialChild::Unknown(node) => w.node(node, depth),
    }
}

fn render_texture(w: &mut crate::xml::XmlWriter<'_>, texture: &Texture, depth: usize) {
    w.element(
        depth,
        "Texture",
        attrs_of(&texture.attrs),
        "",
        texture.tex_mod.is_some() || !texture.extra_children.is_empty(),
        |w| {
            if let Some(tex_mod) = &texture.tex_mod {
                w.element(
                    depth + 1,
                    "TexMod",
                    attrs_of(&tex_mod.attrs),
                    "",
                    !tex_mod.children.is_empty(),
                    |w| w.nodes(&tex_mod.children, depth + 2),
                );
                w.newline();
            }
            w.nodes(&texture.extra_children, depth + 1);
        },
    );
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
        let mut out = crate::util::ShapeSet::new();
        novel_material(&self.root, true, &mut out);
        out.finish()
    }
}

fn novel_attrs<'a>(
    attrs: &'a [(String, String)],
    known: &[&str],
    what: &'static str,
    out: &mut crate::util::ShapeSet<'a>,
) {
    for (name, _) in attrs {
        if !crate::util::sorted_contains(known, name) {
            out.add2("{} attribute @{}", what, name);
        }
    }
}

fn novel_material<'a>(material: &'a Material, is_root: bool, out: &mut crate::util::ShapeSet<'a>) {
    novel_attrs(&material.attrs, KNOWN_MATERIAL_ATTRS, "Material", out);
    if let Some(shader) = material.shader()
        && !crate::util::sorted_contains(KNOWN_SHADERS, shader)
    {
        out.add_quoted("Shader {}", shader);
    }
    for child in &material.children {
        match child {
            MaterialChild::Textures(textures) => {
                novel_attrs(&textures.extra_attrs, &[], "Textures", out);
                for node in &textures.extra_children {
                    out.add("unknown element <{}> in Textures", &node.tag);
                }
                for texture in &textures.textures {
                    novel_attrs(&texture.attrs, KNOWN_TEXTURE_ATTRS, "Texture", out);
                    if let Some(map) = texture.map()
                        && !crate::util::sorted_contains(KNOWN_TEXTURE_MAPS, map)
                    {
                        out.add_quoted("Texture Map {}", map);
                    }
                    if let Some(tex_mod) = &texture.tex_mod {
                        novel_attrs(&tex_mod.attrs, KNOWN_TEXMOD_ATTRS, "TexMod", out);
                        for node in &tex_mod.children {
                            out.add("unknown element <{}> in TexMod", &node.tag);
                        }
                    }
                    for node in &texture.extra_children {
                        out.add("unknown element <{}> in Texture", &node.tag);
                    }
                }
            }
            MaterialChild::SubMaterials(sub) => {
                if !is_root {
                    out.add_const("nested SubMaterials");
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
                            out.add("unknown element <{}> in SubMaterials", &node.tag);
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
                        out.add("unknown element <{}> in VertexDeform", &node.tag);
                    }
                }
            }
            MaterialChild::FeatureSlots(attrs) => {
                for (name, _) in attrs {
                    if !name.starts_with("Slot") {
                        out.add("FeatureSlots attribute @{}", name);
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
                    out.add("unknown element <{}> in Decals", &node.tag);
                }
            }
            MaterialChild::Unknown(node) => {
                out.add("unknown element <{}> in Material", &node.tag);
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
    /// Held bytes when the mod folder is gone after a
    /// full load: raw-read fallback, disk wins.
    pub held: Option<std::sync::Arc<[u8]>>,
    pub file: MaterialFile,
    /// What an edited save drops/moves vs the original bytes
    /// (comments, CRLF, …); empty when semantically exact.
    /// Computed on the collect worker, shown in the detail
    /// pane and toasted after a reserializing save.
    pub lossy: Vec<String>,
}

impl crate::pak::Collected for CollectedMaterial {
    fn source(&self) -> &str {
        &self.source
    }
    fn inner(&self) -> &str {
        &self.inner
    }
    fn loose(&self) -> Option<&std::path::Path> {
        self.loose.as_deref()
    }
    fn pak(&self) -> Option<&std::path::Path> {
        self.pak.as_deref()
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn held(&self) -> Option<std::sync::Arc<[u8]>> {
        self.held.clone()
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
    crate::pak::collect_kind(
        root,
        is_mtl,
        &|path, inner| {
            let bytes = std::fs::read(path).ok()?;
            let file = MaterialFile::parse(&bytes)?;
            Some(CollectedMaterial {
                inner,
                source: String::new(),
                loose: Some(path.to_path_buf()),
                pak: None,
                size: bytes.len() as u64,
                held: None,
                lossy: if file.preserves_trivia() {
                    Vec::new()
                } else {
                    crate::xml::lossy_warnings(&bytes)
                },
                file,
            })
        },
        &collect_from_pak,
    )
}

/// Collect one pak's materials sequentially: entry-parallel
/// workers each re-open the pak and re-parse its central
/// directory, which measured far slower than the
/// decompress+parse it parallelized.
fn collect_from_pak(pak: &std::path::Path, out: &mut Vec<CollectedMaterial>) -> usize {
    crate::pak::collect_parsed_from_pak(pak, is_mtl, out, |pak, source, inner, bytes| {
        let file = MaterialFile::parse(bytes)?;
        Some(CollectedMaterial {
            inner,
            source: source.to_owned(),
            loose: None,
            pak: Some(pak.to_path_buf()),
            size: bytes.len() as u64,
            held: None,
            lossy: if file.preserves_trivia() {
                Vec::new()
            } else {
                crate::xml::lossy_warnings(bytes)
            },
            file,
        })
    })
}

#[cfg(test)]
mod tests;
