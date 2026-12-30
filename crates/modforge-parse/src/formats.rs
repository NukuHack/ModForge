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
//! canonical serializer. Animation JSON is stage 5.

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
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
        serialize_parts(
            self.root_tag(),
            &self.extra_attrs,
            "",
            &self.sections,
            self.has_declaration,
        )
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        if let Some((_, bytes)) = self.trivia_render() {
            return bytes;
        }
        self.serialize().into_bytes()
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        trivia_serialize(
            self.trivia.as_ref(),
            self.has_declaration,
            |node| sections_eq_node(self.root_tag(), &self.extra_attrs, &self.sections, node),
            || self.to_node(),
            |text| {
                crate::xml::parse_str(text)
                    .and_then(|root| Self::from_root(&root, has_declaration(text)))
                    .is_some_and(|again| again == *self)
            },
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
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
        serialize_parts(
            "Prefab",
            &self.attrs,
            "",
            &self.sections,
            self.has_declaration,
        )
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        if let Some((_, bytes)) = self.trivia_render() {
            return bytes;
        }
        self.serialize().into_bytes()
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        trivia_serialize(
            self.trivia.as_ref(),
            self.has_declaration,
            |node| sections_eq_node("Prefab", &self.attrs, &self.sections, node),
            || self.to_node(),
            |text| {
                crate::xml::parse_str(text)
                    .and_then(|root| Self::from_root(&root, has_declaration(text)))
                    .is_some_and(|again| again == *self)
            },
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
        if let Some((_, bytes)) = self.trivia_render() {
            return bytes;
        }
        self.serialize().into_bytes()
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
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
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
#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::derive_partial_eq_without_eq,
    reason = "serde_json::Value contains f64, so Eq cannot hold"
)]
pub struct AnimJson {
    pub entries: Vec<serde_json::Value>,
    pub extra: Vec<(String, serde_json::Value)>,
}

impl AnimJson {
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
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
        serialize_parts(
            "CharacterDefinition",
            &self.extra_attrs,
            "",
            &self.sections,
            self.has_declaration,
        )
    }
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        if let Some((_, bytes)) = self.trivia_render() {
            return bytes;
        }
        self.serialize().into_bytes()
    }
    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        trivia_serialize(
            self.trivia.as_ref(),
            self.has_declaration,
            |node| {
                sections_eq_node(
                    "CharacterDefinition",
                    &self.extra_attrs,
                    &self.sections,
                    node,
                )
            },
            || self.to_node(),
            |text| {
                crate::xml::parse_str(text)
                    .and_then(|root| Self::from_root(&root, has_declaration(text)))
                    .is_some_and(|again| again == *self)
            },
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
#[derive(Debug, Clone, PartialEq)]
pub struct GameXml {
    pub has_declaration: bool,
    pub root: XmlNode,
}

impl GameXml {
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        known_game_xml(&root.tag)?;
        Some(GameXml {
            has_declaration,
            root: clean_node(root),
        })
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
        serialize_root(&self.root, self.has_declaration)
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
#[derive(Debug, Clone, PartialEq)]
pub struct SkaldDatabase {
    pub has_declaration: bool,
    pub attrs: Vec<(String, String)>,
    pub skald_attrs: Vec<(String, String)>,
    pub entries: Vec<Element>,
    pub extra_children: Vec<XmlNode>,
}

impl SkaldDatabase {
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        if root.tag != "Database" {
            return None;
        }
        let mut skald_iter = root.children.iter().filter(|c| c.tag == "Skald");
        let skald = skald_iter.next()?;
        let mut extra_children: Vec<XmlNode> = root
            .children
            .iter()
            .filter(|c| c.tag != "Skald")
            .map(clean_node)
            .collect();
        // A second <Skald> subtree is preserved (and flagged
        // novel), not silently dropped.
        extra_children.extend(skald_iter.map(clean_node));
        Some(SkaldDatabase {
            has_declaration,
            attrs: root.attrs.clone(),
            skald_attrs: skald.attrs.clone(),
            entries: skald.children.iter().map(clean_node).collect(),
            extra_children,
        })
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

mod skald_sections;
use skald_sections::SKALD_SECTIONS;
