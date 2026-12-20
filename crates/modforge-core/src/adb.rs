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

use crate::xml::{clean_node, XmlNode};

/// One parsed `.adb` document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimDb {
    /// `FragDef` attribute: fragment-id definition file.
    pub frag_def: Option<String>,
    /// `TagDef` attribute: tag definition file.
    pub tag_def: Option<String>,
    /// Any other root attributes, preserved verbatim.
    pub extra_attrs: Vec<(String, String)>,
    /// Root children in file order.
    pub sections: Vec<AnimDbSection>,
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

fn parse_number(raw: Option<&str>) -> Option<f64> {
    raw.and_then(|v| v.trim().parse().ok())
}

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
        Self::from_root(&crate::xml::parse(bytes)?)
    }

    /// Parse `.adb` text; see [`Self::parse`].
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        Self::from_root(&crate::xml::parse_str(text)?)
    }

    /// Build from an already-parsed XML root.
    #[must_use]
    pub fn from_root(root: &XmlNode) -> Option<Self> {
        if root.tag != "AnimDB" {
            return None;
        }
        let mut attrs = root.attrs.clone();
        Some(AnimDb {
            frag_def: take_attr(&mut attrs, "FragDef"),
            tag_def: take_attr(&mut attrs, "TagDef"),
            extra_attrs: attrs,
            sections: root.children.iter().map(section_from_node).collect(),
        })
    }

    /// All fragment groups across every `<FragmentList>` section.
    pub fn groups(&self) -> impl Iterator<Item = &FragmentGroup> {
        self.sections.iter().flat_map(|section| match section {
            AnimDbSection::FragmentList(list) => list.groups.iter(),
            _ => [].iter(),
        })
    }

    /// Sub-ADB delegations across every `<SubADBs>` section.
    pub fn sub_dbs(&self) -> impl Iterator<Item = &SubAdb> {
        self.sections.iter().flat_map(|section| match section {
            AnimDbSection::SubAdbs(list) => list.sub_dbs.iter(),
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
    /// order (duplicates kept; empty names skipped).
    #[must_use]
    pub fn animation_names(&self) -> Vec<&str> {
        fn collect<'a>(fragment: &'a Fragment, names: &mut Vec<&'a str>) {
            for layer in &fragment.layers {
                if let Layer::Anim(layer) = layer {
                    for entry in &layer.entries {
                        if let AnimEntry::Animation(animation) = entry
                            && !animation.name.is_empty()
                        {
                            names.push(animation.name.as_str());
                        }
                    }
                }
            }
        }
        let mut names = Vec::new();
        for group in self.groups() {
            for fragment in group.fragments() {
                collect(fragment, &mut names);
            }
        }
        for blend in self.blends() {
            for variant in &blend.variants {
                for fragment in &variant.fragments {
                    collect(fragment, &mut names);
                }
            }
        }
        names
    }

    /// The document as an XML tree.
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        let mut root = XmlNode::new("AnimDB");
        push_attr(&mut root, "FragDef", self.frag_def.as_deref());
        push_attr(&mut root, "TagDef", self.tag_def.as_deref());
        root.attrs.extend(self.extra_attrs.iter().cloned());
        root.children = self.sections.iter().map(section_to_node).collect();
        root
    }

    /// Serialize in the vanilla layout: `us-ascii` declaration, tab
    /// indentation, self-closing leaves. Semantic round-trip:
    /// `AnimDb::parse_str(&db.serialize()) == Some(db)`.
    #[must_use]
    pub fn serialize(&self) -> String {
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

impl Fragment {
    #[must_use]
    pub fn blend_out_duration_secs(&self) -> Option<f64> {
        parse_number(self.blend_out_duration.as_deref())
    }
    /// `Tags` split on `+`.
    #[must_use]
    pub fn tag_list(&self) -> Vec<&str> {
        split_tags(self.tags.as_deref())
    }
    /// `FragTags` split on `+`.
    #[must_use]
    pub fn frag_tag_list(&self) -> Vec<&str> {
        split_tags(self.frag_tags.as_deref())
    }
}

impl BlendTiming {}

impl Procedural {
    /// A param's `value` by name.
    #[must_use]
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| p.value.as_deref())
    }
}

fn section_from_node(node: &XmlNode) -> AnimDbSection {
    match node.tag.as_str() {
        "FragmentList" => AnimDbSection::FragmentList(FragmentList {
            extra_attrs: node.attrs.clone(),
            groups: node.children.iter().map(group_from_node).collect(),
        }),
        "FragmentBlendList" => {
            let mut blends = Vec::new();
            let mut extra_children = Vec::new();
            for child in &node.children {
                if child.tag == "Blend" {
                    blends.push(blend_from_node(child));
                } else {
                    extra_children.push(clean_node(child));
                }
            }
            AnimDbSection::FragmentBlendList(FragmentBlendList {
                extra_attrs: node.attrs.clone(),
                blends,
                extra_children,
            })
        }
        "SubADBs" => {
            let mut sub_dbs = Vec::new();
            let mut extra_children = Vec::new();
            for child in &node.children {
                if child.tag == "SubADB" {
                    let mut attrs = child.attrs.clone();
                    let file = take_attr(&mut attrs, "File");
                    let optional = take_attr(&mut attrs, "Optional");
                    let mut fragment_ids = Vec::new();
                    let mut sub_extra = Vec::new();
                    for grandchild in &child.children {
                        if grandchild.tag == "FragmentID"
                            && grandchild.attrs.len() == 1
                            && let Some(name) = grandchild.attr("Name")
                            && grandchild.children.is_empty()
                        {
                            fragment_ids.push(name.to_owned());
                        } else {
                            sub_extra.push(clean_node(grandchild));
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
                    extra_children.push(clean_node(child));
                }
            }
            AnimDbSection::SubAdbs(SubAdbs {
                extra_attrs: node.attrs.clone(),
                sub_dbs,
                extra_children,
            })
        }
        _ => AnimDbSection::Unknown(clean_node(node)),
    }
}

fn group_from_node(node: &XmlNode) -> FragmentGroup {
    FragmentGroup {
        id: node.tag.clone(),
        extra_attrs: node.attrs.clone(),
        children: node
            .children
            .iter()
            .map(|child| {
                if child.tag == "Fragment" {
                    FragmentGroupChild::Fragment(fragment_from_node(child))
                } else {
                    FragmentGroupChild::Unknown(clean_node(child))
                }
            })
            .collect(),
    }
}

fn fragment_from_node(node: &XmlNode) -> Fragment {
    let mut attrs = node.attrs.clone();
    Fragment {
        blend_out_duration: take_attr(&mut attrs, "BlendOutDuration"),
        guid: take_attr(&mut attrs, "GUID"),
        tags: take_attr(&mut attrs, "Tags"),
        frag_tags: take_attr(&mut attrs, "FragTags"),
        select_time: take_attr(&mut attrs, "selectTime"),
        start_time: take_attr(&mut attrs, "startTime"),
        enter_time: take_attr(&mut attrs, "enterTime"),
        extra_attrs: attrs,
        layers: node.children.iter().map(layer_from_node).collect(),
    }
}

fn layer_from_node(node: &XmlNode) -> Layer {
    match node.tag.as_str() {
        "AnimLayer" => Layer::Anim(AnimLayer {
            extra_attrs: node.attrs.clone(),
            entries: node
                .children
                .iter()
                .map(|child| match child.tag.as_str() {
                    "Blend" => AnimEntry::Blend(blend_timing_from_node(child)),
                    "Animation" => AnimEntry::Animation(animation_from_node(child)),
                    _ => AnimEntry::Unknown(clean_node(child)),
                })
                .collect(),
        }),
        "ProcLayer" => Layer::Proc(ProcLayer {
            extra_attrs: node.attrs.clone(),
            entries: node
                .children
                .iter()
                .map(|child| match child.tag.as_str() {
                    "Blend" => ProcEntry::Blend(blend_timing_from_node(child)),
                    "Procedural" => ProcEntry::Procedural(procedural_from_node(child)),
                    _ => ProcEntry::Unknown(clean_node(child)),
                })
                .collect(),
        }),
        _ => Layer::Unknown(clean_node(node)),
    }
}

fn blend_timing_from_node(node: &XmlNode) -> BlendTiming {
    let mut attrs = node.attrs.clone();
    BlendTiming {
        exit_time: take_attr(&mut attrs, "ExitTime"),
        start_time: take_attr(&mut attrs, "StartTime"),
        duration: take_attr(&mut attrs, "Duration"),
        terminal: take_attr(&mut attrs, "terminal"),
        extra_attrs: attrs,
        children: node.children.iter().map(clean_node).collect(),
    }
}

fn animation_from_node(node: &XmlNode) -> Animation {
    let mut attrs = node.attrs.clone();
    Animation {
        name: take_attr(&mut attrs, "name").unwrap_or_default(),
        flags: take_attr(&mut attrs, "flags"),
        extra_attrs: attrs,
        children: node.children.iter().map(clean_node).collect(),
    }
}

fn procedural_from_node(node: &XmlNode) -> Procedural {
    let mut attrs = node.attrs.clone();
    let kind = take_attr(&mut attrs, "type").unwrap_or_default();
    let mut has_params = false;
    let mut params = Vec::new();
    let mut extra_children = Vec::new();
    for child in &node.children {
        if child.tag == "ProceduralParams" && !has_params {
            has_params = true;
            params = child.children.iter().map(param_from_node).collect();
        } else {
            extra_children.push(clean_node(child));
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

fn param_from_node(node: &XmlNode) -> ProceduralParam {
    let mut attrs = node.attrs.clone();
    ProceduralParam {
        name: node.tag.clone(),
        value: take_attr(&mut attrs, "value"),
        extra_attrs: attrs,
        children: node.children.iter().map(clean_node).collect(),
    }
}

fn blend_from_node(node: &XmlNode) -> FragmentBlend {
    let mut attrs = node.attrs.clone();
    let from = take_attr(&mut attrs, "from").unwrap_or_default();
    let to = take_attr(&mut attrs, "to").unwrap_or_default();
    let mut variants = Vec::new();
    let mut extra_children = Vec::new();
    for child in &node.children {
        if child.tag == "Variant" {
            variants.push(variant_from_node(child));
        } else {
            extra_children.push(clean_node(child));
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

fn variant_from_node(node: &XmlNode) -> BlendVariant {
    let mut attrs = node.attrs.clone();
    let from = take_attr(&mut attrs, "from").unwrap_or_default();
    let to = take_attr(&mut attrs, "to").unwrap_or_default();
    let from_frag = take_attr(&mut attrs, "fromFrag");
    let mut fragments = Vec::new();
    let mut extra_children = Vec::new();
    for child in &node.children {
        if child.tag == "Fragment" {
            fragments.push(fragment_from_node(child));
        } else {
            extra_children.push(clean_node(child));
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

fn push_attr(node: &mut XmlNode, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        node.attrs.push((name.to_owned(), value.to_owned()));
    }
}

fn node_with_attrs(
    tag: &str,
    known: &[(&str, Option<&str>)],
    extra: &[(String, String)],
    children: Vec<XmlNode>,
) -> XmlNode {
    let mut node = XmlNode::new(tag);
    for (name, value) in known {
        push_attr(&mut node, name, *value);
    }
    node.attrs.extend(extra.iter().cloned());
    node.children = children;
    node
}

fn section_to_node(section: &AnimDbSection) -> XmlNode {
    match section {
        AnimDbSection::FragmentList(list) => node_with_attrs(
            "FragmentList",
            &[],
            &list.extra_attrs,
            list.groups.iter().map(group_to_node).collect(),
        ),
        AnimDbSection::FragmentBlendList(list) => {
            let mut children: Vec<XmlNode> = list.blends.iter().map(blend_to_node).collect();
            children.extend(list.extra_children.iter().cloned());
            node_with_attrs("FragmentBlendList", &[], &list.extra_attrs, children)
        }
        AnimDbSection::SubAdbs(list) => {
            let mut children: Vec<XmlNode> = list
                .sub_dbs
                .iter()
                .map(|sub| {
                    let mut sub_children: Vec<XmlNode> = sub
                        .fragment_ids
                        .iter()
                        .map(|name| {
                            node_with_attrs(
                                "FragmentID",
                                &[("Name", Some(name.as_str()))],
                                &[],
                                Vec::new(),
                            )
                        })
                        .collect();
                    sub_children.extend(sub.extra_children.iter().cloned());
                    node_with_attrs(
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
            node_with_attrs("SubADBs", &[], &list.extra_attrs, children)
        }
        AnimDbSection::Unknown(node) => node.clone(),
    }
}

fn group_to_node(group: &FragmentGroup) -> XmlNode {
    node_with_attrs(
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
    node_with_attrs(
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
        Layer::Anim(layer) => node_with_attrs(
            "AnimLayer",
            &[],
            &layer.extra_attrs,
            layer
                .entries
                .iter()
                .map(|entry| match entry {
                    AnimEntry::Blend(blend) => blend_timing_to_node(blend),
                    AnimEntry::Animation(animation) => animation_to_node(animation),
                    AnimEntry::Unknown(node) => node.clone(),
                })
                .collect(),
        ),
        Layer::Proc(layer) => node_with_attrs(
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
    node_with_attrs(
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

fn animation_to_node(animation: &Animation) -> XmlNode {
    node_with_attrs(
        "Animation",
        &[
            ("name", Some(animation.name.as_str())),
            ("flags", animation.flags.as_deref()),
        ],
        &animation.extra_attrs,
        animation.children.clone(),
    )
}

fn procedural_to_node(procedural: &Procedural) -> XmlNode {
    let mut children = Vec::new();
    if procedural.has_params {
        let mut params = XmlNode::new("ProceduralParams");
        params.children = procedural.params.iter().map(param_to_node).collect();
        children.push(params);
    }
    children.extend(procedural.extra_children.iter().cloned());
    node_with_attrs(
        "Procedural",
        &[("type", Some(procedural.kind.as_str()))],
        &procedural.extra_attrs,
        children,
    )
}

fn param_to_node(param: &ProceduralParam) -> XmlNode {
    node_with_attrs(
        &param.name,
        &[("value", param.value.as_deref())],
        &param.extra_attrs,
        param.children.clone(),
    )
}

fn blend_to_node(blend: &FragmentBlend) -> XmlNode {
    let mut children: Vec<XmlNode> = blend.variants.iter().map(variant_to_node).collect();
    children.extend(blend.extra_children.iter().cloned());
    node_with_attrs(
        "Blend",
        &[
            ("from", Some(blend.from.as_str())),
            ("to", Some(blend.to.as_str())),
        ],
        &blend.extra_attrs,
        children,
    )
}

fn variant_to_node(variant: &BlendVariant) -> XmlNode {
    let mut children: Vec<XmlNode> = variant.fragments.iter().map(fragment_to_node).collect();
    children.extend(variant.extra_children.iter().cloned());
    node_with_attrs(
        "Variant",
        &[
            ("from", Some(variant.from.as_str())),
            ("to", Some(variant.to.as_str())),
            ("fromFrag", variant.from_frag.as_deref()),
        ],
        &variant.extra_attrs,
        children,
    )
}

/// Direct typed rendering for `serialize` (no `to_xml_node`
/// deep clone — that was ~84% of serialize time at scale);
/// mirrors the `*_to_node` builders exactly, including
/// known-attrs-first and extra-children-after-typed order.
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
        let mut out = std::collections::BTreeSet::new();
        if self.frag_def.is_none() {
            out.insert("AnimDB without FragDef".to_owned());
        }
        if self.tag_def.is_none() {
            out.insert("AnimDB without TagDef".to_owned());
        }
        for (name, _) in &self.extra_attrs {
            out.insert(format!("AnimDB attribute @{name}"));
        }
        for section in &self.sections {
            match section {
                AnimDbSection::FragmentList(list) => {
                    for (name, _) in &list.extra_attrs {
                        out.insert(format!("FragmentList attribute @{name}"));
                    }
                    for group in &list.groups {
                        for (name, _) in &group.extra_attrs {
                            out.insert(format!("fragment group attribute @{name}"));
                        }
                        for child in &group.children {
                            match child {
                                FragmentGroupChild::Fragment(fragment) => {
                                    novel_fragment(fragment, false, &mut out);
                                }
                                FragmentGroupChild::Unknown(node) => {
                                    out.insert(format!(
                                        "unknown element <{}> in fragment group",
                                        node.tag
                                    ));
                                }
                            }
                        }
                    }
                }
                AnimDbSection::FragmentBlendList(list) => {
                    for (name, _) in &list.extra_attrs {
                        out.insert(format!("FragmentBlendList attribute @{name}"));
                    }
                    for node in &list.extra_children {
                        out.insert(format!(
                            "unknown element <{}> in FragmentBlendList",
                            node.tag
                        ));
                    }
                    for blend in &list.blends {
                        for (name, _) in &blend.extra_attrs {
                            out.insert(format!("Blend (blend list) attribute @{name}"));
                        }
                        for node in &blend.extra_children {
                            out.insert(format!(
                                "unknown element <{}> in Blend (blend list)",
                                node.tag
                            ));
                        }
                        for variant in &blend.variants {
                            for (name, _) in &variant.extra_attrs {
                                if name != "toFrag" {
                                    out.insert(format!("Variant attribute @{name}"));
                                }
                            }
                            for node in &variant.extra_children {
                                out.insert(format!("unknown element <{}> in Variant", node.tag));
                            }
                            for fragment in &variant.fragments {
                                novel_fragment(fragment, true, &mut out);
                            }
                        }
                    }
                }
                AnimDbSection::SubAdbs(list) => {
                    for (name, _) in &list.extra_attrs {
                        out.insert(format!("SubADBs attribute @{name}"));
                    }
                    for node in &list.extra_children {
                        out.insert(format!("unknown element <{}> in SubADBs", node.tag));
                    }
                    for sub in &list.sub_dbs {
                        for (name, _) in &sub.extra_attrs {
                            out.insert(format!("SubADB attribute @{name}"));
                        }
                        for node in &sub.extra_children {
                            out.insert(format!("unknown element <{}> in SubADB", node.tag));
                        }
                    }
                }
                AnimDbSection::Unknown(node) => {
                    out.insert(format!("unknown AnimDB section <{}>", node.tag));
                }
            }
        }
        out.into_iter().collect()
    }
}

fn novel_fragment(
    fragment: &Fragment,
    in_blend_list: bool,
    out: &mut std::collections::BTreeSet<String>,
) {
    // GUID/BlendOutDuration are optional in vanilla (a few
    // fragments omit each), so their absence is not novel.
    if !in_blend_list && fragment.tags.is_none() {
        out.insert("group Fragment without Tags".to_owned());
    }
    if in_blend_list && (fragment.select_time.is_none() || fragment.enter_time.is_none()) {
        out.insert("blend-list Fragment without selectTime/enterTime".to_owned());
    }
    for (name, _) in &fragment.extra_attrs {
        if name != "flags" {
            out.insert(format!("Fragment attribute @{name}"));
        }
    }
    // Examples: AnimLayers first (if any), then ProcLayers.
    let mut seen_proc = false;
    for layer in &fragment.layers {
        match layer {
            Layer::Anim(_) if seen_proc => {
                out.insert("AnimLayer after ProcLayer".to_owned());
            }
            Layer::Proc(_) => seen_proc = true,
            _ => {}
        }
    }
    for layer in &fragment.layers {
        match layer {
            Layer::Anim(layer) => {
                for (name, _) in &layer.extra_attrs {
                    out.insert(format!("AnimLayer attribute @{name}"));
                }
                // Examples alternate Blend, Animation, Blend, …
                for (i, entry) in layer.entries.iter().enumerate() {
                    match entry {
                        AnimEntry::Blend(blend) => {
                            if i % 2 == 1 {
                                out.insert("AnimLayer entry sequence".to_owned());
                            }
                            novel_blend_timing(blend, out);
                        }
                        AnimEntry::Animation(animation) => {
                            if i % 2 == 0 {
                                out.insert("AnimLayer entry sequence".to_owned());
                            }
                            if let Some(flags) = &animation.flags
                                && flags != "Loop"
                                && flags != "FullRootPriority"
                            {
                                out.insert("Animation @flags value".to_owned());
                            }
                            for (name, _) in &animation.extra_attrs {
                                if !["speed", "weight", "weightList"].contains(&name.as_str()) {
                                    out.insert(format!("Animation attribute @{name}"));
                                }
                            }
                            for node in &animation.children {
                                out.insert(format!("unknown element <{}> in Animation", node.tag));
                            }
                        }
                        AnimEntry::Unknown(node) => {
                            out.insert(format!("unknown element <{}> in AnimLayer", node.tag));
                        }
                    }
                }
            }
            Layer::Proc(layer) => {
                for (name, _) in &layer.extra_attrs {
                    out.insert(format!("ProcLayer attribute @{name}"));
                }
                // Examples alternate Blend, Procedural, Blend, …
                for (i, entry) in layer.entries.iter().enumerate() {
                    match entry {
                        ProcEntry::Blend(blend) => {
                            if i % 2 == 1 {
                                out.insert("ProcLayer entry sequence".to_owned());
                            }
                            novel_blend_timing(blend, out);
                        }
                        ProcEntry::Procedural(procedural) => {
                            if i % 2 == 0 {
                                out.insert("ProcLayer entry sequence".to_owned());
                            }
                            novel_procedural(procedural, out);
                        }
                        ProcEntry::Unknown(node) => {
                            out.insert(format!("unknown element <{}> in ProcLayer", node.tag));
                        }
                    }
                }
            }
            Layer::Unknown(node) => {
                out.insert(format!("unknown layer <{}>", node.tag));
            }
        }
    }
}

fn novel_blend_timing(blend: &BlendTiming, out: &mut std::collections::BTreeSet<String>) {
    if blend.exit_time.is_none() || blend.start_time.is_none() || blend.duration.is_none() {
        out.insert("Blend without ExitTime/StartTime/Duration".to_owned());
    }
    if let Some(terminal) = &blend.terminal
        && terminal != "1"
    {
        out.insert("Blend @terminal value".to_owned());
    }
    for (name, _) in &blend.extra_attrs {
        if name != "flags" {
            out.insert(format!("Blend attribute @{name}"));
        }
    }
    for node in &blend.children {
        out.insert(format!("unknown element <{}> in Blend", node.tag));
    }
}

fn novel_procedural(procedural: &Procedural, out: &mut std::collections::BTreeSet<String>) {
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
            out.insert(format!("Procedural attribute @{name}"));
        }
    }
    for node in &procedural.extra_children {
        if !(legacy_layer_manual && node.tag == "Params") {
            out.insert(format!("unknown element <{}> in Procedural", node.tag));
        }
    }
    let Some((_, known_params)) = KNOWN_PROCEDURALS
        .iter()
        .find(|(kind, _)| *kind == procedural.kind)
    else {
        out.insert(format!("procedural type {:?}", procedural.kind));
        return;
    };
    // Empty type omits <ProceduralParams>; every other known kind
    // carries it, even when it has no params.
    if !legacy_layer_manual && procedural.has_params == procedural.kind.is_empty() {
        out.insert(format!(
            "procedural {:?} {} ProceduralParams",
            procedural.kind,
            if procedural.has_params {
                "with"
            } else {
                "without"
            }
        ));
    }
    let param_names: Vec<&str> = procedural.params.iter().map(|p| p.name.as_str()).collect();
    if !legacy_layer_manual && param_names != *known_params {
        out.insert(format!(
            "procedural {:?} params [{}]",
            procedural.kind,
            param_names.join(", ")
        ));
    }
    for param in &procedural.params {
        for (name, _) in &param.extra_attrs {
            out.insert(format!("procedural param attribute @{name}"));
        }
        for node in &param.children {
            // Vector params (PosOffset/RotOffset) carry
            // <Element value="…"> children.
            if node.tag != "Element" {
                out.insert(format!(
                    "unknown element <{}> in procedural param",
                    node.tag
                ));
            }
        }
        if param.name == "ColliderMode"
            && let Some(value) = &param.value
            && !KNOWN_COLLIDER_MODES.contains(&value.as_str())
        {
            out.insert("ColliderMode @value".to_owned());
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
}

impl CollectedAdb {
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

/// Raw bytes of a collected `.adb` (loose read, or the pak
/// entry): clone/save-as of an unedited database writes
/// these verbatim instead of reserializing the model.
pub fn read_collected_adb(entry: &CollectedAdb) -> crate::error::Result<Vec<u8>> {
    if let Some(path) = &entry.loose {
        return Ok(std::fs::read(path)?);
    }
    if let Some(pak) = &entry.pak
        && let Some(data) = crate::pak::read_entry(pak, &entry.inner)?
    {
        return Ok(data);
    }
    Err(crate::error::Error::msg(format!(
        "{} not readable (missing or over the size cap)",
        entry.location()
    )))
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
                db,
                lossy: crate::xml::lossy_warnings(&bytes),
            })
        },
        &collect_adb_from_pak,
    )
}

fn collect_adb_from_pak(pak: &std::path::Path, out: &mut Vec<CollectedAdb>) -> usize {
    let source = pak
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let Ok(entries) = crate::pak::read_entries_filtered(pak, is_adb) else {
        return 1;
    };
    let mut skipped = 0;
    for entry in entries {
        match AnimDb::parse(&entry.data) {
            Some(db) => out.push(CollectedAdb {
                size: entry.data.len() as u64,
                inner: entry.name,
                source: source.clone(),
                loose: None,
                pak: Some(pak.to_path_buf()),
                db,
                lossy: crate::xml::lossy_warnings(&entry.data),
            }),
            None => skipped += 1,
        }
    }
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(db.animation_names(), ["door_open", "door_loop"]);

        let door = db.groups().next().unwrap();
        let fragment = door.fragments().next().unwrap();
        assert_eq!(
            fragment.guid.as_deref(),
            Some("1240edb0-1bc5-4cd8-9ba1-83b108d2ab3a")
        );
        assert_eq!(fragment.tag_list(), ["run", "Scope_Looking"]);
        assert_eq!(fragment.frag_tag_list(), ["doorTypeRight", "left"]);
        assert_eq!(fragment.blend_out_duration_secs(), Some(0.2));
        assert_eq!(fragment.layers.len(), 4);
        assert!(matches!(fragment.layers[3], Layer::Unknown(_)));

        let Layer::Proc(proc_layer) = &fragment.layers[1] else {
            panic!("expected proc layer");
        };
        let ProcEntry::Procedural(procedural) = &proc_layer.entries[1] else {
            panic!("expected procedural");
        };
        assert_eq!(procedural.kind, "ColliderMode");
        assert_eq!(procedural.param("ColliderMode"), Some("Interactive"));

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
        let dir = std::env::temp_dir().join(format!("modforge-adb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(read_collected_adb(packed).unwrap(), SAMPLE.as_bytes());
        let loose = entries.iter().find(|e| e.loose.is_some()).unwrap();
        assert_eq!(loose.inner, "Animations/loose.adb");
        // Single file / single pak roots.
        let (one, skipped) = collect_adbs(&dir.join("Animations/loose.adb"));
        assert_eq!((one.len(), skipped), (1, 0));
        let (one, skipped) = collect_adbs(&dir.join("Animations.pak"));
        assert_eq!((one.len(), skipped), (1, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
