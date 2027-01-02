//! Animation databases (`.adb`): Mannequin fragment definitions.
//!
//! An `.adb` file is XML with a fixed skeleton:
//!
//! ```xml
//! <AnimDB FragDef="Animations/Mannequin/ADB/wh_female_fragmentids.xml"
//!         TagDef="Animations/Mannequin/ADB/wh_female_tags.xml">
//!   <FragmentList>
//!     <Door>                              <!-- fragment id -->
//!       <Fragment BlendOutDuration="0.2" GUID="…" Tags="…" FragTags="…">
//!         <AnimLayer>
//!           <Blend ExitTime="0" StartTime="0" Duration="0.35" />
//!           <Animation name="door_…" flags="Loop" />
//!         </AnimLayer>
//!         <ProcLayer>
//!           <Blend … />
//!           <Procedural type="ColliderMode">
//!             <ProceduralParams>
//!               <ColliderMode value="Interactive" />
//!             </ProceduralParams>
//!           </Procedural>
//!         </ProcLayer>
//!       </Fragment>
//!     </Door>
//!   </FragmentList>
//!   <FragmentBlendList>                   <!-- optional -->
//!     <Blend from="Door" to="MotionMovement">
//!       <Variant from="" to=""><Fragment … /></Variant>
//!     </Blend>
//!   </FragmentBlendList>
//! </AnimDB>
//! ```
//!
//! The model is typed where the format is known and lossless where it
//! is not: unknown elements/attributes are preserved verbatim, numeric
//! fields keep their original text (vanilla writes values like
//! `-0.5900002` and `1.192093e-07` that must round-trip exactly), and
//! GUIDs/tags stay verbatim strings. Parsing is forgiving inside the
//! skeleton — a missing attribute is `None`, never a rejection — so a
//! hand-edited or future-version file still loads.
//!
//! Round-trip stage 3: a parsed database carries its trivia
//! tree when the typed projection accounts for the document
//! (see `xml::trivia::TypedTrivia`), so an edited save patches
//! only the edits into the original bytes — comments, mixed
//! text, interleaved unknowns, declaration encoding, BOM,
//! CRLF and UTF-16 survive, deleted fragments leave their
//! comments in place and moved ones carry theirs; unedited
//! serialize is byte-identical. Forgiving-loader-only shapes
//! fall back to the canonical serializer with stage-1
//! warnings. A merged database inherits the vanilla (else
//! first source) backing, so merge output keeps that
//! source's comments/layout the same way.

use crate::xml::trivia::TypedTrivia;
use crate::xml::{clean_node_owned, XmlNode};

/// One parsed `.adb` document.
#[derive(Debug, Clone, Default)]
pub struct AnimDb {
    /// `FragDef` attribute: fragment-id definition file.
    pub frag_def: Option<String>,
    /// `TagDef` attribute: tag definition file.
    pub tag_def: Option<String>,
    /// Any other root attributes, preserved verbatim.
    pub extra_attrs: Vec<(String, String)>,
    /// Root children in file order.
    pub sections: Vec<AnimDbSection>,
    /// Original document as a trivia tree; `None` on
    /// canonical fallback (forgiving-loader-only shapes, a
    /// model built from a root/default, or a merge with no
    /// trivia-carrying source).
    trivia: Option<TypedTrivia>,
}

/// Semantic equality: same typed model. Original
/// layout/trivia is not identity — an edited database
/// equals its reparse, and a merged one equals vanilla
/// when the merge changed nothing.
impl PartialEq for AnimDb {
    fn eq(&self, other: &Self) -> bool {
        self.frag_def == other.frag_def
            && self.tag_def == other.tag_def
            && self.extra_attrs == other.extra_attrs
            && self.sections == other.sections
    }
}

/// A root child of [`AnimDb`].
#[derive(Debug, Clone, PartialEq)]
pub enum AnimDbSection {
    FragmentList(FragmentList),
    FragmentBlendList(FragmentBlendList),
    SubAdbs(SubAdbs),
    /// Anything else, preserved verbatim.
    Unknown(XmlNode),
}

/// `<FragmentList>`: fragment groups keyed by fragment id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FragmentList {
    pub extra_attrs: Vec<(String, String)>,
    pub groups: Vec<FragmentGroup>,
}

/// `<SubADBs>`: fragment ids delegated to other `.adb` files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubAdbs {
    pub extra_attrs: Vec<(String, String)>,
    pub sub_dbs: Vec<SubAdb>,
    pub extra_children: Vec<XmlNode>,
}

/// One `<SubADB File="…">` with its `<FragmentID Name="…">` list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubAdb {
    pub file: Option<String>,
    pub optional: Option<String>,
    pub extra_attrs: Vec<(String, String)>,
    pub fragment_ids: Vec<String>,
    pub extra_children: Vec<XmlNode>,
}

/// `<FragmentBlendList>`: transitions between fragment ids.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FragmentBlendList {
    pub extra_attrs: Vec<(String, String)>,
    pub blends: Vec<FragmentBlend>,
    pub extra_children: Vec<XmlNode>,
}

/// One fragment-id group: the element tag is the fragment id
/// (`Door`, `HousekeeperMilking`, …), its children are the
/// tag-selected fragment variants.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FragmentGroup {
    pub id: String,
    pub extra_attrs: Vec<(String, String)>,
    pub children: Vec<FragmentGroupChild>,
}

/// A child of a [`FragmentGroup`].
#[derive(Debug, Clone, PartialEq)]
pub enum FragmentGroupChild {
    Fragment(Fragment),
    Unknown(XmlNode),
}

/// One `<Fragment>`: a tag-selected animation variant.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fragment {
    /// `BlendOutDuration`, verbatim.
    pub blend_out_duration: Option<String>,
    /// `GUID`, verbatim.
    pub guid: Option<String>,
    /// `Tags`: `+`-joined tag selection, verbatim.
    pub tags: Option<String>,
    /// `FragTags`: `+`-joined fragment tags, verbatim.
    pub frag_tags: Option<String>,
    /// Blend-variant timing attributes (`selectTime`/`startTime`/
    /// `enterTime`), verbatim.
    pub select_time: Option<String>,
    pub start_time: Option<String>,
    pub enter_time: Option<String>,
    pub extra_attrs: Vec<(String, String)>,
    pub layers: Vec<Layer>,
}

/// A layer inside a [`Fragment`].
#[derive(Debug, Clone, PartialEq)]
pub enum Layer {
    Anim(AnimLayer),
    Proc(ProcLayer),
    Unknown(XmlNode),
}

/// `<AnimLayer>`: blend/animation sequence.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimLayer {
    pub extra_attrs: Vec<(String, String)>,
    pub entries: Vec<AnimEntry>,
}

/// An entry inside an [`AnimLayer`].
#[derive(Debug, Clone, PartialEq)]
pub enum AnimEntry {
    Blend(BlendTiming),
    Animation(Animation),
    Unknown(XmlNode),
}

/// `<ProcLayer>`: blend/procedural sequence.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProcLayer {
    pub extra_attrs: Vec<(String, String)>,
    pub entries: Vec<ProcEntry>,
}

/// An entry inside a [`ProcLayer`].
#[derive(Debug, Clone, PartialEq)]
pub enum ProcEntry {
    Blend(BlendTiming),
    Procedural(Procedural),
    Unknown(XmlNode),
}

/// `<Blend ExitTime StartTime Duration [terminal] />` timing.
/// All values verbatim; use the `*_secs` accessors for numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlendTiming {
    pub exit_time: Option<String>,
    pub start_time: Option<String>,
    pub duration: Option<String>,
    pub terminal: Option<String>,
    pub extra_attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

/// `<Animation name [flags] />`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Animation {
    pub name: String,
    pub flags: Option<String>,
    pub extra_attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

/// `<Procedural type="…">` with its `<ProceduralParams>` children.
/// `kind` is the `type` attribute verbatim and may be empty
/// (vanilla uses that for a no-op layer).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Procedural {
    pub kind: String,
    pub extra_attrs: Vec<(String, String)>,
    /// Whether a `<ProceduralParams>` element was present at all
    /// (empty-type procedurals omit it; others keep it even when
    /// it has no params).
    pub has_params: bool,
    pub params: Vec<ProceduralParam>,
    /// Children other than `<ProceduralParams>`, preserved verbatim.
    pub extra_children: Vec<XmlNode>,
}

/// One `<ProceduralParams>` child, e.g. `<ColliderMode value="…" />`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProceduralParam {
    pub name: String,
    pub value: Option<String>,
    pub extra_attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

/// `<Blend from="…" to="…">` inside `<FragmentBlendList>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FragmentBlend {
    pub from: String,
    pub to: String,
    pub extra_attrs: Vec<(String, String)>,
    pub variants: Vec<BlendVariant>,
    pub extra_children: Vec<XmlNode>,
}

/// `<Variant from="…" to="…" [fromFrag="…"]>` holding blend fragments.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlendVariant {
    pub from: String,
    pub to: String,
    pub from_frag: Option<String>,
    pub extra_attrs: Vec<(String, String)>,
    pub fragments: Vec<Fragment>,
    pub extra_children: Vec<XmlNode>,
}

/// Unknown subtrees keep their structure/attrs/text, but
/// whitespace-only text is indentation, not content — dropping it
/// makes parse→serialize→parse an identity.
fn take_attr(attrs: &mut Vec<(String, String)>, name: &str) -> Option<String> {
    let pos = attrs.iter().position(|(n, _)| n == name)?;
    Some(attrs.remove(pos).1)
}

// Test-only since the Fragment accessors using these were
// removed as dead API; the parse assertions still use them.
#[cfg(test)]
fn parse_number(raw: Option<&str>) -> Option<f64> {
    raw.and_then(|v| v.trim().parse().ok())
}

#[cfg(test)]
fn split_tags(raw: Option<&str>) -> Vec<&str> {
    raw.map_or_else(Vec::new, |tags| {
        tags.split('+').filter(|t| !t.is_empty()).collect()
    })
}

impl AnimDb {
    /// Parse `.adb` bytes. `None` when the XML is malformed or the
    /// root is not `<AnimDB>`.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut db = Self::from_root_owned(crate::xml::parse(bytes)?)?;
        db.trivia = TypedTrivia::parse_bytes(bytes, db.to_node());
        Some(db)
    }

    /// Parse `.adb` text; see [`Self::parse`].
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let mut db = Self::from_root_owned(crate::xml::parse_str(text)?)?;
        db.trivia = TypedTrivia::parse_str(text, db.to_node());
        Some(db)
    }

    /// Text-editor parse: detailed errors (line/column),
    /// wrong-root named, lossy shapes as warnings.
    pub fn parse_str_detailed(
        text: &str,
    ) -> Result<(Self, Vec<String>), crate::xml::XmlParseError> {
        let (mut db, mut warnings) =
            crate::xml::parse_typed_detailed_owned(text, "AnimDB", Self::from_root_owned)?;
        db.trivia = TypedTrivia::parse_str(text, db.to_node());
        if db.preserves_trivia() {
            warnings.clear();
        }
        Ok((db, warnings))
    }

    /// Build from an already-parsed XML root (clones it;
    /// prefer [`Self::from_root_owned`] when the root is
    /// freshly parsed and disposable).
    #[must_use]
    pub fn from_root(root: &XmlNode) -> Option<Self> {
        Self::from_root_owned(root.clone())
    }

    /// Build consuming an already-parsed XML root: tags,
    /// attributes and unknown subtrees move into the
    /// model instead of cloning.
    #[must_use]
    pub fn from_root_owned(root: XmlNode) -> Option<Self> {
        if root.tag != "AnimDB" {
            return None;
        }
        let mut attrs = root.attrs;
        Some(AnimDb {
            frag_def: take_attr(&mut attrs, "FragDef"),
            tag_def: take_attr(&mut attrs, "TagDef"),
            extra_attrs: attrs,
            sections: root.children.into_iter().map(section_from_node).collect(),
            trivia: None,
        })
    }

    /// All fragment groups across every `<FragmentList>` section.
    pub fn groups(&self) -> impl Iterator<Item = &FragmentGroup> {
        self.sections.iter().flat_map(|section| match section {
            AnimDbSection::FragmentList(list) => list.groups.iter(),
            _ => [].iter(),
        })
    }

    /// All fragment blends across every `<FragmentBlendList>` section.
    pub fn blends(&self) -> impl Iterator<Item = &FragmentBlend> {
        self.sections.iter().flat_map(|section| match section {
            AnimDbSection::FragmentBlendList(list) => list.blends.iter(),
            _ => [].iter(),
        })
    }

    /// [`Self::fragment_count`] from a borrowed root:
    /// scan counting built the whole typed model just to
    /// count. `None` for a wrong root, exactly like
    /// [`Self::from_root`].
    #[must_use]
    pub fn fragment_count_in_root(root: &XmlNode) -> Option<usize> {
        if root.tag != "AnimDB" {
            return None;
        }
        let mut count = 0usize;
        for section in &root.children {
            match section.tag.as_str() {
                "FragmentList" => {
                    count += section
                        .children
                        .iter()
                        .flat_map(|group| group.children.iter())
                        .filter(|child| child.tag == "Fragment")
                        .count();
                }
                "FragmentBlendList" => {
                    count += section
                        .children
                        .iter()
                        .filter(|blend| blend.tag == "Blend")
                        .flat_map(|blend| blend.children.iter())
                        .filter(|variant| variant.tag == "Variant")
                        .flat_map(|variant| variant.children.iter())
                        .filter(|child| child.tag == "Fragment")
                        .count();
                }
                _ => {}
            }
        }
        Some(count)
    }

    /// Total fragments: group variants plus blend-variant fragments.
    #[must_use]
    pub fn fragment_count(&self) -> usize {
        let grouped: usize = self.groups().map(|g| g.fragments().count()).sum();
        let blended: usize = self
            .blends()
            .flat_map(|b| b.variants.iter())
            .map(|v| v.fragments.len())
            .sum();
        grouped + blended
    }

    /// Every animation name referenced by any fragment, in file
    /// order (duplicates kept; empty names skipped). Iterator,
    /// not a Vec: the detail pane counts these per frame and
    /// search matching only needs `any`.
    pub fn animation_names(&self) -> impl Iterator<Item = &str> {
        fn names(fragment: &Fragment) -> impl Iterator<Item = &str> {
            fragment.layers.iter().flat_map(|layer| {
                let entries: &[AnimEntry] = match layer {
                    Layer::Anim(layer) => &layer.entries,
                    Layer::Proc(_) | Layer::Unknown(_) => &[],
                };
                entries.iter().filter_map(|entry| match entry {
                    AnimEntry::Animation(animation) if !animation.name.is_empty() => {
                        Some(animation.name.as_str())
                    }
                    _ => None,
                })
            })
        }
        self.groups()
            .flat_map(FragmentGroup::fragments)
            .chain(
                self.blends()
                    .flat_map(|blend| blend.variants.iter())
                    .flat_map(|variant| variant.fragments.iter()),
            )
            .flat_map(names)
    }

    /// Whether an edited save preserves the original
    /// document's trivia instead of reserializing canonically.
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }

    /// Adopt another database's trivia backing (merge:
    /// the merged model serializes by diff-syncing into
    /// the vanilla/first source document, so its comments
    /// and layout survive, deleted entries leave their
    /// comments in place, moved entries carry theirs and
    /// inserted entries render canonically in position).
    /// A source without trivia leaves this database on the
    /// canonical serializer.
    pub fn inherit_trivia(&mut self, source: &Self) {
        self.trivia.clone_from(&source.trivia);
    }

    /// [`Self::inherit_trivia`] plus insertion grafts:
    /// fragments this (merged) database inserts relative
    /// to `base` carry their attached comments from the
    /// non-base `sources` into the render. Returns how
    /// many comment/PI nodes were carried (provenance).
    pub fn inherit_trivia_grafted(&mut self, base: &Self, sources: &[&Self]) -> usize {
        self.inherit_trivia(base);
        let Some(base_trivia) = &base.trivia else {
            return 0;
        };
        let Some(baseline) = base_trivia.baseline() else {
            return 0;
        };
        let source_parts: Vec<(&crate::xml::trivia::TriviaDoc, &XmlNode)> = sources
            .iter()
            .filter_map(|source| {
                source
                    .trivia
                    .as_ref()
                    .and_then(|t| t.baseline().map(|b| (t.doc(), b)))
            })
            .collect();
        if source_parts.is_empty() {
            return 0;
        }
        let grafts =
            crate::xml::trivia::collect_insertion_grafts(baseline, &self.to_node(), &source_parts);
        let comments = grafts.iter().map(|graft| graft.comments).sum();
        if let Some(trivia) = &mut self.trivia {
            trivia.set_grafts(grafts);
        }
        comments
    }

    /// The typed projection as an [`XmlNode`] tree, in the
    /// canonical serializer's order (known attributes
    /// first, typed children then extra children).
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        db_to_node(self)
    }

    /// Serialize: through the trivia tree when it carries
    /// the document (unedited = original bytes, edited =
    /// edits patched into the original layout/encoding),
    /// else the vanilla canonical layout (`us-ascii`
    /// declaration, tab indentation, self-closing leaves).
    /// Semantic round-trip either way:
    /// `AnimDb::parse_str(&db.serialize()) == Some(db)`.
    #[must_use]
    pub fn serialize(&self) -> String {
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
        self.serialize_canonical()
    }

    /// Bytes an edited save/clone/merge writes: the trivia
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
        self.trivia.as_ref()?.render_lazy(
            |node| db_eq_node(self, node),
            || self.to_node(),
            |text| {
                crate::xml::parse_str(text)
                    .and_then(Self::from_root_owned)
                    .is_some_and(|again| again == *self)
            },
        )
    }

    fn serialize_canonical(&self) -> String {
        // Reserve from fragment count (real databases run
        // ~500-800 bytes/fragment serialized) instead of
        // regrowing a multi-MB string logarithmically.
        let mut out = String::with_capacity(64 + self.fragment_count() * 512);
        out.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
        render_db(&mut crate::xml::XmlWriter::tab(&mut out, true), self, 0);
        out.push('\n');
        out
    }
}

impl FragmentGroup {
    /// The group's fragment variants (unknown children skipped).
    pub fn fragments(&self) -> impl Iterator<Item = &Fragment> {
        self.children.iter().filter_map(|child| match child {
            FragmentGroupChild::Fragment(fragment) => Some(fragment),
            FragmentGroupChild::Unknown(_) => None,
        })
    }
}

fn section_from_node(node: XmlNode) -> AnimDbSection {
    match node.tag.as_str() {
        "FragmentList" => AnimDbSection::FragmentList(FragmentList {
            extra_attrs: node.attrs,
            groups: node.children.into_iter().map(group_from_node).collect(),
        }),
        "FragmentBlendList" => {
            let mut blends = Vec::new();
            let mut extra_children = Vec::new();
            for child in node.children {
                if child.tag == "Blend" {
                    blends.push(blend_from_node(child));
                } else {
                    extra_children.push(clean_node_owned(child));
                }
            }
            AnimDbSection::FragmentBlendList(FragmentBlendList {
                extra_attrs: node.attrs,
                blends,
                extra_children,
            })
        }
        "SubADBs" => {
            let mut sub_dbs = Vec::new();
            let mut extra_children = Vec::new();
            for child in node.children {
                if child.tag == "SubADB" {
                    let mut attrs = child.attrs;
                    let file = take_attr(&mut attrs, "File");
                    let optional = take_attr(&mut attrs, "Optional");
                    let mut fragment_ids = Vec::new();
                    let mut sub_extra = Vec::new();
                    for grandchild in child.children {
                        if grandchild.tag == "FragmentID"
                            && grandchild.attrs.len() == 1
                            && grandchild.attrs[0].0 == "Name"
                            && grandchild.children.is_empty()
                        {
                            fragment_ids.push(
                                grandchild
                                    .attrs
                                    .into_iter()
                                    .next()
                                    .expect("one attr checked")
                                    .1,
                            );
                        } else {
                            sub_extra.push(clean_node_owned(grandchild));
                        }
                    }
                    sub_dbs.push(SubAdb {
                        file,
                        optional,
                        extra_attrs: attrs,
                        fragment_ids,
                        extra_children: sub_extra,
                    });
                } else {
                    extra_children.push(clean_node_owned(child));
                }
            }
            AnimDbSection::SubAdbs(SubAdbs {
                extra_attrs: node.attrs,
                sub_dbs,
                extra_children,
            })
        }
        _ => AnimDbSection::Unknown(clean_node_owned(node)),
    }
}

fn group_from_node(node: XmlNode) -> FragmentGroup {
    FragmentGroup {
        id: node.tag,
        extra_attrs: node.attrs,
        children: node
            .children
            .into_iter()
            .map(|child| {
                if child.tag == "Fragment" {
                    FragmentGroupChild::Fragment(fragment_from_node(child))
                } else {
                    FragmentGroupChild::Unknown(clean_node_owned(child))
                }
            })
            .collect(),
    }
}

fn fragment_from_node(node: XmlNode) -> Fragment {
    let mut attrs = node.attrs;
    Fragment {
        blend_out_duration: take_attr(&mut attrs, "BlendOutDuration"),
        guid: take_attr(&mut attrs, "GUID"),
        tags: take_attr(&mut attrs, "Tags"),
        frag_tags: take_attr(&mut attrs, "FragTags"),
        select_time: take_attr(&mut attrs, "selectTime"),
        start_time: take_attr(&mut attrs, "startTime"),
        enter_time: take_attr(&mut attrs, "enterTime"),
        extra_attrs: attrs,
        layers: node.children.into_iter().map(layer_from_node).collect(),
    }
}

fn layer_from_node(node: XmlNode) -> Layer {
    match node.tag.as_str() {
        "AnimLayer" => Layer::Anim(AnimLayer {
            extra_attrs: node.attrs,
            entries: node
                .children
                .into_iter()
                .map(|child| match child.tag.as_str() {
                    "Blend" => AnimEntry::Blend(blend_timing_from_node(child)),
                    "Animation" => AnimEntry::Animation(animation_from_node(child)),
                    _ => AnimEntry::Unknown(clean_node_owned(child)),
                })
                .collect(),
        }),
        "ProcLayer" => Layer::Proc(ProcLayer {
            extra_attrs: node.attrs,
            entries: node
                .children
                .into_iter()
                .map(|child| match child.tag.as_str() {
                    "Blend" => ProcEntry::Blend(blend_timing_from_node(child)),
                    "Procedural" => ProcEntry::Procedural(procedural_from_node(child)),
                    _ => ProcEntry::Unknown(clean_node_owned(child)),
                })
                .collect(),
        }),
        _ => Layer::Unknown(clean_node_owned(node)),
    }
}

fn blend_timing_from_node(node: XmlNode) -> BlendTiming {
    let mut attrs = node.attrs;
    BlendTiming {
        exit_time: take_attr(&mut attrs, "ExitTime"),
        start_time: take_attr(&mut attrs, "StartTime"),
        duration: take_attr(&mut attrs, "Duration"),
        terminal: take_attr(&mut attrs, "terminal"),
        extra_attrs: attrs,
        children: node.children.into_iter().map(clean_node_owned).collect(),
    }
}

fn animation_from_node(node: XmlNode) -> Animation {
    let mut attrs = node.attrs;
    Animation {
        name: take_attr(&mut attrs, "name").unwrap_or_default(),
        flags: take_attr(&mut attrs, "flags"),
        extra_attrs: attrs,
        children: node.children.into_iter().map(clean_node_owned).collect(),
    }
}

fn procedural_from_node(node: XmlNode) -> Procedural {
    let mut attrs = node.attrs;
    let kind = take_attr(&mut attrs, "type").unwrap_or_default();
    let mut has_params = false;
    let mut params = Vec::new();
    let mut extra_children = Vec::new();
    for child in node.children {
        if child.tag == "ProceduralParams" && !has_params {
            has_params = true;
            params = child.children.into_iter().map(param_from_node).collect();
        } else {
            extra_children.push(clean_node_owned(child));
        }
    }
    Procedural {
        kind,
        extra_attrs: attrs,
        has_params,
        params,
        extra_children,
    }
}

fn param_from_node(node: XmlNode) -> ProceduralParam {
    let mut attrs = node.attrs;
    ProceduralParam {
        name: node.tag,
        value: take_attr(&mut attrs, "value"),
        extra_attrs: attrs,
        children: node.children.into_iter().map(clean_node_owned).collect(),
    }
}

fn blend_from_node(node: XmlNode) -> FragmentBlend {
    let mut attrs = node.attrs;
    let from = take_attr(&mut attrs, "from").unwrap_or_default();
    let to = take_attr(&mut attrs, "to").unwrap_or_default();
    let mut variants = Vec::new();
    let mut extra_children = Vec::new();
    for child in node.children {
        if child.tag == "Variant" {
            variants.push(variant_from_node(child));
        } else {
            extra_children.push(clean_node_owned(child));
        }
    }
    FragmentBlend {
        from,
        to,
        extra_attrs: attrs,
        variants,
        extra_children,
    }
}

fn variant_from_node(node: XmlNode) -> BlendVariant {
    let mut attrs = node.attrs;
    let from = take_attr(&mut attrs, "from").unwrap_or_default();
    let to = take_attr(&mut attrs, "to").unwrap_or_default();
    let from_frag = take_attr(&mut attrs, "fromFrag");
    let mut fragments = Vec::new();
    let mut extra_children = Vec::new();
    for child in node.children {
        if child.tag == "Fragment" {
            fragments.push(fragment_from_node(child));
        } else {
            extra_children.push(clean_node_owned(child));
        }
    }
    BlendVariant {
        from,
        to,
        from_frag,
        extra_attrs: attrs,
        fragments,
        extra_children,
    }
}

fn node(
    tag: &str,
    known: &[(&str, Option<&str>)],
    extra: &[(String, String)],
    children: Vec<XmlNode>,
) -> XmlNode {
    XmlNode {
        tag: tag.to_owned(),
        attrs: known
            .iter()
            .filter_map(|(name, value)| value.map(|v| ((*name).to_owned(), v.to_owned())))
            .chain(extra.iter().cloned())
            .collect(),
        children,
        text: String::new(),
    }
}

/// Typed projection of a database, in canonical render
/// order (see [`AnimDb::to_node`]).
fn db_to_node(db: &AnimDb) -> XmlNode {
    node(
        "AnimDB",
        &[
            ("FragDef", db.frag_def.as_deref()),
            ("TagDef", db.tag_def.as_deref()),
        ],
        &db.extra_attrs,
        db.sections.iter().map(section_to_node).collect(),
    )
}

fn section_to_node(section: &AnimDbSection) -> XmlNode {
    match section {
        AnimDbSection::FragmentList(list) => node(
            "FragmentList",
            &[],
            &list.extra_attrs,
            list.groups.iter().map(group_to_node).collect(),
        ),
        AnimDbSection::FragmentBlendList(list) => {
            let mut children: Vec<XmlNode> = list.blends.iter().map(blend_to_node).collect();
            children.extend(list.extra_children.iter().cloned());
            node("FragmentBlendList", &[], &list.extra_attrs, children)
        }
        AnimDbSection::SubAdbs(list) => {
            let mut children: Vec<XmlNode> = list
                .sub_dbs
                .iter()
                .map(|sub| {
                    let mut sub_children: Vec<XmlNode> = sub
                        .fragment_ids
                        .iter()
                        .map(|name| node("FragmentID", &[("Name", Some(name))], &[], Vec::new()))
                        .collect();
                    sub_children.extend(sub.extra_children.iter().cloned());
                    node(
                        "SubADB",
                        &[
                            ("File", sub.file.as_deref()),
                            ("Optional", sub.optional.as_deref()),
                        ],
                        &sub.extra_attrs,
                        sub_children,
                    )
                })
                .collect();
            children.extend(list.extra_children.iter().cloned());
            node("SubADBs", &[], &list.extra_attrs, children)
        }
        AnimDbSection::Unknown(node) => node.clone(),
    }
}

fn group_to_node(group: &FragmentGroup) -> XmlNode {
    node(
        &group.id,
        &[],
        &group.extra_attrs,
        group
            .children
            .iter()
            .map(|child| match child {
                FragmentGroupChild::Fragment(fragment) => fragment_to_node(fragment),
                FragmentGroupChild::Unknown(node) => node.clone(),
            })
            .collect(),
    )
}

fn fragment_to_node(fragment: &Fragment) -> XmlNode {
    node(
        "Fragment",
        &[
            ("BlendOutDuration", fragment.blend_out_duration.as_deref()),
            ("GUID", fragment.guid.as_deref()),
            ("Tags", fragment.tags.as_deref()),
            ("FragTags", fragment.frag_tags.as_deref()),
            ("selectTime", fragment.select_time.as_deref()),
            ("startTime", fragment.start_time.as_deref()),
            ("enterTime", fragment.enter_time.as_deref()),
        ],
        &fragment.extra_attrs,
        fragment.layers.iter().map(layer_to_node).collect(),
    )
}

fn layer_to_node(layer: &Layer) -> XmlNode {
    match layer {
        Layer::Anim(layer) => node(
            "AnimLayer",
            &[],
            &layer.extra_attrs,
            layer
                .entries
                .iter()
                .map(|entry| match entry {
                    AnimEntry::Blend(blend) => blend_timing_to_node(blend),
                    AnimEntry::Animation(animation) => node(
                        "Animation",
                        &[
                            ("name", Some(animation.name.as_str())),
                            ("flags", animation.flags.as_deref()),
                        ],
                        &animation.extra_attrs,
                        animation.children.clone(),
                    ),
                    AnimEntry::Unknown(node) => node.clone(),
                })
                .collect(),
        ),
        Layer::Proc(layer) => node(
            "ProcLayer",
            &[],
            &layer.extra_attrs,
            layer
                .entries
                .iter()
                .map(|entry| match entry {
                    ProcEntry::Blend(blend) => blend_timing_to_node(blend),
                    ProcEntry::Procedural(procedural) => procedural_to_node(procedural),
                    ProcEntry::Unknown(node) => node.clone(),
                })
                .collect(),
        ),
        Layer::Unknown(node) => node.clone(),
    }
}

fn blend_timing_to_node(blend: &BlendTiming) -> XmlNode {
    node(
        "Blend",
        &[
            ("ExitTime", blend.exit_time.as_deref()),
            ("StartTime", blend.start_time.as_deref()),
            ("Duration", blend.duration.as_deref()),
            ("terminal", blend.terminal.as_deref()),
        ],
        &blend.extra_attrs,
        blend.children.clone(),
    )
}

fn procedural_to_node(procedural: &Procedural) -> XmlNode {
    let mut children = Vec::new();
    if procedural.has_params {
        children.push(node(
            "ProceduralParams",
            &[],
            &[],
            procedural
                .params
                .iter()
                .map(|param| {
                    node(
                        &param.name,
                        &[("value", param.value.as_deref())],
                        &param.extra_attrs,
                        param.children.clone(),
                    )
                })
                .collect(),
        ));
    }
    children.extend(procedural.extra_children.iter().cloned());
    node(
        "Procedural",
        &[("type", Some(procedural.kind.as_str()))],
        &procedural.extra_attrs,
        children,
    )
}

fn blend_to_node(blend: &FragmentBlend) -> XmlNode {
    let mut children: Vec<XmlNode> = blend
        .variants
        .iter()
        .map(|variant| {
            let mut variant_children: Vec<XmlNode> =
                variant.fragments.iter().map(fragment_to_node).collect();
            variant_children.extend(variant.extra_children.iter().cloned());
            node(
                "Variant",
                &[
                    ("from", Some(variant.from.as_str())),
                    ("to", Some(variant.to.as_str())),
                    ("fromFrag", variant.from_frag.as_deref()),
                ],
                &variant.extra_attrs,
                variant_children,
            )
        })
        .collect();
    children.extend(blend.extra_children.iter().cloned());
    node(
        "Blend",
        &[
            ("from", Some(blend.from.as_str())),
            ("to", Some(blend.to.as_str())),
        ],
        &blend.extra_attrs,
        children,
    )
}

/// Allocation-free typed-model vs projection equality
/// (unedited/cache-hit serialize check; see material's
/// `material_eq_node` for why).
fn attrs_eq_node(
    known: &[(&str, Option<&str>)],
    extra: &[(String, String)],
    node: &XmlNode,
) -> bool {
    let known_count = known.iter().filter(|(_, value)| value.is_some()).count();
    node.attrs.len() == known_count + extra.len()
        && known
            .iter()
            .filter_map(|(name, value)| value.map(|v| (*name, v)))
            .chain(extra.iter().map(|(n, v)| (n.as_str(), v.as_str())))
            .zip(&node.attrs)
            .all(|((name, value), (node_name, node_value))| {
                name == node_name && value == node_value
            })
}

fn node_eq(
    tag: &str,
    known: &[(&str, Option<&str>)],
    extra: &[(String, String)],
    node: &XmlNode,
) -> bool {
    node.tag == tag && node.text.is_empty() && attrs_eq_node(known, extra, node)
}

fn db_eq_node(db: &AnimDb, node: &XmlNode) -> bool {
    node_eq(
        "AnimDB",
        &[
            ("FragDef", db.frag_def.as_deref()),
            ("TagDef", db.tag_def.as_deref()),
        ],
        &db.extra_attrs,
        node,
    ) && node.children.len() == db.sections.len()
        && db
            .sections
            .iter()
            .zip(&node.children)
            .all(|(section, node)| section_eq_node(section, node))
}

fn section_eq_node(section: &AnimDbSection, node: &XmlNode) -> bool {
    match section {
        AnimDbSection::FragmentList(list) => {
            node_eq("FragmentList", &[], &list.extra_attrs, node)
                && node.children.len() == list.groups.len()
                && list
                    .groups
                    .iter()
                    .zip(&node.children)
                    .all(|(group, node)| group_eq_node(group, node))
        }
        AnimDbSection::FragmentBlendList(list) => {
            node_eq("FragmentBlendList", &[], &list.extra_attrs, node)
                && node.children.len() == list.blends.len() + list.extra_children.len()
                && list
                    .blends
                    .iter()
                    .zip(&node.children)
                    .all(|(blend, node)| blend_eq_node(blend, node))
                && node.children[list.blends.len()..] == list.extra_children[..]
        }
        AnimDbSection::SubAdbs(list) => {
            node_eq("SubADBs", &[], &list.extra_attrs, node)
                && node.children.len() == list.sub_dbs.len() + list.extra_children.len()
                && list.sub_dbs.iter().zip(&node.children).all(|(sub, node)| {
                    node_eq(
                        "SubADB",
                        &[
                            ("File", sub.file.as_deref()),
                            ("Optional", sub.optional.as_deref()),
                        ],
                        &sub.extra_attrs,
                        node,
                    ) && node.children.len() == sub.fragment_ids.len() + sub.extra_children.len()
                        && sub
                            .fragment_ids
                            .iter()
                            .zip(&node.children)
                            .all(|(name, node)| {
                                node_eq("FragmentID", &[("Name", Some(name))], &[], node)
                                    && node.children.is_empty()
                            })
                        && node.children[sub.fragment_ids.len()..] == sub.extra_children[..]
                })
                && node.children[list.sub_dbs.len()..] == list.extra_children[..]
        }
        AnimDbSection::Unknown(unknown) => unknown == node,
    }
}

fn group_eq_node(group: &FragmentGroup, node: &XmlNode) -> bool {
    node_eq(&group.id, &[], &group.extra_attrs, node)
        && node.children.len() == group.children.len()
        && group
            .children
            .iter()
            .zip(&node.children)
            .all(|(child, node)| match child {
                FragmentGroupChild::Fragment(fragment) => fragment_eq_node(fragment, node),
                FragmentGroupChild::Unknown(unknown) => unknown == node,
            })
}

fn fragment_eq_node(fragment: &Fragment, node: &XmlNode) -> bool {
    node_eq(
        "Fragment",
        &[
            ("BlendOutDuration", fragment.blend_out_duration.as_deref()),
            ("GUID", fragment.guid.as_deref()),
            ("Tags", fragment.tags.as_deref()),
            ("FragTags", fragment.frag_tags.as_deref()),
            ("selectTime", fragment.select_time.as_deref()),
            ("startTime", fragment.start_time.as_deref()),
            ("enterTime", fragment.enter_time.as_deref()),
        ],
        &fragment.extra_attrs,
        node,
    ) && node.children.len() == fragment.layers.len()
        && fragment
            .layers
            .iter()
            .zip(&node.children)
            .all(|(layer, node)| layer_eq_node(layer, node))
}

fn layer_eq_node(layer: &Layer, node: &XmlNode) -> bool {
    match layer {
        Layer::Anim(layer) => {
            node_eq("AnimLayer", &[], &layer.extra_attrs, node)
                && node.children.len() == layer.entries.len()
                && layer
                    .entries
                    .iter()
                    .zip(&node.children)
                    .all(|(entry, node)| match entry {
                        AnimEntry::Blend(blend) => blend_timing_eq_node(blend, node),
                        AnimEntry::Animation(animation) => {
                            node_eq(
                                "Animation",
                                &[
                                    ("name", Some(animation.name.as_str())),
                                    ("flags", animation.flags.as_deref()),
                                ],
                                &animation.extra_attrs,
                                node,
                            ) && node.children == animation.children
                        }
                        AnimEntry::Unknown(unknown) => unknown == node,
                    })
        }
        Layer::Proc(layer) => {
            node_eq("ProcLayer", &[], &layer.extra_attrs, node)
                && node.children.len() == layer.entries.len()
                && layer
                    .entries
                    .iter()
                    .zip(&node.children)
                    .all(|(entry, node)| match entry {
                        ProcEntry::Blend(blend) => blend_timing_eq_node(blend, node),
                        ProcEntry::Procedural(procedural) => procedural_eq_node(procedural, node),
                        ProcEntry::Unknown(unknown) => unknown == node,
                    })
        }
        Layer::Unknown(unknown) => unknown == node,
    }
}

fn blend_timing_eq_node(blend: &BlendTiming, node: &XmlNode) -> bool {
    node_eq(
        "Blend",
        &[
            ("ExitTime", blend.exit_time.as_deref()),
            ("StartTime", blend.start_time.as_deref()),
            ("Duration", blend.duration.as_deref()),
            ("terminal", blend.terminal.as_deref()),
        ],
        &blend.extra_attrs,
        node,
    ) && node.children == blend.children
}

fn procedural_eq_node(procedural: &Procedural, node: &XmlNode) -> bool {
    if !node_eq(
        "Procedural",
        &[("type", Some(procedural.kind.as_str()))],
        &procedural.extra_attrs,
        node,
    ) {
        return false;
    }
    let typed = usize::from(procedural.has_params);
    if node.children.len() != typed + procedural.extra_children.len() {
        return false;
    }
    if procedural.has_params {
        let params = &node.children[0];
        if !node_eq("ProceduralParams", &[], &[], params)
            || params.children.len() != procedural.params.len()
            || !procedural
                .params
                .iter()
                .zip(&params.children)
                .all(|(param, node)| {
                    node_eq(
                        &param.name,
                        &[("value", param.value.as_deref())],
                        &param.extra_attrs,
                        node,
                    ) && node.children == param.children
                })
        {
            return false;
        }
    }
    node.children[typed..] == procedural.extra_children[..]
}

fn blend_eq_node(blend: &FragmentBlend, node: &XmlNode) -> bool {
    node_eq(
        "Blend",
        &[
            ("from", Some(blend.from.as_str())),
            ("to", Some(blend.to.as_str())),
        ],
        &blend.extra_attrs,
        node,
    ) && node.children.len() == blend.variants.len() + blend.extra_children.len()
        && blend
            .variants
            .iter()
            .zip(&node.children)
            .all(|(variant, node)| {
                node_eq(
                    "Variant",
                    &[
                        ("from", Some(variant.from.as_str())),
                        ("to", Some(variant.to.as_str())),
                        ("fromFrag", variant.from_frag.as_deref()),
                    ],
                    &variant.extra_attrs,
                    node,
                ) && node.children.len() == variant.fragments.len() + variant.extra_children.len()
                    && variant
                        .fragments
                        .iter()
                        .zip(&node.children)
                        .all(|(fragment, node)| fragment_eq_node(fragment, node))
                    && node.children[variant.fragments.len()..] == variant.extra_children[..]
            })
        && node.children[blend.variants.len()..] == blend.extra_children[..]
}

/// Direct typed rendering for `serialize` (no deep-cloned
/// `XmlNode` tree — that was ~84% of serialize time at
/// scale), including known-attrs-first and
/// extra-children-after-typed order.
fn known_attrs<'a>(
    known: &'a [(&'a str, Option<&'a str>)],
    extra: &'a [(String, String)],
) -> impl Iterator<Item = (&'a str, &'a str)> {
    known
        .iter()
        .filter_map(|(name, value)| value.map(|v| (*name, v)))
        .chain(extra.iter().map(|(n, v)| (n.as_str(), v.as_str())))
}

fn render_db(w: &mut crate::xml::XmlWriter<'_>, db: &AnimDb, depth: usize) {
    w.element(
        depth,
        "AnimDB",
        known_attrs(
            &[
                ("FragDef", db.frag_def.as_deref()),
                ("TagDef", db.tag_def.as_deref()),
            ],
            &db.extra_attrs,
        ),
        "",
        !db.sections.is_empty(),
        |w| {
            for section in &db.sections {
                render_section(w, section, depth + 1);
                w.newline();
            }
        },
    );
}

fn render_section(w: &mut crate::xml::XmlWriter<'_>, section: &AnimDbSection, depth: usize) {
    match section {
        AnimDbSection::FragmentList(list) => w.element(
            depth,
            "FragmentList",
            known_attrs(&[], &list.extra_attrs),
            "",
            !list.groups.is_empty(),
            |w| {
                for group in &list.groups {
                    render_group(w, group, depth + 1);
                    w.newline();
                }
            },
        ),
        AnimDbSection::FragmentBlendList(list) => w.element(
            depth,
            "FragmentBlendList",
            known_attrs(&[], &list.extra_attrs),
            "",
            !list.blends.is_empty() || !list.extra_children.is_empty(),
            |w| {
                for blend in &list.blends {
                    render_blend(w, blend, depth + 1);
                    w.newline();
                }
                w.nodes(&list.extra_children, depth + 1);
            },
        ),
        AnimDbSection::SubAdbs(list) => w.element(
            depth,
            "SubADBs",
            known_attrs(&[], &list.extra_attrs),
            "",
            !list.sub_dbs.is_empty() || !list.extra_children.is_empty(),
            |w| {
                for sub in &list.sub_dbs {
                    w.element(
                        depth + 1,
                        "SubADB",
                        known_attrs(
                            &[
                                ("File", sub.file.as_deref()),
                                ("Optional", sub.optional.as_deref()),
                            ],
                            &sub.extra_attrs,
                        ),
                        "",
                        !sub.fragment_ids.is_empty() || !sub.extra_children.is_empty(),
                        |w| {
                            for name in &sub.fragment_ids {
                                w.element(
                                    depth + 2,
                                    "FragmentID",
                                    [("Name", name.as_str())],
                                    "",
                                    false,
                                    |_| {},
                                );
                                w.newline();
                            }
                            w.nodes(&sub.extra_children, depth + 2);
                        },
                    );
                    w.newline();
                }
                w.nodes(&list.extra_children, depth + 1);
            },
        ),
        AnimDbSection::Unknown(node) => w.node(node, depth),
    }
}

fn render_group(w: &mut crate::xml::XmlWriter<'_>, group: &FragmentGroup, depth: usize) {
    w.element(
        depth,
        &group.id,
        known_attrs(&[], &group.extra_attrs),
        "",
        !group.children.is_empty(),
        |w| {
            for child in &group.children {
                match child {
                    FragmentGroupChild::Fragment(fragment) => {
                        render_fragment(w, fragment, depth + 1);
                    }
                    FragmentGroupChild::Unknown(node) => w.node(node, depth + 1),
                }
                w.newline();
            }
        },
    );
}

fn render_fragment(w: &mut crate::xml::XmlWriter<'_>, fragment: &Fragment, depth: usize) {
    w.element(
        depth,
        "Fragment",
        known_attrs(
            &[
                ("BlendOutDuration", fragment.blend_out_duration.as_deref()),
                ("GUID", fragment.guid.as_deref()),
                ("Tags", fragment.tags.as_deref()),
                ("FragTags", fragment.frag_tags.as_deref()),
                ("selectTime", fragment.select_time.as_deref()),
                ("startTime", fragment.start_time.as_deref()),
                ("enterTime", fragment.enter_time.as_deref()),
            ],
            &fragment.extra_attrs,
        ),
        "",
        !fragment.layers.is_empty(),
        |w| {
            for layer in &fragment.layers {
                render_layer(w, layer, depth + 1);
                w.newline();
            }
        },
    );
}

fn render_layer(w: &mut crate::xml::XmlWriter<'_>, layer: &Layer, depth: usize) {
    match layer {
        Layer::Anim(layer) => w.element(
            depth,
            "AnimLayer",
            known_attrs(&[], &layer.extra_attrs),
            "",
            !layer.entries.is_empty(),
            |w| {
                for entry in &layer.entries {
                    match entry {
                        AnimEntry::Blend(blend) => render_blend_timing(w, blend, depth + 1),
                        AnimEntry::Animation(animation) => {
                            render_animation(w, animation, depth + 1);
                        }
                        AnimEntry::Unknown(node) => w.node(node, depth + 1),
                    }
                    w.newline();
                }
            },
        ),
        Layer::Proc(layer) => w.element(
            depth,
            "ProcLayer",
            known_attrs(&[], &layer.extra_attrs),
            "",
            !layer.entries.is_empty(),
            |w| {
                for entry in &layer.entries {
                    match entry {
                        ProcEntry::Blend(blend) => render_blend_timing(w, blend, depth + 1),
                        ProcEntry::Procedural(procedural) => {
                            render_procedural(w, procedural, depth + 1);
                        }
                        ProcEntry::Unknown(node) => w.node(node, depth + 1),
                    }
                    w.newline();
                }
            },
        ),
        Layer::Unknown(node) => w.node(node, depth),
    }
}

fn render_blend_timing(w: &mut crate::xml::XmlWriter<'_>, blend: &BlendTiming, depth: usize) {
    w.element(
        depth,
        "Blend",
        known_attrs(
            &[
                ("ExitTime", blend.exit_time.as_deref()),
                ("StartTime", blend.start_time.as_deref()),
                ("Duration", blend.duration.as_deref()),
                ("terminal", blend.terminal.as_deref()),
            ],
            &blend.extra_attrs,
        ),
        "",
        !blend.children.is_empty(),
        |w| w.nodes(&blend.children, depth + 1),
    );
}

fn render_animation(w: &mut crate::xml::XmlWriter<'_>, animation: &Animation, depth: usize) {
    w.element(
        depth,
        "Animation",
        known_attrs(
            &[
                ("name", Some(animation.name.as_str())),
                ("flags", animation.flags.as_deref()),
            ],
            &animation.extra_attrs,
        ),
        "",
        !animation.children.is_empty(),
        |w| w.nodes(&animation.children, depth + 1),
    );
}

fn render_procedural(w: &mut crate::xml::XmlWriter<'_>, procedural: &Procedural, depth: usize) {
    w.element(
        depth,
        "Procedural",
        known_attrs(
            &[("type", Some(procedural.kind.as_str()))],
            &procedural.extra_attrs,
        ),
        "",
        procedural.has_params || !procedural.extra_children.is_empty(),
        |w| {
            if procedural.has_params {
                w.element(
                    depth + 1,
                    "ProceduralParams",
                    std::iter::empty(),
                    "",
                    !procedural.params.is_empty(),
                    |w| {
                        for param in &procedural.params {
                            w.element(
                                depth + 2,
                                &param.name,
                                known_attrs(
                                    &[("value", param.value.as_deref())],
                                    &param.extra_attrs,
                                ),
                                "",
                                !param.children.is_empty(),
                                |w| w.nodes(&param.children, depth + 3),
                            );
                            w.newline();
                        }
                    },
                );
                w.newline();
            }
            w.nodes(&procedural.extra_children, depth + 1);
        },
    );
}

fn render_blend(w: &mut crate::xml::XmlWriter<'_>, blend: &FragmentBlend, depth: usize) {
    w.element(
        depth,
        "Blend",
        known_attrs(
            &[
                ("from", Some(blend.from.as_str())),
                ("to", Some(blend.to.as_str())),
            ],
            &blend.extra_attrs,
        ),
        "",
        !blend.variants.is_empty() || !blend.extra_children.is_empty(),
        |w| {
            for variant in &blend.variants {
                w.element(
                    depth + 1,
                    "Variant",
                    known_attrs(
                        &[
                            ("from", Some(variant.from.as_str())),
                            ("to", Some(variant.to.as_str())),
                            ("fromFrag", variant.from_frag.as_deref()),
                        ],
                        &variant.extra_attrs,
                    ),
                    "",
                    !variant.fragments.is_empty() || !variant.extra_children.is_empty(),
                    |w| {
                        for fragment in &variant.fragments {
                            render_fragment(w, fragment, depth + 2);
                            w.newline();
                        }
                        w.nodes(&variant.extra_children, depth + 2);
                    },
                );
                w.newline();
            }
            w.nodes(&blend.extra_children, depth + 1);
        },
    );
}

/// Procedural kinds and their exact param names, as seen in the
/// vanilla examples this parser was built from. Anything outside
/// this table is a novel shape worth reporting (see
/// [`AnimDb::novel_shapes`]), not a parse failure.
const KNOWN_PROCEDURALS: &[(&str, &[&str])] = &[
    ("", &[]),
    ("ActionEvent", &["EventName"]),
    (
        "AimSmoothing",
        &[
            "SmoothTimeSeconds",
            "MaxYawDegreesPerSecond",
            "MaxPitchDegreesPerSecond",
            "SmoothEnable",
        ],
    ),
    ("Aiming", &[]),
    ("AllowAdditiveAnimations", &[]),
    ("AllowTorch", &[]),
    ("AnimEvent", &["EventName"]),
    ("AnimOffset", &["Animation", "Layer", "Offset"]),
    ("AnimateCamera", &["Offset", "BlendPos"]),
    (
        "AnimationOverride",
        &["FragmentId", "FragmentIdBlendOut", "RestartFragment"],
    ),
    ("AttachProp", &["ObjectFilename", "AttachmentName"]),
    ("CameraBoneAnimated", &[]),
    ("CameraNear", &["NearPlane"]),
    ("ChangeStance", &["Stance", "Side"]),
    ("ChangeUnstance", &["FromUnstance", "ToUnstance"]),
    ("ColliderMode", &["ColliderMode"]),
    ("CombatAnimateCamera", &[]),
    ("CombatAttachToEntity", &["HandSlot"]),
    ("CombatAttack", &[]),
    (
        "CombatAttackerPoseAlignment",
        &["Distance", "ReflectOppRot", "JointOverride"],
    ),
    (
        "CombatAttackerPositionAlignment",
        &["Distance", "ReflectOppRot", "JointOverride"],
    ),
    ("CombatAttackerRotationAlignment", &[]),
    ("CombatBlock", &[]),
    (
        "CombatCombinedParentAlignment",
        &["Distance", "ReflectOppRot", "JointOverride"],
    ),
    (
        "CombatCombinedPositionRotationAlignment",
        &["Distance", "ReflectOppRot", "JointOverride"],
    ),
    ("CombatHit", &[]),
    ("ControlVisor", &["CloseVisor"]),
    (
        "CustomPositionAlignment",
        &["ReflectOppRot", "UseOppRot", "UseIdealPos", "Source"],
    ),
    (
        "CustomRotationAlignment",
        &["ReflectOppRot", "UseOppRot", "UseIdealPos", "Source"],
    ),
    (
        "DialogueAttachment",
        &["SpawnFromAnimation", "DespawnFromAnimation", "HandType"],
    ),
    (
        "DiegeticMusic",
        &["ProximityThreshold", "DistanceThreshold"],
    ),
    ("DisableMoveTransitions", &[]),
    ("DisableSpeedLimiter", &[]),
    ("FlowGraphEvent", &["EnterEventName", "ExitEventName"]),
    ("GroundAlignment", &["Enable", "KeepZeroRootOffset"]),
    ("GroundRotation", &[]),
    ("HideAttachment", &["AttachmentName"]),
    ("Hold", &[]),
    ("IKTarget", &["IKHandle", "JointId", "Offset"]),
    (
        "JointAdjust",
        &[
            "JointName",
            "ScopeLayer",
            "Additive",
            "Relative",
            "Position",
        ],
    ),
    ("Jump", &[]),
    (
        "LayerManualUpdate",
        &["Animation", "ParamName", "ScopeLayer", "Invert"],
    ),
    (
        "LookSmoothing",
        &[
            "SmoothTimeSeconds",
            "MaxYawDegreesPerSecond",
            "MaxPitchDegreesPerSecond",
            "SmoothEnable",
        ],
    ),
    ("Looking", &["UseDefaultBlend"]),
    ("LookingBlendBone", &["JointName", "BlendTime", "Additive"]),
    ("ManualUpdateList", &["ParamName", "ScopeLayer", "Invert"]),
    (
        "MovementControlMethod",
        &[
            "Horizontal",
            "Vertical",
            "XyMove",
            "ZMove",
            "Rotate",
            "Velocity",
            "Inertia",
        ],
    ),
    ("MovementRestriction", &[]),
    (
        "ParticleEffect",
        &[
            "EffectName",
            "JointName",
            "AttachmentName",
            "PosOffset",
            "RotOffset",
            "CloneAttachment",
            "KillOnExit",
            "KeepEmitterActive",
        ],
    ),
    (
        "PlaySound",
        &[
            "StartTrigger",
            "StopTrigger",
            "SoundObstructionType",
            "AttachmentJoint",
            "Radius",
            "IsVoice",
            "PlayFacial",
            "SoundFlags",
        ],
    ),
    (
        "PlaybackSynchronizer",
        &["Animation", "LayerWeightParam", "ScopeLayer", "Invert"],
    ),
    (
        "PositionAdjustAlignBone",
        &[
            "UseZAxis",
            "RotateInAll",
            "AlignWOBone",
            "ForceAfterBlendIn",
        ],
    ),
    ("Ragdoll", &["Sleep", "Stiffness"]),
    ("RealtimeAnimationPlayback", &[]),
    (
        "SetIdleState",
        &["FragmentId", "GlobalTagState", "ForwardFragTags"],
    ),
    ("StartCombat", &["GuardZone", "GuardType", "GuardStance"]),
    ("StartFromIdle", &[]),
    ("UseHand", &["UseLeftHand", "UseRightHand"]),
    ("UseUnprecisePosition", &[]),
    (
        "Variation",
        &["FragmentId", "From", "To", "VarPct", "VarNum"],
    ),
    (
        "ViewLimitOverride",
        &[
            "JointName",
            "Left",
            "Right",
            "Up",
            "Down",
            "LeftBottom",
            "RightBottom",
            "ThresholdDegree",
            "ThresholdPower",
        ],
    ),
];

const KNOWN_COLLIDER_MODES: &[&str] = &[
    "",
    "Disabled",
    "GroundedOnly",
    "Interactive",
    "PushesPlayerOnly",
    "PushesPlayersOnly",
];

impl AnimDb {
    /// Shapes in this document that differ from the vanilla
    /// examples the parser was built from: unknown elements or
    /// attributes, new procedural kinds/params, new enum values,
    /// missing fields the examples always carry, layer sequences
    /// the examples never use. Deduplicated and sorted; empty
    /// means "nothing new here". Data (ids, names, tags, numbers)
    /// is not a shape and never reported.
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = crate::util::ShapeSet::new();
        if self.frag_def.is_none() {
            out.add_const("AnimDB without FragDef");
        }
        if self.tag_def.is_none() {
            out.add_const("AnimDB without TagDef");
        }
        for (name, _) in &self.extra_attrs {
            out.add("AnimDB attribute @{}", name);
        }
        for section in &self.sections {
            match section {
                AnimDbSection::FragmentList(list) => {
                    for (name, _) in &list.extra_attrs {
                        out.add("FragmentList attribute @{}", name);
                    }
                    for group in &list.groups {
                        for (name, _) in &group.extra_attrs {
                            out.add("fragment group attribute @{}", name);
                        }
                        for child in &group.children {
                            match child {
                                FragmentGroupChild::Fragment(fragment) => {
                                    novel_fragment(fragment, false, &mut out);
                                }
                                FragmentGroupChild::Unknown(node) => {
                                    out.add("unknown element <{}> in fragment group", &node.tag);
                                }
                            }
                        }
                    }
                }
                AnimDbSection::FragmentBlendList(list) => {
                    for (name, _) in &list.extra_attrs {
                        out.add("FragmentBlendList attribute @{}", name);
                    }
                    for node in &list.extra_children {
                        out.add("unknown element <{}> in FragmentBlendList", &node.tag);
                    }
                    for blend in &list.blends {
                        for (name, _) in &blend.extra_attrs {
                            out.add("Blend (blend list) attribute @{}", name);
                        }
                        for node in &blend.extra_children {
                            out.add("unknown element <{}> in Blend (blend list)", &node.tag);
                        }
                        for variant in &blend.variants {
                            for (name, _) in &variant.extra_attrs {
                                if name != "toFrag" {
                                    out.add("Variant attribute @{}", name);
                                }
                            }
                            for node in &variant.extra_children {
                                out.add("unknown element <{}> in Variant", &node.tag);
                            }
                            for fragment in &variant.fragments {
                                novel_fragment(fragment, true, &mut out);
                            }
                        }
                    }
                }
                AnimDbSection::SubAdbs(list) => {
                    for (name, _) in &list.extra_attrs {
                        out.add("SubADBs attribute @{}", name);
                    }
                    for node in &list.extra_children {
                        out.add("unknown element <{}> in SubADBs", &node.tag);
                    }
                    for sub in &list.sub_dbs {
                        for (name, _) in &sub.extra_attrs {
                            out.add("SubADB attribute @{}", name);
                        }
                        for node in &sub.extra_children {
                            out.add("unknown element <{}> in SubADB", &node.tag);
                        }
                    }
                }
                AnimDbSection::Unknown(node) => {
                    out.add("unknown AnimDB section <{}>", &node.tag);
                }
            }
        }
        out.finish()
    }
}

fn novel_fragment<'a>(
    fragment: &'a Fragment,
    in_blend_list: bool,
    out: &mut crate::util::ShapeSet<'a>,
) {
    // GUID/BlendOutDuration are optional in vanilla (a few
    // fragments omit each), so their absence is not novel.
    if !in_blend_list && fragment.tags.is_none() {
        out.add_const("group Fragment without Tags");
    }
    if in_blend_list && (fragment.select_time.is_none() || fragment.enter_time.is_none()) {
        out.add_const("blend-list Fragment without selectTime/enterTime");
    }
    for (name, _) in &fragment.extra_attrs {
        if name != "flags" {
            out.add("Fragment attribute @{}", name);
        }
    }
    // Examples: AnimLayers first (if any), then ProcLayers.
    let mut seen_proc = false;
    for layer in &fragment.layers {
        match layer {
            Layer::Anim(_) if seen_proc => {
                out.add_const("AnimLayer after ProcLayer");
            }
            Layer::Proc(_) => seen_proc = true,
            _ => {}
        }
    }
    for layer in &fragment.layers {
        match layer {
            Layer::Anim(layer) => {
                for (name, _) in &layer.extra_attrs {
                    out.add("AnimLayer attribute @{}", name);
                }
                // Examples alternate Blend, Animation, Blend, …
                for (i, entry) in layer.entries.iter().enumerate() {
                    match entry {
                        AnimEntry::Blend(blend) => {
                            if i % 2 == 1 {
                                out.add_const("AnimLayer entry sequence");
                            }
                            novel_blend_timing(blend, out);
                        }
                        AnimEntry::Animation(animation) => {
                            if i % 2 == 0 {
                                out.add_const("AnimLayer entry sequence");
                            }
                            if let Some(flags) = &animation.flags
                                && flags != "Loop"
                                && flags != "FullRootPriority"
                            {
                                out.add_const("Animation @flags value");
                            }
                            for (name, _) in &animation.extra_attrs {
                                if !["speed", "weight", "weightList"].contains(&name.as_str()) {
                                    out.add("Animation attribute @{}", name);
                                }
                            }
                            for node in &animation.children {
                                out.add("unknown element <{}> in Animation", &node.tag);
                            }
                        }
                        AnimEntry::Unknown(node) => {
                            out.add("unknown element <{}> in AnimLayer", &node.tag);
                        }
                    }
                }
            }
            Layer::Proc(layer) => {
                for (name, _) in &layer.extra_attrs {
                    out.add("ProcLayer attribute @{}", name);
                }
                // Examples alternate Blend, Procedural, Blend, …
                for (i, entry) in layer.entries.iter().enumerate() {
                    match entry {
                        ProcEntry::Blend(blend) => {
                            if i % 2 == 1 {
                                out.add_const("ProcLayer entry sequence");
                            }
                            novel_blend_timing(blend, out);
                        }
                        ProcEntry::Procedural(procedural) => {
                            if i % 2 == 0 {
                                out.add_const("ProcLayer entry sequence");
                            }
                            novel_procedural(procedural, out);
                        }
                        ProcEntry::Unknown(node) => {
                            out.add("unknown element <{}> in ProcLayer", &node.tag);
                        }
                    }
                }
            }
            Layer::Unknown(node) => {
                out.add("unknown layer <{}>", &node.tag);
            }
        }
    }
}

fn novel_blend_timing<'a>(blend: &'a BlendTiming, out: &mut crate::util::ShapeSet<'a>) {
    if blend.exit_time.is_none() || blend.start_time.is_none() || blend.duration.is_none() {
        out.add_const("Blend without ExitTime/StartTime/Duration");
    }
    if let Some(terminal) = &blend.terminal
        && terminal != "1"
    {
        out.add_const("Blend @terminal value");
    }
    for (name, _) in &blend.extra_attrs {
        if name != "flags" {
            out.add("Blend attribute @{}", name);
        }
    }
    for node in &blend.children {
        out.add("unknown element <{}> in Blend", &node.tag);
    }
}

fn novel_procedural<'a>(procedural: &'a Procedural, out: &mut crate::util::ShapeSet<'a>) {
    // One vanilla LayerManualUpdate uses the legacy form:
    // @anim/@string attributes and an empty <Params /> child
    // instead of <ProceduralParams>.
    let legacy_layer_manual = procedural.kind == "LayerManualUpdate"
        && procedural
            .extra_children
            .iter()
            .any(|node| node.tag == "Params");
    for (name, _) in &procedural.extra_attrs {
        if !(legacy_layer_manual && ["anim", "string"].contains(&name.as_str())) {
            out.add("Procedural attribute @{}", name);
        }
    }
    for node in &procedural.extra_children {
        if !(legacy_layer_manual && node.tag == "Params") {
            out.add("unknown element <{}> in Procedural", &node.tag);
        }
    }
    let Ok(i) = KNOWN_PROCEDURALS.binary_search_by(|(kind, _)| kind.cmp(&procedural.kind.as_str()))
    else {
        out.add_quoted("procedural type {}", &procedural.kind);
        return;
    };
    let known_params = KNOWN_PROCEDURALS[i].1;
    // Empty type omits <ProceduralParams>; every other known kind
    // carries it, even when it has no params.
    if !legacy_layer_manual && procedural.has_params == procedural.kind.is_empty() {
        out.add_quoted(
            if procedural.has_params {
                "procedural {} with ProceduralParams"
            } else {
                "procedural {} without ProceduralParams"
            },
            &procedural.kind,
        );
    }
    // Compare names in place; collecting a Vec<&str> per
    // procedural just to compare was the common-case cost.
    let params_match = procedural.params.len() == known_params.len()
        && procedural
            .params
            .iter()
            .zip(known_params.iter())
            .all(|(param, known)| param.name == *known);
    if !legacy_layer_manual && !params_match {
        out.add_owned(format!(
            "procedural {:?} params [{}]",
            procedural.kind,
            procedural
                .params
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for param in &procedural.params {
        for (name, _) in &param.extra_attrs {
            out.add("procedural param attribute @{}", name);
        }
        for node in &param.children {
            // Vector params (PosOffset/RotOffset) carry
            // <Element value="…"> children.
            if node.tag != "Element" {
                out.add("unknown element <{}> in procedural param", &node.tag);
            }
        }
        if param.name == "ColliderMode"
            && let Some(value) = &param.value
            && !crate::util::sorted_contains(KNOWN_COLLIDER_MODES, value)
        {
            out.add_const("ColliderMode @value");
        }
    }
}

/// An `.adb` found on disk or in a pak, for browsing/editing.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectedAdb {
    /// Path inside its source (`Animations/Mannequin/ADB/x.adb`).
    pub inner: String,
    /// Display source: pak file name, or empty for loose files.
    pub source: String,
    /// Loose file on disk when editable in place.
    pub loose: Option<std::path::PathBuf>,
    /// Pak the entry lives in, when not loose (raw re-read
    /// for clone/save-as without reserializing).
    pub pak: Option<std::path::PathBuf>,
    /// File size in bytes (entry size in a pak, file size loose).
    pub size: u64,
    /// Held bytes when the mod folder is gone after a
    /// full load: raw-read fallback, disk wins.
    pub held: Option<std::sync::Arc<[u8]>>,
    pub db: AnimDb,
    /// What an edited save drops/moves vs the original bytes
    /// (comments, CRLF, …); see `CollectedMaterial::lossy`.
    pub lossy: Vec<String>,
}

impl crate::pak::Collected for CollectedAdb {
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

fn is_adb(name: &str) -> bool {
    crate::util::ends_with_ignore_case(name, ".adb")
}

/// Collect every parseable `.adb` under `root`: a single `.adb`
/// file, a single `.pak`, or a directory tree (loose files plus
/// `.adb` entries inside every `.pak`, recursively — a game
/// `Data/` folder works). Paks run in parallel across cores,
/// largest first, entries sequential per pak (central-directory
/// filtered reads; entry-parallel re-parses directories and
/// measured slower for materials). Sorted by location. Returns
/// the databases plus how many `.adb`/pak sources were skipped
/// as unreadable/unparseable.
#[must_use]
pub fn collect_adbs(root: &std::path::Path) -> (Vec<CollectedAdb>, usize) {
    crate::pak::collect_kind(
        root,
        is_adb,
        &|path, inner| {
            let bytes = std::fs::read(path).ok()?;
            let db = AnimDb::parse(&bytes)?;
            Some(CollectedAdb {
                inner,
                source: String::new(),
                loose: Some(path.to_path_buf()),
                pak: None,
                size: bytes.len() as u64,
                held: None,
                lossy: if db.preserves_trivia() {
                    Vec::new()
                } else {
                    crate::xml::lossy_warnings(&bytes)
                },
                db,
            })
        },
        &collect_adb_from_pak,
    )
}

fn collect_adb_from_pak(pak: &std::path::Path, out: &mut Vec<CollectedAdb>) -> usize {
    crate::pak::collect_parsed_from_pak(pak, is_adb, out, |pak, source, inner, bytes| {
        let db = AnimDb::parse(bytes)?;
        Some(CollectedAdb {
            inner,
            source: source.to_owned(),
            loose: None,
            pak: Some(pak.to_path_buf()),
            size: bytes.len() as u64,
            held: None,
            lossy: if db.preserves_trivia() {
                Vec::new()
            } else {
                crate::xml::lossy_warnings(bytes)
            },
            db,
        })
    })
}

#[cfg(test)]
mod tests;
