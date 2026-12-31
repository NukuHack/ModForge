//! Typed parsers for smaller game formats found by the
//! accepted-but-unused audit: blend spaces (`.bspace`/`.comb`),
//! prefabs, CommandExecutor command lists, and the animation
//! JSON tables. Same contract as `.adb`/`.mtl`: lossless
//! round-trip, unknown shapes preserved and reported by
//! `novel_shapes()` instead of failing the parse.
//!
//! Round-trip stage 3: the XML formats here (blend spaces,
//! Prefab, `.cdf`, command lists incl. rootless fragments)
//! carry a trivia backing when parsed from source, so an
//! edited save patches into the original bytes — comments,
//! mixed text, interleaved unknowns, declaration encoding,
//! BOM/CRLF/UTF-16 preserved, fragments keep fragment form —
//! and forgiving-loader-only shapes fall back to the
//! canonical serializer. Stage 4: Skald databases and
//! GameXml registry documents carry exact backings (no
//! stored baseline tree; the model is the document
//! projection, derived trivia-first so large graphs do
//! not deep-clone). Animation JSON is stage 5.

use crate::xml::trivia::TypedTrivia;
use crate::xml::{clean_node, has_declaration, XmlNode};

/// Game JSON allows trailing commas (all three Animations/*.json
/// use them); strip commas directly before `]`/`}` outside strings,
/// then parse strictly.
pub fn parse_json_lenient(data: &[u8]) -> Result<serde_json::Value, serde_json::Error> {
    match serde_json::from_slice(data) {
        Ok(value) => Ok(value),
        Err(first) => {
            let Some(text) = crate::xml::decode_bytes(data).filter(|t| !t.contains('\0')) else {
                return Err(first);
            };
            let mut cleaned = String::with_capacity(text.len());
            let mut chars = text.chars();
            let mut in_string = false;
            let mut escaped = false;
            while let Some(c) = chars.next() {
                if in_string {
                    cleaned.push(c);
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        in_string = false;
                    }
                    continue;
                }
                match c {
                    '"' => {
                        in_string = true;
                        cleaned.push(c);
                    }
                    ',' => {
                        // look ahead past whitespace for ] or }
                        let mut lookahead = chars.clone();
                        let next = lookahead.find(|c| !c.is_whitespace());
                        if !matches!(next, Some(']' | '}')) {
                            cleaned.push(c);
                        }
                    }
                    _ => cleaned.push(c),
                }
            }
            serde_json::from_str(&cleaned)
        }
    }
}

/// One element with verbatim attributes and preserved children:
/// a cleaned [`XmlNode`] (whitespace-only text trimmed on parse).
pub type Element = XmlNode;

pub(crate) fn serialize_root(root: &XmlNode, declaration: bool) -> String {
    serialize_parts(
        &root.tag,
        &root.attrs,
        &root.text,
        &root.children,
        declaration,
    )
}

/// Serialize a typed root directly from its parts — no
/// deep clone of every section first.
pub(crate) fn serialize_parts(
    tag: &str,
    attrs: &[(String, String)],
    text: &str,
    children: &[XmlNode],
    declaration: bool,
) -> String {
    let mut out = String::new();
    if declaration {
        out.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
    }
    crate::xml::XmlWriter::tab(&mut out, true).element(
        0,
        tag,
        attrs.iter().map(|(n, v)| (n.as_str(), v.as_str())),
        text,
        !children.is_empty(),
        |w| w.nodes(children, 1),
    );
    out.push('\n');
    out
}

/// Typed projection of a sectioned root (Prefab/`.cdf`/
/// blend/commands share the shape: root attributes plus
/// cleaned section children; root text is the blind spot
/// diff sync preserves).
fn sections_to_node(tag: &str, attrs: &[(String, String)], sections: &[Element]) -> XmlNode {
    XmlNode {
        tag: tag.to_owned(),
        attrs: attrs.to_vec(),
        children: sections.to_vec(),
        text: String::new(),
    }
}

fn sections_eq_node(
    tag: &str,
    attrs: &[(String, String)],
    sections: &[Element],
    node: &XmlNode,
) -> bool {
    node.tag == tag && node.text.is_empty() && node.attrs == attrs && node.children == sections
}

/// Serialize through a trivia backing when present and
/// the declaration flag still matches the source; `None`
/// = canonical fallback.
fn trivia_serialize(
    trivia: Option<&TypedTrivia>,
    has_declaration: bool,
    eq: impl Fn(&XmlNode) -> bool,
    build: impl FnOnce() -> XmlNode,
    verify: impl FnOnce(&str) -> bool,
) -> Option<(String, Vec<u8>)> {
    let trivia = trivia?;
    if has_declaration != trivia.doc().has_declaration() {
        return None;
    }
    trivia.render_lazy(eq, build, verify)
}

/// `serialize()` for every trivia-backed format here:
/// the trivia render when the backing verifies, else the
/// format's canonical serializer. The per-format methods
/// stay (they are the parse→serialize→parse contract the
/// tests and callers name); only the shared dispatch and
/// the sectioned trivia render are factored out — deleting
/// the methods for a generic XML serializer would lose
/// the typed canonical fallback forgiving-loader shapes
/// and rootless fragments still need.
fn serialize_with(render: Option<(String, Vec<u8>)>, canonical: impl FnOnce() -> String) -> String {
    match render {
        Some((text, _)) => text,
        None => canonical(),
    }
}

/// `serialize_bytes()` twin: trivia bytes (original
/// encoding/BOM) or the canonical text as UTF-8.
fn serialize_bytes_with(
    render: Option<(String, Vec<u8>)>,
    canonical: impl FnOnce() -> String,
) -> Vec<u8> {
    match render {
        Some((_, bytes)) => bytes,
        None => canonical().into_bytes(),
    }
}

/// Trivia render for the sectioned formats (blend space,
/// Prefab, `.cdf`): root tag + verbatim attrs + cleaned
/// section children, verified by re-parsing through the
/// format's own `from_root` and comparing models.
fn sectioned_trivia_render<T: PartialEq>(
    trivia: Option<&TypedTrivia>,
    declaration: bool,
    tag: &str,
    attrs: &[(String, String)],
    sections: &[Element],
    this: &T,
    from_root: fn(&XmlNode, bool) -> Option<T>,
) -> Option<(String, Vec<u8>)> {
    trivia_serialize(
        trivia,
        declaration,
        |node| sections_eq_node(tag, attrs, sections, node),
        || sections_to_node(tag, attrs, sections),
        |text| {
            crate::xml::parse_str(text)
                .and_then(|root| from_root(&root, has_declaration(text)))
                .is_some_and(|again| again == *this)
        },
    )
}

// ── Blend spaces ──────────────────────────────────────────────────────────

/// `.bspace` (`<ParaGroup>`) or `.comb` (`<CombinedBlendSpace>`).
#[derive(Debug, Clone)]
pub struct BlendSpace {
    pub has_declaration: bool,
    pub combined: bool,
    pub extra_attrs: Vec<(String, String)>,
    /// Sections in file order: Dimensions, AdditionalExtraction,
    /// ExampleList, Blendable, BlendSpaces, VEGPARAMS, …
    pub sections: Vec<Element>,
    trivia: Option<TypedTrivia>,
}

impl PartialEq for BlendSpace {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration
            && self.combined == other.combined
            && self.extra_attrs == other.extra_attrs
            && self.sections == other.sections
    }
}

impl BlendSpace {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let mut blend = Self::from_root(&crate::xml::parse_str(&text)?, has_declaration(&text))?;
        blend.trivia = TypedTrivia::parse_bytes(bytes, blend.to_node());
        Some(blend)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let mut blend = Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))?;
        blend.trivia = TypedTrivia::parse_str(text, blend.to_node());
        Some(blend)
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        let combined = match root.tag.as_str() {
            "ParaGroup" => false,
            "CombinedBlendSpace" => true,
            _ => return None,
        };
        Some(BlendSpace {
            has_declaration,
            combined,
            extra_attrs: root.attrs.clone(),
            sections: root.children.iter().map(clean_node).collect(),
            trivia: None,
        })
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    #[must_use]
    pub const fn root_tag(&self) -> &'static str {
        if self.combined {
            "CombinedBlendSpace"
        } else {
            "ParaGroup"
        }
    }
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        sections_to_node(self.root_tag(), &self.extra_attrs, &self.sections)
    }
    /// Example animation names (`.bspace`) or referenced blend
    /// spaces (`.comb`).
    /// [`Self::animation_names`] count straight from a
    /// borrowed root: scan counting built (deep-cloned)
    /// the whole typed model just to count. `None` for a
    /// wrong root, exactly like [`Self::from_root`].
    #[must_use]
    pub fn animation_count_in_root(root: &XmlNode) -> Option<usize> {
        if !matches!(root.tag.as_str(), "ParaGroup" | "CombinedBlendSpace") {
            return None;
        }
        Some(
            root.children
                .iter()
                .filter(|s| s.tag == "ExampleList" || s.tag == "BlendSpaces")
                .flat_map(|s| s.children.iter())
                .filter(|child| child.attr("AName").is_some())
                .count(),
        )
    }
    #[must_use]
    pub fn animation_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for section in &self.sections {
            if section.tag == "ExampleList" || section.tag == "BlendSpaces" {
                for child in &section.children {
                    if let Some(name) = child.attr("AName") {
                        out.push(name);
                    }
                }
            }
        }
        out
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || {
            serialize_parts(
                self.root_tag(),
                &self.extra_attrs,
                "",
                &self.sections,
                self.has_declaration,
            )
        })
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        sectioned_trivia_render(
            self.trivia.as_ref(),
            self.has_declaration,
            self.root_tag(),
            &self.extra_attrs,
            &self.sections,
            self,
            Self::from_root,
        )
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = crate::util::ShapeSet::new();
        for (name, _) in &self.extra_attrs {
            out.add("blend space root attribute @{}", name);
        }
        for section in &self.sections {
            let known_entries: &[&str] = match section.tag.as_str() {
                "Dimensions" | "AdditionalExtraction" => &["Param"],
                "ExampleList" => &["Example"],
                "Blendable" => &["Face"],
                "BlendSpaces" => &["BlendSpace"],
                "VEGPARAMS" | "JointList" | "ExamplePseudo" | "VGrid" => &[],
                other => {
                    out.add("unknown blend space section <{}>", other);
                    continue;
                }
            };
            for child in &section.children {
                if !known_entries.contains(&child.tag.as_str()) {
                    out.add2("unknown element <{}> in {}", &child.tag, &section.tag);
                }
                for (name, _) in &child.attrs {
                    let known = match child.tag.as_str() {
                        "Param" => crate::util::sorted_contains(
                            &[
                                "Cells",
                                "ChooseBlendSpace",
                                "EKey",
                                "JointName",
                                "Locked",
                                "Max",
                                "Min",
                                "Name",
                                "ParaScale",
                                "SKey",
                                "Scale",
                                "cells",
                                "deltaextraction",
                                "ekey",
                                "locked",
                                "max",
                                "min",
                                "name",
                                "scale",
                                "skey",
                            ],
                            name,
                        ),
                        "Example" => {
                            name == "AName"
                                || name == "PlaybackScale"
                                || name.starts_with("SetPara")
                        }
                        "Face" => ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"]
                            .contains(&name.as_str()),
                        "BlendSpace" => name == "AName",
                        _ => true,
                    };
                    if !known {
                        out.add2("{} attribute @{}", &child.tag, name);
                    }
                }
            }
        }
        out.finish()
    }
}

// ── Prefabs ───────────────────────────────────────────────────────────────

/// `<Prefab Id="…">` with `<Objects>`, optional `<Tags>` /
/// `<NestedLinks>` sections.
#[derive(Debug, Clone)]
pub struct Prefab {
    pub has_declaration: bool,
    pub attrs: Vec<(String, String)>,
    pub sections: Vec<Element>,
    trivia: Option<TypedTrivia>,
}

impl PartialEq for Prefab {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration
            && self.attrs == other.attrs
            && self.sections == other.sections
    }
}

impl Prefab {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let mut prefab = Self::from_root(&crate::xml::parse_str(&text)?, has_declaration(&text))?;
        prefab.trivia = TypedTrivia::parse_bytes(bytes, prefab.to_node());
        Some(prefab)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let mut prefab = Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))?;
        prefab.trivia = TypedTrivia::parse_str(text, prefab.to_node());
        Some(prefab)
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "Prefab" {
            return None;
        }
        Some(Prefab {
            has_declaration,
            attrs: root.attrs.clone(),
            sections: root.children.iter().map(clean_node).collect(),
            trivia: None,
        })
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        sections_to_node("Prefab", &self.attrs, &self.sections)
    }
    /// `<Object>` entries across `<Objects>` sections.
    /// [`Self::objects`] count from a borrowed root (see
    /// [`BlendSpace::animation_count_in_root`]).
    #[must_use]
    pub fn object_count_in_root(root: &XmlNode) -> Option<usize> {
        if root.tag != "Prefab" {
            return None;
        }
        Some(
            root.children
                .iter()
                .filter(|s| s.tag == "Objects")
                .map(|s| s.children.len())
                .sum(),
        )
    }
    #[must_use]
    pub fn objects(&self) -> Vec<&XmlNode> {
        self.sections
            .iter()
            .filter(|s| s.tag == "Objects")
            .flat_map(|s| s.children.iter())
            .collect()
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || {
            serialize_parts(
                "Prefab",
                &self.attrs,
                "",
                &self.sections,
                self.has_declaration,
            )
        })
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        sectioned_trivia_render(
            self.trivia.as_ref(),
            self.has_declaration,
            "Prefab",
            &self.attrs,
            &self.sections,
            self,
            Self::from_root,
        )
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = crate::util::ShapeSet::new();
        for (name, _) in &self.attrs {
            if !["GenerateHLod", "Id"].contains(&name.as_str()) {
                out.add("Prefab attribute @{}", name);
            }
        }
        for section in &self.sections {
            let known_entries: &[&str] = match section.tag.as_str() {
                "Objects" => &["Object"],
                "Tags" => &["Tag"],
                "NestedLinks" => &["Link"],
                other => {
                    out.add("unknown Prefab section <{}>", other);
                    continue;
                }
            };
            for child in &section.children {
                if !known_entries.contains(&child.tag.as_str()) {
                    out.add2("unknown element <{}> in {}", &child.tag, &section.tag);
                }
                if child.tag == "Object" {
                    for grandchild in &child.children {
                        if !crate::util::sorted_contains(
                            &[
                                "Advanced",
                                "Area",
                                "BBoxProxy",
                                "Brush",
                                "CollisionFiltering",
                                "DofParams",
                                "EntityLinks",
                                "FlowGraph",
                                "Mesh",
                                "Points",
                                "Properties",
                                "Rope",
                                "SoundData",
                            ],
                            &grandchild.tag,
                        ) {
                            out.add("unknown element <{}> in Object", &grandchild.tag);
                        }
                    }
                }
            }
        }
        out.finish()
    }
}

// ── CommandExecutor command lists ─────────────────────────────────────────

/// `<Commands>`: scripted console/wait sequences (perf tests,
/// cutscene captures). Two vanilla files are not well-formed XML
/// (plain-text name/position pairs, unclosed `<Wait>`), so parse
/// failure here is a real vanilla shape, not corruption.
#[derive(Debug, Clone)]
pub struct CommandList {
    pub has_declaration: bool,
    /// Fragment file: bare command elements, no `<Commands>`
    /// wrapper (profiling_points_output.xml).
    pub rootless: bool,
    pub extra_attrs: Vec<(String, String)>,
    pub commands: Vec<Element>,
    trivia: Option<TypedTrivia>,
}

impl PartialEq for CommandList {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration
            && self.rootless == other.rootless
            && self.extra_attrs == other.extra_attrs
            && self.commands == other.commands
    }
}

pub const KNOWN_COMMANDS: &[&str] = &[
    "Console",
    "Shell",
    "Wait",
    "WaitSingleFrame",
    "WaitUntil",
    "WaitUntilReady",
];

impl CommandList {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let mut list = Self::parse_str(&text)?;
        // Re-attach from the original bytes so UTF-16/BOM
        // render back exactly (parse_str saw decoded text).
        list.trivia = if list.rootless {
            TypedTrivia::parse_fragment_bytes(bytes, list.to_node())
        } else {
            TypedTrivia::parse_bytes(bytes, list.to_node())
        };
        Some(list)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        if let Some(root) = crate::xml::parse_str(text)
            && let Some(mut list) = Self::from_root(&root, has_declaration(text))
        {
            list.trivia = TypedTrivia::parse_str(text, list.to_node());
            return Some(list);
        }
        // Rootless fragment: only when the first element is a
        // known command, otherwise this is not a command list.
        let first_tag = text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .strip_prefix('<')
            .and_then(|rest| {
                rest.split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                    .next()
            });
        if !first_tag.is_some_and(|tag| KNOWN_COMMANDS.contains(&tag)) {
            return None;
        }
        let wrapped = format!("<Commands>{text}</Commands>");
        let root = crate::xml::parse_str(&wrapped)?;
        let mut list = Self::from_root(&root, false)?;
        list.rootless = true;
        // Fragment backing: edited saves keep fragment
        // form (no wrapper invented), comments/text between
        // commands survive.
        list.trivia = TypedTrivia::parse_fragment_str(text, list.to_node());
        Some(list)
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "Commands" {
            return None;
        }
        Some(CommandList {
            has_declaration,
            rootless: false,
            extra_attrs: root.attrs.clone(),
            commands: root.children.iter().map(clean_node).collect(),
            trivia: None,
        })
    }
    /// Command count from a borrowed `<Commands>` root
    /// (see [`BlendSpace::animation_count_in_root`]). The
    /// rootless-fragment shape still needs [`Self::parse`].
    #[must_use]
    pub fn command_count_in_root(root: &XmlNode) -> Option<usize> {
        (root.tag == "Commands").then_some(root.children.len())
    }

    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    /// Typed projection; rootless lists project to a
    /// synthetic node whose children are the commands
    /// (the fragment backing's baseline shape).
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        if self.rootless {
            sections_to_node("", &[], &self.commands)
        } else {
            sections_to_node("Commands", &self.extra_attrs, &self.commands)
        }
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        trivia_serialize(
            self.trivia.as_ref(),
            self.has_declaration,
            |node| {
                if self.rootless {
                    node.tag.is_empty() && node.children == self.commands
                } else {
                    sections_eq_node("Commands", &self.extra_attrs, &self.commands, node)
                }
            },
            || self.to_node(),
            |text| {
                if self.rootless {
                    // Verify as a fragment directly: a
                    // leading comment after deleting the
                    // first command is still the same list,
                    // even though parse_str's first-tag
                    // heuristic would not claim the file.
                    let wrapped = format!("<Commands>{text}</Commands>");
                    crate::xml::parse_str(&wrapped)
                        .and_then(|root| Self::from_root(&root, false))
                        .is_some_and(|mut again| {
                            again.rootless = true;
                            again == *self
                        })
                } else {
                    Self::parse_str(text).is_some_and(|again| again == *self)
                }
            },
        )
    }

    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || self.serialize_canonical())
    }
    fn serialize_canonical(&self) -> String {
        if self.rootless {
            let mut out = String::new();
            for command in &self.commands {
                crate::xml::render_node_tab(command, 0, &mut out, false);
                out.push('\n');
            }
            return out;
        }
        serialize_parts(
            "Commands",
            &self.extra_attrs,
            "",
            &self.commands,
            self.has_declaration,
        )
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = crate::util::ShapeSet::new();
        for command in &self.commands {
            if !crate::util::sorted_contains(KNOWN_COMMANDS, &command.tag) {
                out.add("command <{}>", &command.tag);
            }
            for (name, _) in &command.attrs {
                let known = match command.tag.as_str() {
                    "Console" | "Shell" => name == "command",
                    "Wait" => ["seconds", "secondary"].contains(&name.as_str()),
                    "WaitUntil" => crate::util::sorted_contains(
                        &[
                            "cvar",
                            "init",
                            "objectiveName",
                            "quest",
                            "state",
                            "value",
                            "worldTimeHour",
                        ],
                        name,
                    ),
                    _ => true,
                };
                if !known {
                    out.add2("{} attribute @{}", &command.tag, name);
                }
            }
        }
        out.finish()
    }
}

// ── Animation JSON tables ─────────────────────────────────────────────────

/// `Animations/*.json`: `{ "entries": [ … ] }` — compression
/// presets and DBA tables. Entries carry `name` or `path`, a
/// `condition` tree (`and`/`or`/`not`/`inFolder`/`nameContains`/
/// `pathContains`) and optional `settings`. The document is kept
/// as JSON values (game JSON tolerates trailing commas, which
/// the lenient parser in scan already handles).
#[derive(Debug, Clone)]
pub struct AnimJson {
    pub entries: Vec<serde_json::Value>,
    pub extra: Vec<(String, serde_json::Value)>,
    trivia: Option<crate::json_trivia::JsonTrivia>,
}

impl PartialEq for AnimJson {
    fn eq(&self, other: &Self) -> bool {
        // Extra top-level keys are an object: order is
        // not semantic (the raw tree keeps authored order).
        self.entries == other.entries
            && self.extra.len() == other.extra.len()
            && self.extra.iter().all(|pair| other.extra.contains(pair))
    }
}

impl AnimJson {
    /// Parse with a raw-token backing (stage 5): ordered
    /// keys, trailing commas, number/string spelling and
    /// unknown keys survive an edited serialize.
    /// Duplicate keys and other shapes the raw tree
    /// refuses fall back to the lenient model + canonical
    /// serialize. `None` exactly where the lenient parse
    /// or the entries shape declines.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let value = parse_json_lenient(bytes).ok()?;
        let mut doc = Self::from_value(&value)?;
        doc.trivia = crate::json_trivia::JsonTrivia::parse_bytes(bytes, value);
        Some(doc)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let value = parse_json_lenient(text.as_bytes()).ok()?;
        let mut doc = Self::from_value(&value)?;
        doc.trivia = crate::json_trivia::JsonTrivia::parse_str(text, value);
        Some(doc)
    }
    #[must_use]
    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        let object = value.as_object()?;
        let entries = object.get("entries")?.as_array()?.clone();
        Some(AnimJson {
            entries,
            extra: object
                .iter()
                .filter(|(k, _)| *k != "entries")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            trivia: None,
        })
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    /// The model as one JSON value (`entries` + extra
    /// top-level keys; object key order is the serde
    /// map's, the raw tree keeps the authored order).
    #[must_use]
    pub fn to_value(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        map.insert(
            "entries".to_owned(),
            serde_json::Value::Array(self.entries.clone()),
        );
        for (key, value) in &self.extra {
            map.insert(key.clone(), value.clone());
        }
        serde_json::Value::Object(map)
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || self.serialize_canonical())
    }
    fn serialize_canonical(&self) -> String {
        let mut out =
            serde_json::to_string_pretty(&self.to_value()).unwrap_or_else(|_| "{}".to_owned());
        out.push('\n');
        out
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        let trivia = self.trivia.as_ref()?;
        let current = self.to_value();
        trivia.render(&current, |text| {
            parse_json_lenient(text.as_bytes()).is_ok_and(|again| again == current)
        })
    }
    /// Entry count from a borrowed JSON value: scan
    /// counting cloned every entry and extra value just
    /// to count. `None` exactly where [`Self::from_value`]
    /// declines.
    #[must_use]
    pub fn entry_count_in_value(value: &serde_json::Value) -> Option<usize> {
        Some(value.as_object()?.get("entries")?.as_array()?.len())
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = crate::util::ShapeSet::new();
        for (key, _) in &self.extra {
            out.add_quoted("top-level key {}", key);
        }
        for entry in &self.entries {
            let Some(object) = entry.as_object() else {
                out.add_const("entry is not an object");
                continue;
            };
            for key in object.keys() {
                if !["condition", "name", "path", "settings"].contains(&key.as_str()) {
                    out.add_quoted("entry key {}", key);
                }
            }
            if let Some(condition) = object.get("condition") {
                novel_condition(condition, &mut out);
            }
        }
        out.finish()
    }
}

fn novel_condition<'a>(value: &'a serde_json::Value, out: &mut crate::util::ShapeSet<'a>) {
    let Some(object) = value.as_object() else {
        out.add_const("condition is not an object");
        return;
    };
    for (key, inner) in object {
        match key.as_str() {
            "and" | "or" => {
                if let Some(conditions) = inner.get("conditions").and_then(|c| c.as_array()) {
                    for condition in conditions {
                        novel_condition(condition, out);
                    }
                }
            }
            "not" => novel_condition(inner, out),
            "inFolder" | "nameContains" | "pathContains" | "hasTags" => {}
            other => {
                out.add_quoted("condition operator {}", other);
            }
        }
    }
}

mod scene;
pub use scene::{
    scene_row_mut, scene_summary, valid_transform, SceneField, SceneKind, SceneRef, SceneRefKind,
    SceneRow, SceneSummary,
};

mod typed;
pub use typed::{typed_summary, TypedKind, TypedSummary};

mod skald_graph;
pub use skald_graph::{skald_graph, SkaldGraph, SkaldGraphEdge, SkaldGraphNode};

#[cfg(test)]
mod tests;

// ── Character definitions ─────────────────────────────────────────────────

/// `.cdf`: `<CharacterDefinition>` with `<Model>` and
/// `<AttachmentList><Attachment Type AName Binding Material …>`.
#[derive(Debug, Clone)]
pub struct CharacterDefinition {
    pub has_declaration: bool,
    pub extra_attrs: Vec<(String, String)>,
    pub sections: Vec<Element>,
    trivia: Option<TypedTrivia>,
}

impl PartialEq for CharacterDefinition {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration
            && self.extra_attrs == other.extra_attrs
            && self.sections == other.sections
    }
}

impl CharacterDefinition {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let mut cdf = Self::from_root(&crate::xml::parse_str(&text)?, has_declaration(&text))?;
        cdf.trivia = TypedTrivia::parse_bytes(bytes, cdf.to_node());
        Some(cdf)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let mut cdf = Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))?;
        cdf.trivia = TypedTrivia::parse_str(text, cdf.to_node());
        Some(cdf)
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "CharacterDefinition" {
            return None;
        }
        Some(CharacterDefinition {
            has_declaration,
            extra_attrs: root.attrs.clone(),
            sections: root.children.iter().map(clean_node).collect(),
            trivia: None,
        })
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        sections_to_node("CharacterDefinition", &self.extra_attrs, &self.sections)
    }
    /// `<Attachment>` entries across `<AttachmentList>` sections.
    /// [`Self::attachments`] count from a borrowed root
    /// (see [`BlendSpace::animation_count_in_root`]).
    #[must_use]
    pub fn attachment_count_in_root(root: &XmlNode) -> Option<usize> {
        if root.tag != "CharacterDefinition" {
            return None;
        }
        Some(
            root.children
                .iter()
                .filter(|s| s.tag == "AttachmentList")
                .map(|s| s.children.len())
                .sum(),
        )
    }
    #[must_use]
    pub fn attachments(&self) -> Vec<&XmlNode> {
        self.sections
            .iter()
            .filter(|s| s.tag == "AttachmentList")
            .flat_map(|s| s.children.iter())
            .collect()
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || {
            serialize_parts(
                "CharacterDefinition",
                &self.extra_attrs,
                "",
                &self.sections,
                self.has_declaration,
            )
        })
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        sectioned_trivia_render(
            self.trivia.as_ref(),
            self.has_declaration,
            "CharacterDefinition",
            &self.extra_attrs,
            &self.sections,
            self,
            Self::from_root,
        )
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        // Same registry row the generic GameXml check uses, so
        // both paths agree (Modifiers/ShapeDeformation included)
        // — without deep-cloning the whole tree into a GameXml.
        game_xml_novel_shapes("CharacterDefinition", &self.sections)
    }
}
// ── Generic game XML ──────────────────────────────────────────────────────

/// A game XML document whose root is in the known-shape
/// registry below (BehaviorTrees, level `Objects`, unregistered
/// `database` tables, `Head` poses, `.chrparams`, Mannequin
/// companion XML, and the long tail of config/library formats).
/// Typed as root + sections + entries with verbatim attributes;
/// `novel_shapes()` flags child/row shapes beyond the full-game
/// audit the registry was built from (2026-12-16).
#[derive(Debug, Clone)]
pub struct GameXml {
    pub has_declaration: bool,
    pub root: XmlNode,
    trivia: Option<TypedTrivia>,
}

impl PartialEq for GameXml {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration && self.root == other.root
    }
}

impl GameXml {
    /// Bare model, no backing (canonical serialize).
    #[must_use]
    pub const fn new(has_declaration: bool, root: XmlNode) -> Self {
        GameXml {
            has_declaration,
            root,
            trivia: None,
        }
    }
    /// Trivia-first parse (stage 4): the model root is
    /// the document's own projection, so a large graph
    /// is built once beside the trivia tree — no
    /// semantic parse + clean clone + baseline clone.
    /// Forgiving-loader-only shapes fall back to the
    /// semantic parse and canonical serialize.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if let Some(trivia) = TypedTrivia::parse_bytes_exact(bytes) {
            let root = trivia.projection()?;
            known_game_xml(&root.tag)?;
            return Some(GameXml {
                has_declaration: trivia.doc().has_declaration(),
                root,
                trivia: Some(trivia),
            });
        }
        let text = crate::xml::decode_bytes(bytes)?;
        Self::from_root(&crate::xml::parse_str(&text)?, has_declaration(&text))
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        if let Some(trivia) = TypedTrivia::parse_str_exact(text) {
            let root = trivia.projection()?;
            known_game_xml(&root.tag)?;
            return Some(GameXml {
                has_declaration: trivia.doc().has_declaration(),
                root,
                trivia: Some(trivia),
            });
        }
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        known_game_xml(&root.tag)?;
        Some(GameXml {
            has_declaration,
            root: clean_node(root),
            trivia: None,
        })
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    /// Entry count: grandchildren across sections (rows), or
    /// sections when there are none.
    /// [`Self::entry_count`] from a borrowed root (see
    /// [`BlendSpace::animation_count_in_root`]).
    #[must_use]
    pub fn entry_count_in_root(root: &XmlNode) -> Option<usize> {
        known_game_xml(&root.tag)?;
        let rows: usize = root.children.iter().map(|c| c.children.len()).sum();
        Some(if rows == 0 { root.children.len() } else { rows })
    }
    #[must_use]
    pub fn entry_count(&self) -> usize {
        let rows: usize = self.root.children.iter().map(|c| c.children.len()).sum();
        if rows == 0 {
            self.root.children.len()
        } else {
            rows
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || {
            serialize_root(&self.root, self.has_declaration)
        })
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        let trivia = self.trivia.as_ref()?;
        if self.has_declaration != trivia.doc().has_declaration() {
            return None;
        }
        trivia.render_exact(&self.root, |text| {
            crate::xml::parse_str(text).is_some_and(|root| {
                known_game_xml(&root.tag).is_some() && clean_node(&root) == self.root
            })
        })
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        game_xml_novel_shapes(&self.root.tag, &self.root.children)
    }
}

/// Registry check shared by [`GameXml`] and
/// `CharacterDefinition`. Children and rows are sorted
/// tables, so membership is a binary search — building a
/// hash set of up to ~2k registry rows per call (the old
/// shape) cost more than the check on small documents, and
/// unknown rows repeated per row formatted before deduping.
fn game_xml_novel_shapes(root_tag: &str, children: &[XmlNode]) -> Vec<String> {
    let Some(shape) = known_game_xml(root_tag) else {
        return vec![format!("unknown root <{root_tag}>")];
    };
    let mut out = crate::util::ShapeSet::new();
    for child in children {
        if !shape.children_open && !crate::util::sorted_contains(shape.children, &child.tag) {
            out.add2("unknown element <{}> in {}", &child.tag, root_tag);
        }
        if shape.rows_open {
            continue;
        }
        for grandchild in &child.children {
            // Compare each registry row against the virtual
            // `child/grandchild` string without building it.
            let known = shape
                .rows
                .binary_search_by(|row| {
                    row.bytes().cmp(
                        child
                            .tag
                            .bytes()
                            .chain(std::iter::once(b'/'))
                            .chain(grandchild.tag.bytes()),
                    )
                })
                .is_ok();
            if !known {
                out.add3(
                    "unknown row {}/{} in {}",
                    &child.tag,
                    &grandchild.tag,
                    root_tag,
                );
            }
        }
    }
    out.finish()
}

/// Known child/row shapes per root tag, from the full-game
/// `--audit-unused` of 2026-12-16. Regenerate when a new audit
/// shows new families; novel shapes are findings, not failures.
#[must_use]
pub fn known_game_xml(root: &str) -> Option<&'static GameXmlShape> {
    // Registry is kept sorted by root (test-asserted); this
    // runs per XML file at collect/scan time.
    GAME_XML_REGISTRY
        .binary_search_by(|shape| shape.root.cmp(root))
        .ok()
        .map(|i| &GAME_XML_REGISTRY[i])
}

/// Known shapes for one root tag. `children_open`/`rows_open`
/// mean the audit signature was capped, so that level is not
/// shape-checked (dynamic names, e.g. GlobalEnums entries).
#[derive(Debug)]
pub struct GameXmlShape {
    pub root: &'static str,
    pub children: &'static [&'static str],
    pub rows: &'static [&'static str],
    pub children_open: bool,
    pub rows_open: bool,
}

impl GameXmlShape {
    const fn new(
        root: &'static str,
        children: &'static [&'static str],
        rows: &'static [&'static str],
        children_open: bool,
        rows_open: bool,
    ) -> Self {
        Self {
            root,
            children,
            rows,
            children_open,
            rows_open,
        }
    }
}

mod game_xml_registry;
use game_xml_registry::GAME_XML_REGISTRY;

// ── Skald quest/dialog databases ──────────────────────────────────────────

/// `<Database Name="…"><Skald>…</Skald></Database>`: quest,
/// dialog and gameplay graph files (24k in the full game).
/// Entries are typed by kind (Module/Dialog/Quest/Project/…)
/// with verbatim attributes and preserved section subtrees
/// (Nodes/Ports/Dialogue/Definitions/…); graph accessors count
/// vertices, edges and responses without modelling every node
/// type. `novel_shapes()` flags unknown entry kinds/sections
/// beyond the Quest sample set.
#[derive(Debug, Clone)]
pub struct SkaldDatabase {
    pub has_declaration: bool,
    pub attrs: Vec<(String, String)>,
    pub skald_attrs: Vec<(String, String)>,
    pub entries: Vec<Element>,
    pub extra_children: Vec<XmlNode>,
    trivia: Option<TypedTrivia>,
}

impl PartialEq for SkaldDatabase {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration
            && self.attrs == other.attrs
            && self.skald_attrs == other.skald_attrs
            && self.entries == other.entries
            && self.extra_children == other.extra_children
    }
}

impl SkaldDatabase {
    /// Trivia-first parse (stage 4), like [`GameXml::parse`]:
    /// entries move out of the document projection, no
    /// deep clone beside the trivia tree at graph scale.
    /// Forgiving-loader-only shapes fall back semantic +
    /// canonical.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if let Some(trivia) = TypedTrivia::parse_bytes_exact(bytes) {
            let root = trivia.projection()?;
            let mut db = Self::from_root_owned(root, trivia.doc().has_declaration())?;
            db.trivia = Some(trivia);
            return Some(db);
        }
        let text = crate::xml::decode_bytes(bytes)?;
        Self::from_root(&crate::xml::parse_str(&text)?, has_declaration(&text))
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        if let Some(trivia) = TypedTrivia::parse_str_exact(text) {
            let root = trivia.projection()?;
            let mut db = Self::from_root_owned(root, trivia.doc().has_declaration())?;
            db.trivia = Some(trivia);
            return Some(db);
        }
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        Self::from_root_owned(clean_node(root), has_declaration)
    }
    /// Owned-root construction: children move into
    /// entries/extras (cleaned in place), extras in
    /// `from_root` order — non-`<Skald>` children in
    /// document order, then any second `<Skald>` subtree
    /// (preserved and flagged novel, never dropped).
    fn from_root_owned(root: XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "Database" {
            return None;
        }
        let XmlNode {
            attrs, children, ..
        } = root;
        let mut children = children.into_iter();
        let mut extra_children: Vec<XmlNode> = Vec::new();
        let mut extra_skald: Vec<XmlNode> = Vec::new();
        let mut skald: Option<XmlNode> = None;
        for child in &mut children {
            if child.tag == "Skald" && skald.is_none() {
                skald = Some(child);
            } else if child.tag == "Skald" {
                extra_skald.push(child);
            } else {
                extra_children.push(child);
            }
        }
        let skald = skald?;
        extra_children.extend(extra_skald);
        Some(SkaldDatabase {
            has_declaration,
            attrs,
            skald_attrs: skald.attrs,
            entries: skald.children,
            extra_children,
            trivia: None,
        })
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }
    /// Typed projection in document shape (extras after
    /// the first `<Skald>`; the trivia diff sync keeps
    /// them in their authored positions).
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        let mut skald = XmlNode::new("Skald");
        skald.attrs.clone_from(&self.skald_attrs);
        skald.children.clone_from(&self.entries);
        let mut root = XmlNode::new("Database");
        root.attrs.clone_from(&self.attrs);
        root.children.push(skald);
        root.children.extend(self.extra_children.iter().cloned());
        root
    }
    /// Entry count from a borrowed root (see
    /// [`BlendSpace::animation_count_in_root`]): first
    /// `<Skald>` child's children.
    #[must_use]
    pub fn entry_count_in_root(root: &XmlNode) -> Option<usize> {
        if root.tag != "Database" {
            return None;
        }
        root.children
            .iter()
            .find(|c| c.tag == "Skald")
            .map(|skald| skald.children.len())
    }

    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_with(self.trivia_render(), || self.serialize_canonical())
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        serialize_bytes_with(self.trivia_render(), || self.serialize_canonical())
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        let trivia = self.trivia.as_ref()?;
        if self.has_declaration != trivia.doc().has_declaration() {
            return None;
        }
        if self.matches_doc(trivia) {
            return Some(trivia.render_unedited());
        }
        // Current projection in authored document order:
        // extras keep their positions (the model's
        // extras-after-Skald order is a projection
        // artifact, not a move the user made). Doc extras
        // match model extras by exact projection, then
        // leftover pairs in order (an edited extra keeps
        // its place); added extras append.
        let mut current = XmlNode::new("Database");
        current.attrs.clone_from(&self.attrs);
        let mut skald_node = Some(XmlNode::new("Skald"));
        if let Some(node) = &mut skald_node {
            node.attrs.clone_from(&self.skald_attrs);
            node.children.clone_from(&self.entries);
        }
        if let Some(root) = trivia.doc().root() {
            // Root/<Skald> text has no model slot: carry
            // the authored text so diff sync does not
            // delete it on an edited save.
            root.text_content().trim().clone_into(&mut current.text);
            // Exact matches first; leftover model extras
            // then pair into unmatched doc positions in
            // order (edited/added extra keeps a place),
            // remaining added extras append.
            let doc_children: Vec<&crate::xml::trivia::TriviaElement> =
                root.element_children().collect();
            let mut used = vec![false; self.extra_children.len()];
            let mut exact: Vec<Option<usize>> = vec![None; doc_children.len()];
            let mut skald_seen = false;
            for (pos, child) in doc_children.iter().enumerate() {
                if child.tag() == "Skald" && !skald_seen {
                    skald_seen = true;
                    continue;
                }
                if let Some(i) = self
                    .extra_children
                    .iter()
                    .enumerate()
                    .find(|(i, extra)| !used[*i] && child.projection_eq(extra))
                    .map(|(i, _)| i)
                {
                    used[i] = true;
                    exact[pos] = Some(i);
                }
            }
            let mut leftover = self
                .extra_children
                .iter()
                .enumerate()
                .filter(|(i, _)| !used[*i])
                .map(|(_, extra)| extra);
            let mut skald_placed = false;
            for (pos, child) in doc_children.iter().enumerate() {
                if child.tag() == "Skald" && !skald_placed {
                    if let Some(mut node) = skald_node.take() {
                        child.text_content().trim().clone_into(&mut node.text);
                        current.children.push(node);
                    }
                    skald_placed = true;
                } else if let Some(i) = exact[pos] {
                    current.children.push(self.extra_children[i].clone());
                } else if let Some(extra) = leftover.next() {
                    current.children.push(extra.clone());
                }
            }
            if let Some(node) = skald_node.take() {
                current.children.push(node);
            }
            current.children.extend(leftover.cloned());
        } else {
            current = self.to_node();
        }
        trivia.render_exact(&current, |text| {
            crate::xml::parse_str(text)
                .and_then(|root| Self::from_root(&root, has_declaration(text)))
                .is_some_and(|again| again == *self)
        })
    }
    /// Allocation-free unedited check against the trivia
    /// document (entries/extras compared by projection,
    /// extras in `from_root` order).
    fn matches_doc(&self, trivia: &TypedTrivia) -> bool {
        let Some(root) = trivia.doc().root() else {
            return false;
        };
        if root.tag() != "Database" || !attrs_match(root, &self.attrs) {
            return false;
        }
        let mut skald = None;
        let mut extras: Vec<&crate::xml::trivia::TriviaElement> = Vec::new();
        let mut extra_skald: Vec<&crate::xml::trivia::TriviaElement> = Vec::new();
        for child in root.element_children() {
            if child.tag() == "Skald" && skald.is_none() {
                skald = Some(child);
            } else if child.tag() == "Skald" {
                extra_skald.push(child);
            } else {
                extras.push(child);
            }
        }
        extras.extend(extra_skald);
        let Some(skald) = skald else {
            return false;
        };
        attrs_match(skald, &self.skald_attrs)
            && skald.element_children().count() == self.entries.len()
            && skald
                .element_children()
                .zip(&self.entries)
                .all(|(element, entry)| element.projection_eq(entry))
            && extras.len() == self.extra_children.len()
            && extras
                .iter()
                .zip(&self.extra_children)
                .all(|(element, extra)| element.projection_eq(extra))
    }
    fn serialize_canonical(&self) -> String {
        let mut out = String::new();
        if self.has_declaration {
            out.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
        }
        crate::xml::XmlWriter::tab(&mut out, true).element(
            0,
            "Database",
            self.attrs.iter().map(|(n, v)| (n.as_str(), v.as_str())),
            "",
            true,
            |w| {
                w.element(
                    1,
                    "Skald",
                    self.skald_attrs
                        .iter()
                        .map(|(n, v)| (n.as_str(), v.as_str())),
                    "",
                    !self.entries.is_empty(),
                    |w| w.nodes(&self.entries, 2),
                );
                w.newline();
                w.nodes(&self.extra_children, 1);
            },
        );
        out.push('\n');
        out
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = crate::util::ShapeSet::new();
        for node in &self.extra_children {
            out.add("unknown element <{}> in Database", &node.tag);
        }
        for entry in &self.entries {
            // Kinds and section lists are sorted tables.
            let Ok(i) = SKALD_SECTIONS.binary_search_by(|(kind, _)| kind.cmp(&entry.tag.as_str()))
            else {
                out.add("Skald entry kind <{}>", &entry.tag);
                continue;
            };
            let sections = SKALD_SECTIONS[i].1;
            for child in &entry.children {
                if !crate::util::sorted_contains(sections, &child.tag) {
                    out.add2("unknown section <{}> in Skald {}", &child.tag, &entry.tag);
                }
            }
        }
        out.finish()
    }
}

/// Decoded attribute equality against a trivia element
/// (order included, like the model).
fn attrs_match(element: &crate::xml::trivia::TriviaElement, attrs: &[(String, String)]) -> bool {
    element.attrs().len() == attrs.len()
        && element
            .attrs()
            .iter()
            .zip(attrs)
            .all(|(attr, (name, value))| attr.name() == name && attr.value() == *value)
}

mod skald_sections;
use skald_sections::SKALD_SECTIONS;
