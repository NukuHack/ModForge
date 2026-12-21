//! Typed parsers for smaller game formats found by the
//! accepted-but-unused audit: blend spaces (`.bspace`/`.comb`),
//! prefabs, CommandExecutor command lists, and the animation
//! JSON tables. Same contract as `.adb`/`.mtl`: lossless
//! round-trip, unknown shapes preserved and reported by
//! `novel_shapes()` instead of failing the parse.

use crate::xml::{attr_in, clean_node, XmlNode};

/// One element with verbatim attributes and preserved
/// children. Was a struct identical to [`XmlNode`] with
/// clone conversions both ways; now an alias — sections are
/// cleaned `XmlNode`s (whitespace-only text trimmed on parse).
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
/// `to_xml_node()` deep clone of every section first.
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

fn has_declaration(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("<?xml")
}

// ── Blend spaces ──────────────────────────────────────────────────────────

/// `.bspace` (`<ParaGroup>`) or `.comb` (`<CombinedBlendSpace>`).
#[derive(Debug, Clone, PartialEq)]
pub struct BlendSpace {
    pub has_declaration: bool,
    pub combined: bool,
    pub extra_attrs: Vec<(String, String)>,
    /// Sections in file order: Dimensions, AdditionalExtraction,
    /// ExampleList, Blendable, BlendSpaces, VEGPARAMS, …
    pub sections: Vec<Element>,
}

impl BlendSpace {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_str(&crate::xml::decode_bytes(bytes)?)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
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
        })
    }
    /// Dimension params (the blend axes).
    #[must_use]
    pub fn dimensions(&self) -> Vec<&XmlNode> {
        self.sections
            .iter()
            .filter(|s| s.tag == "Dimensions")
            .flat_map(|s| s.children.iter())
            .collect()
    }
    /// Example animation names (`.bspace`) or referenced blend
    /// spaces (`.comb`).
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
    pub fn to_xml_node(&self) -> XmlNode {
        XmlNode {
            tag: if self.combined {
                "CombinedBlendSpace"
            } else {
                "ParaGroup"
            }
            .to_owned(),
            attrs: self.extra_attrs.clone(),
            children: self.sections.clone(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_parts(
            if self.combined {
                "CombinedBlendSpace"
            } else {
                "ParaGroup"
            },
            &self.extra_attrs,
            "",
            &self.sections,
            self.has_declaration,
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
#[derive(Debug, Clone, PartialEq)]
pub struct Prefab {
    pub has_declaration: bool,
    pub attrs: Vec<(String, String)>,
    pub sections: Vec<Element>,
}

impl Prefab {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_str(&crate::xml::decode_bytes(bytes)?)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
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
        })
    }
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        attr_in(&self.attrs, "Id")
    }
    /// `<Object>` entries across `<Objects>` sections.
    #[must_use]
    pub fn objects(&self) -> Vec<&XmlNode> {
        self.sections
            .iter()
            .filter(|s| s.tag == "Objects")
            .flat_map(|s| s.children.iter())
            .collect()
    }
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        XmlNode {
            tag: "Prefab".to_owned(),
            attrs: self.attrs.clone(),
            children: self.sections.clone(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_parts(
            "Prefab",
            &self.attrs,
            "",
            &self.sections,
            self.has_declaration,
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
#[derive(Debug, Clone, PartialEq)]
pub struct CommandList {
    pub has_declaration: bool,
    /// Fragment file: bare command elements, no `<Commands>`
    /// wrapper (profiling_points_output.xml).
    pub rootless: bool,
    pub extra_attrs: Vec<(String, String)>,
    pub commands: Vec<Element>,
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
        Self::parse_str(&crate::xml::decode_bytes(bytes)?)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        if let Some(root) = crate::xml::parse_str(text)
            && let Some(list) = Self::from_root(&root, has_declaration(text))
        {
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
        })
    }
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        XmlNode {
            tag: "Commands".to_owned(),
            attrs: self.extra_attrs.clone(),
            children: self.commands.clone(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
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
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let value = crate::services::parse_json_lenient(bytes).ok()?;
        Self::from_value(&value)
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
        })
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

#[cfg(test)]
mod tests {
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
        let file = BlendSpace::parse_str(text).unwrap();
        assert!(!file.combined);
        assert_eq!(file.animation_names(), ["walk"]);
        assert!(file.novel_shapes().is_empty(), "{:?}", file.novel_shapes());
        assert_eq!(BlendSpace::parse_str(&file.serialize()), Some(file));

        let comb = BlendSpace::parse_str(
            r#"<CombinedBlendSpace><Dimensions><Param name="MoveSpeed" /></Dimensions><BlendSpaces><BlendSpace AName="a.bspace" /></BlendSpaces></CombinedBlendSpace>"#,
        )
        .unwrap();
        assert!(comb.combined);
        assert_eq!(comb.animation_names(), ["a.bspace"]);
        assert!(BlendSpace::parse_str("<Nope />").is_none());
    }

    #[test]
    fn prefab_and_commands_round_trip() {
        let prefab = Prefab::parse_str(
            r#"<Prefab Id="abc"><Objects><Object EntityClass="AnimalSpawner" Id="x" Name="s" Type="Entity"><Properties RespawnDays="1" /></Object></Objects></Prefab>"#,
        )
        .unwrap();
        assert_eq!(prefab.id(), Some("abc"));
        assert_eq!(prefab.objects().len(), 1);
        assert!(prefab.novel_shapes().is_empty());
        assert_eq!(Prefab::parse_str(&prefab.serialize()), Some(prefab));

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
        let json = AnimJson::parse(
            br#"{"entries": [{"path": "a.dba", "condition": {"and": {"conditions": [{"inFolder": {"path": "a/"}}, {"nameContains": {"substring": "x"}}]}},},],}"#,
        )
        .unwrap();
        assert_eq!(json.entries.len(), 1);
        assert!(json.novel_shapes().is_empty(), "{:?}", json.novel_shapes());
        let novel =
            AnimJson::parse(br#"{"entries": [{"path": "a", "future": 1}], "extra": 2}"#).unwrap();
        assert_eq!(
            novel.novel_shapes(),
            ["entry key \"future\"", "top-level key \"extra\""]
        );
        assert!(AnimJson::parse(br#"{"nope": []}"#).is_none());
    }
}

// ── Character definitions ─────────────────────────────────────────────────

/// `.cdf`: `<CharacterDefinition>` with `<Model>` and
/// `<AttachmentList><Attachment Type AName Binding Material …>`.
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterDefinition {
    pub has_declaration: bool,
    pub extra_attrs: Vec<(String, String)>,
    pub sections: Vec<Element>,
}

impl CharacterDefinition {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_str(&crate::xml::decode_bytes(bytes)?)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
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
        })
    }
    /// `<Attachment>` entries across `<AttachmentList>` sections.
    #[must_use]
    pub fn attachments(&self) -> Vec<&XmlNode> {
        self.sections
            .iter()
            .filter(|s| s.tag == "AttachmentList")
            .flat_map(|s| s.children.iter())
            .collect()
    }
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        XmlNode {
            tag: "CharacterDefinition".to_owned(),
            attrs: self.extra_attrs.clone(),
            children: self.sections.clone(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_parts(
            "CharacterDefinition",
            &self.extra_attrs,
            "",
            &self.sections,
            self.has_declaration,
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
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_str(&crate::xml::decode_bytes(bytes)?)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
    }
    #[must_use]
    pub fn from_root(root: &XmlNode, has_declaration: bool) -> Option<Self> {
        known_game_xml(&root.tag)?;
        Some(GameXml {
            has_declaration,
            root: clean_node(root),
        })
    }
    /// Top-level sections.
    #[must_use]
    pub fn sections(&self) -> &[XmlNode] {
        &self.root.children
    }
    /// Entry count: grandchildren across sections (rows), or
    /// sections when there are none.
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

static GAME_XML_REGISTRY: &[GameXmlShape] = &[
    GameXmlShape { root: "AIFactoryRegistration", children: &["Animal", "NPCActor"], rows: &["Animal/AI", "NPCActor/AI"], children_open: false, rows_open: false },
    GameXmlShape { root: "ATLConfig", children: &["AudioEnvironments", "AudioRTPCs", "AudioSwitches", "AudioTriggers"], rows: &["AudioEnvironments/ATLEnvironment", "AudioRTPCs/ATLRtpc", "AudioSwitches/ATLSwitch", "AudioTriggers/ATLTrigger"], children_open: false, rows_open: false },
    GameXmlShape { root: "ActionMaps", children: &["actionmap"], rows: &["actionmap/action"], children_open: false, rows_open: false },
    GameXmlShape { root: "ActionSpotSystem", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "ActorParams", children: &["FollowCameraSettings", "HitRecoilTable", "LandBob", "LargeObjectInteraction", "LedgeGrabbingParams", "PlayerRotation", "SprintStamina", "StealthKill", "SwimmingParams", "ThermalVision"], rows: &["FollowCameraSettings/Settings", "HitRecoilTable/HitRecoil", "LargeObjectInteraction/Assistance", "LargeObjectInteraction/FrontImpulse", "LargeObjectInteraction/GlobalParams", "LargeObjectInteraction/MPKickableCar", "LargeObjectInteraction/SideImpulse", "LedgeGrabbingParams/LedgeNearByParams", "LedgeGrabbingParams/VaultFrom", "LedgeGrabbingParams/VaultOnto", "LedgeGrabbingParams/VaultOver", "LedgeGrabbingParams/VaultWindow", "PlayerRotation/Crouch", "PlayerRotation/MountedGun", "PlayerRotation/Normal", "PlayerRotation/Sliding", "PlayerRotation/Sprinting", "PlayerRotation/Swim", "SprintStamina/Settings", "StealthKill/DummyPlayer", "StealthKill/Human", "StealthKill/Player", "SwimmingParams/Dolphin", "SwimmingParams/Sprint", "ThermalVision/MP", "ThermalVision/SP"], children_open: true, rows_open: true },
    GameXmlShape { root: "AmbushNPCConfigurations", children: &["classWarfare", "configurations"], rows: &["classWarfare/combination", "configurations/cfg"], children_open: false, rows_open: false },
    GameXmlShape { root: "AmbushPLRConfigurations", children: &["configurations", "randomElements"], rows: &["configurations/cfg", "randomElements/element"], children_open: false, rows_open: false },
    GameXmlShape { root: "AnimEvents", children: &["file"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Attributes", children: &["Attr"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "BanksLibrary", children: &["BanksTemplate"], rows: &["BanksTemplate/Segments"], children_open: false, rows_open: false },
    GameXmlShape { root: "BehaviorTrees", children: &["BehaviorTree"], rows: &["BehaviorTree/EditorData", "BehaviorTree/ForestContainer", "BehaviorTree/Parameters", "BehaviorTree/Root", "BehaviorTree/Variables"], children_open: false, rows_open: false },
    GameXmlShape { root: "Blacklist", children: &["Rem", "Ren"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "CestoolLibrary", children: &["RoadTemplate"], rows: &["RoadTemplate/Segments"], children_open: false, rows_open: false },
    GameXmlShape { root: "CharacterDBAs", children: &["DBAGroup"], rows: &["DBAGroup/DBA"], children_open: false, rows_open: false },
    GameXmlShape { root: "CharacterDefinition", children: &["AttachmentList", "Model", "Modifiers", "ShapeDeformation"], rows: &["AttachmentList/Attachment", "Modifiers/Element"], children_open: false, rows_open: false },
    GameXmlShape { root: "CloudAtlas", children: &["Level"], rows: &["Level/BorderLayers", "Level/CloudLayers"], children_open: false, rows_open: false },
    GameXmlShape { root: "CompressionPolicy", children: &["Alias", "Policy"], rows: &["Policy/Params", "Policy/Range", "Policy/XParams", "Policy/YParams", "Policy/ZParams"], children_open: false, rows_open: false },
    GameXmlShape { root: "CompressionSettingsTable", children: &["Entry"], rows: &["Entry/AutoDeletePosEps", "Entry/AutoDeleteRotEps", "Entry/CompressPosMul", "Entry/CompressRotMul"], children_open: false, rows_open: false },
    GameXmlShape { root: "Console", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "ControllerDef", children: &["FragmentDefs", "FragmentDefsImports", "Fragments", "ScopeContextDefs", "ScopeDefs", "Tags"], rows: &["FragmentDefs/ADLG_Adjuration_sword_up", "FragmentDefs/ADLG_Agree", "FragmentDefs/ADLG_Agree_light", "FragmentDefs/ADLG_AngryIn", "FragmentDefs/ADLG_AngryLeaning_In", "FragmentDefs/ADLG_AngryLeaning_Out", "FragmentDefs/ADLG_AngryOut", "FragmentDefs/ADLG_AngryStanding_In", "FragmentDefs/ADLG_AngryStanding_Out", "FragmentDefs/ADLG_Applause", "FragmentDefs/ADLG_Appoint", "FragmentDefs/ADLG_ArogantIn", "FragmentDefs/ADLG_ArogantOut", "FragmentDefs/ADLG_Backoff", "FragmentDefs/ADLG_BadTouch", "FragmentDefs/ADLG_Bartender_ServeBowlRightToDlg", "FragmentDefs/ADLG_BathAngry_In", "FragmentDefs/ADLG_BathAngry_Out", "FragmentDefs/ADLG_BathSad_In", "FragmentDefs/ADLG_BathSad_Out", "FragmentDefs/ADLG_BeTreated", "FragmentDefs/ADLG_BeardCheck", "FragmentDefs/ADLG_Beckon", "FragmentDefs/ADLG_Bless", "FragmentDefs/ADLG_BodyCheck", "FragmentDefs/ADLG_Bow", "FragmentDefs/ADLG_Bow_light", "FragmentDefs/ADLG_BrabantMercyKilled", "FragmentDefs/ADLG_BrabantSurredering", "FragmentDefs/ADLG_Calm", "FragmentDefs/ADLG_Cameras", "FragmentDefs/ADLG_CampThrowKnifeIn", "FragmentDefs/ADLG_CampThrowKnifeOut", "FragmentDefs/ADLG_CheersSmallBottle_Spawn", "FragmentDefs/ADLG_CheersTankard_Spawn", "FragmentDefs/ADLG_Choose", "FragmentDefs/ADLG_ComeHere", "FragmentDefs/ADLG_Command", "FragmentDefs/ADLG_Confusion", "FragmentDefs/ADLG_Contempt", "FragmentDefs/ADLG_Cough", "FragmentDefs/ADLG_Cross", "FragmentDefs/ADLG_CuttingHairIn", "FragmentDefs/ADLG_DaggerCut_Die", "FragmentDefs/ADLG_DaggerCut_Kill", "FragmentDefs/ADLG_DaggerCut_Side", "FragmentDefs/ADLG_DaggerCut_Torso", "FragmentDefs/ADLG_DaggerThreat", "FragmentDefs/ADLG_Deny", "FragmentDefs/ADLG_Despair", "FragmentDefs/ADLG_Die", "FragmentDefs/ADLG_Disagree", "FragmentDefs/ADLG_Disagree_light", "FragmentDefs/ADLG_Discard", "FragmentDefs/ADLG_Dismiss", "FragmentDefs/ADLG_Disown", "FragmentDefs/ADLG_Dont_know", "FragmentDefs/ADLG_DrawSword", "FragmentDefs/ADLG_DringGoblen_Pick", "FragmentDefs/ADLG_DrinkBeerSuccessfullMaster", "FragmentDefs/ADLG_DrinkBeerSuccessfullSlave", "FragmentDefs/ADLG_DrinkBeerUnsuccessfullMaster", "FragmentDefs/ADLG_DrinkBeerUnsuccessfullSlave", "FragmentDefs/ADLG_DrinkGoblet_Pick", "FragmentDefs/ADLG_DrinkGoblet_Spawn", "FragmentDefs/ADLG_DrinkShot_Spawn", "FragmentDefs/ADLG_DrinkTankard_Fast_Spawn", "FragmentDefs/ADLG_DrinkTankard_Pick", "FragmentDefs/ADLG_DrinkTankard_Spawn", "FragmentDefs/ADLG_DrinkWineSkin_Spawn", "FragmentDefs/ADLG_DyingZacharyDeath", "FragmentDefs/ADLG_DyingZacharyIn", "FragmentDefs/ADLG_DyingZacharyPlayerIn", "FragmentDefs/ADLG_Easy_man", "FragmentDefs/ADLG_Eating", "FragmentDefs/ADLG_Emphasis", "FragmentDefs/ADLG_Enter", "FragmentDefs/ADLG_ExamineCorpse1Body", "FragmentDefs/ADLG_ExamineCorpse1BodyVar1", "FragmentDefs/ADLG_ExamineCorpse1Hands", "FragmentDefs/ADLG_ExamineCorpse1HandsVar1", "FragmentDefs/ADLG_ExamineCorpse1HandsVar2", "FragmentDefs/ADLG_ExamineCorpse1Head", "FragmentDefs/ADLG_ExamineCorpse1HeadTaste", "FragmentDefs/ADLG_ExamineCorpse1HeadTasteVar1", "FragmentDefs/ADLG_ExamineCorpse1HeadTasteVar2", "FragmentDefs/ADLG_ExamineCorpse1HeadVar1", "FragmentDefs/ADLG_ExamineCorpse1Legs", "FragmentDefs/ADLG_ExamineCorpse1LegsVar1", "FragmentDefs/ADLG_ExamineCorpse1ToCorpse2", "FragmentDefs/ADLG_ExamineCorpse1Torso", "FragmentDefs/ADLG_ExamineCorpse1TorsoVar1", "FragmentDefs/ADLG_ExamineCorpse2Body", "FragmentDefs/ADLG_ExamineCorpse2BodyVar1", "FragmentDefs/ADLG_ExamineCorpse2Hands", "FragmentDefs/ADLG_ExamineCorpse2Head", "FragmentDefs/ADLG_ExamineCorpse2HeadTaste", "FragmentDefs/ADLG_ExamineCorpse2HeadVar1", "FragmentDefs/ADLG_ExamineCorpse2HeadVar2", "FragmentDefs/ADLG_ExamineCorpse2Legs", "FragmentDefs/ADLG_ExamineCorpse2LegsVar1", "FragmentDefs/ADLG_ExamineCorpse2LegsVar2", "FragmentDefs/ADLG_ExamineCorpse2ToCorpse1", "FragmentDefs/ADLG_ExamineCorpse2Torso", "FragmentDefs/ADLG_ExamineCorpse2TorsoVar1", "FragmentDefs/ADLG_FA_Annoyed", "FragmentDefs/ADLG_FA_Awkward", "FragmentDefs/ADLG_FA_Chew", "FragmentDefs/ADLG_FA_CombatGesture", "FragmentDefs/ADLG_FA_Cough", "FragmentDefs/ADLG_FA_Disgust", "FragmentDefs/ADLG_FA_DisgustTaste", "FragmentDefs/ADLG_FA_EyebrowRaise_Left", "FragmentDefs/ADLG_FA_EyebrowRaise_Right", "FragmentDefs/ADLG_FA_EyebrowsRaise", "FragmentDefs/ADLG_FA_GiveUpTalk", "FragmentDefs/ADLG_FA_Haha", "FragmentDefs/ADLG_FA_HahaEvil", "FragmentDefs/ADLG_FA_HitReaction", "FragmentDefs/ADLG_FA_Hmm", "FragmentDefs/ADLG_FA_HmmSuspicious", "FragmentDefs/ADLG_FA_IDontKnow", "FragmentDefs/ADLG_FA_Idle_angry1", "FragmentDefs/ADLG_FA_Idle_angry3", "FragmentDefs/ADLG_FA_Idle_arrogant1", "FragmentDefs/ADLG_FA_Idle_arrogant3", "FragmentDefs/ADLG_FA_Idle_confusion1", "FragmentDefs/ADLG_FA_Idle_confusion3", "FragmentDefs/ADLG_FA_Idle_happy1", "FragmentDefs/ADLG_FA_Idle_happy3", "FragmentDefs/ADLG_FA_Idle_nervous1", "FragmentDefs/ADLG_FA_Idle_nervous3", "FragmentDefs/ADLG_FA_Idle_neutral1", "FragmentDefs/ADLG_FA_Idle_sad1", "FragmentDefs/ADLG_FA_Idle_sad3", "FragmentDefs/ADLG_FA_Idle_thinking1", "FragmentDefs/ADLG_FA_Idle_thinking3", "FragmentDefs/ADLG_FA_Laugh", "FragmentDefs/ADLG_FA_OpenMouth", "FragmentDefs/ADLG_FA_Sigh", "FragmentDefs/ADLG_FA_Smile", "FragmentDefs/ADLG_FA_SmileForced", "FragmentDefs/ADLG_FA_SmileTeeth", "FragmentDefs/ADLG_FA_Surprise", "FragmentDefs/ADLG_FA_Suspicious", "FragmentDefs/ADLG_FA_Test", "FragmentDefs/ADLG_FA_Wink", "FragmentDefs/ADLG_FA_WinkSurprised", "FragmentDefs/ADLG_Focus", "FragmentDefs/ADLG_Foreshow", "FragmentDefs/ADLG_Frustration", "FragmentDefs/ADLG_Future", "FragmentDefs/ADLG_GentleSitting", "FragmentDefs/ADLG_Gesture", "FragmentDefs/ADLG_Give", "FragmentDefs/ADLG_GovernorCommand", "FragmentDefs/ADLG_Grandeur", "FragmentDefs/ADLG_HairCheck", "FragmentDefs/ADLG_HammerHit_Die", "FragmentDefs/ADLG_HammerHit_Kill", "FragmentDefs/ADLG_HammerHit_Knee", "FragmentDefs/ADLG_HammerHit_Side", "FragmentDefs/ADLG_HammerThreat", "FragmentDefs/ADLG_HealingBedTyphusFemaleLeftIn", "FragmentDefs/ADLG_HealingBedTyphusFemaleLeftOut", "FragmentDefs/ADLG_HealingBedTyphusFemaleLeftTreat", "FragmentDefs/ADLG_HealingLeft_Aligned_In", "FragmentDefs/ADLG_HealingLeft_Aligned_Out", "FragmentDefs/ADLG_HealingLeft_In", "FragmentDefs/ADLG_HealingRight_In", "FragmentDefs/ADLG_Healing_Out", "FragmentDefs/ADLG_Hold_Sword_In", "FragmentDefs/ADLG_Hold_Sword_Out", "FragmentDefs/ADLG_InjuredHerbalistDying", "FragmentDefs/ADLG_Injury", "FragmentDefs/ADLG_Injury_Belly", "FragmentDefs/ADLG_Injury_Leg", "FragmentDefs/ADLG_Injury_Shoulder", "FragmentDefs/ADLG_Intense", "FragmentDefs/ADLG_Intense_Unpolished", "FragmentDefs/ADLG_Introduction", "FragmentDefs/ADLG_Kiss", "FragmentDefs/ADLG_KneelNoSword", "FragmentDefs/ADLG_KneelNoSword_in", "FragmentDefs/ADLG_KneelNoSword_out", "FragmentDefs/ADLG_Kneel_in", "FragmentDefs/ADLG_Kneel_in_noAlign", "FragmentDefs/ADLG_Kneel_out", "FragmentDefs/ADLG_Kneel_raisedHand_in", "FragmentDefs/ADLG_Kneel_raisedHand_out", "FragmentDefs/ADLG_Kneel_raisedHand_outToDefault", "FragmentDefs/ADLG_Knock", "FragmentDefs/ADLG_Laugh", "FragmentDefs/ADLG_LeanIn", "FragmentDefs/ADLG_Leave", "FragmentDefs/ADLG_Leave_Fast", "FragmentDefs/ADLG_LetterIn", "FragmentDefs/ADLG_LetterOut", "FragmentDefs/ADLG_LetterPickup", "FragmentDefs/ADLG_Listen", "FragmentDefs/ADLG_Little_Gest", "FragmentDefs/ADLG_LookLeft", "FragmentDefs/ADLG_LookUp", "FragmentDefs/ADLG_Look_around", "FragmentDefs/ADLG_LookingAtArtifact", "FragmentDefs/ADLG_LuteSit", "FragmentDefs/ADLG_LuteSitBreak", "FragmentDefs/ADLG_LuteSitPlay", "FragmentDefs/ADLG_LyingHarmed_In", "FragmentDefs/ADLG_LyingHarmed_Out", "FragmentDefs/ADLG_Me", "FragmentDefs/ADLG_NoScopeHolder_DoNotUseOrDelete", "FragmentDefs/ADLG_Nod", "FragmentDefs/ADLG_PatChest", "FragmentDefs/ADLG_PatForhead", "FragmentDefs/ADLG_Piss", "FragmentDefs/ADLG_PliersClamp_Die", "FragmentDefs/ADLG_PliersClamp_Kill", "FragmentDefs/ADLG_PliersClamp_Pull", "FragmentDefs/ADLG_PliersClamp_Twist", "FragmentDefs/ADLG_PliersThreat", "FragmentDefs/ADLG_Point", "FragmentDefs/ADLG_PoseAsALumberjack_In", "FragmentDefs/ADLG_PoseAsALumberjack_Out", "FragmentDefs/ADLG_PoseAsLumberJack_In", "FragmentDefs/ADLG_PoseAsLumberJack_Out", "FragmentDefs/ADLG_Pour", "FragmentDefs/ADLG_PourAndDrink", "FragmentDefs/ADLG_PourAndDrink_cup", "FragmentDefs/ADLG_Pour_cup", "FragmentDefs/ADLG_PraiseDog", "FragmentDefs/ADLG_Pray_In", "FragmentDefs/ADLG_Pray_Out", "FragmentDefs/ADLG_PretendedHammerStrike", "FragmentDefs/ADLG_Punch", "FragmentDefs/ADLG_PunchHard", "FragmentDefs/ADLG_QuestDrink_VAR", "FragmentDefs/ADLG_Quest_CorpseSearchBody", "FragmentDefs/ADLG_Quest_CorpseSearchHead", "FragmentDefs/ADLG_Quest_CorpseSearchLegs", "FragmentDefs/ADLG_Quest_CorpseSearchPullSheet", "FragmentDefs/ADLG_Quest_CorpseSearchStink", "FragmentDefs/ADLG_Quest_HugLong", "FragmentDefs/ADLG_Quest_HugShort", "FragmentDefs/ADLG_Quest_MaleRestingGround", "FragmentDefs/ADLG_Quest_MaleRestingGroundIn", "FragmentDefs/ADLG_Quest_MaleRestingGroundOut", "FragmentDefs/ADLG_Quest_MaleSittingGroundIn", "FragmentDefs/ADLG_Quest_MaleSittingPlayingFlute", "FragmentDefs/ADLG_Quest_MaleSittingPlayingFluteIn", "FragmentDefs/ADLG_Quest_MaleSittingPlayingFluteOut", "FragmentDefs/ADLG_Quest_MaleStandCorpse", "FragmentDefs/ADLG_Quest_MaleStandHeron", "FragmentDefs/ADLG_Quest_MaleStrangeWalk", "FragmentDefs/ADLG_Quest_NervousStand", "FragmentDefs/ADLG_Quest_PickMagicArrowFail", "FragmentDefs/ADLG_Quest_PickMagicArrowShovel", "FragmentDefs/ADLG_Quest_PickMagicArrowSucces", "FragmentDefs/ADLG_Quest_ShowingDagger", "FragmentDefs/ADLG_Quest_ShowingLngsw", "FragmentDefs/ADLG_Quest_SlappingMaster01", "FragmentDefs/ADLG_Quest_SlappingMaster02", "FragmentDefs/ADLG_Quest_SlappingSlave01", "FragmentDefs/ADLG_Quest_SlappingSlave02", "FragmentDefs/ADLG_Quit", "FragmentDefs/ADLG_Reading_fail", "FragmentDefs/ADLG_Reading_success", "FragmentDefs/ADLG_Repent", "FragmentDefs/ADLG_SadTouch", "FragmentDefs/ADLG_Scratch", "FragmentDefs/ADLG_Shout", "FragmentDefs/ADLG_ShowBook", "FragmentDefs/ADLG_ShowBookIn", "FragmentDefs/ADLG_ShowBookOut", "FragmentDefs/ADLG_ShowPaper", "FragmentDefs/ADLG_ShowingArtifact", "FragmentDefs/ADLG_Slap", "FragmentDefs/ADLG_SlapHard", "FragmentDefs/ADLG_Smile", "FragmentDefs/ADLG_Speak", "FragmentDefs/ADLG_Spit", "FragmentDefs/ADLG_Standoff", "FragmentDefs/ADLG_StartFistFight_GetPunched", "FragmentDefs/ADLG_StartFistFight_Punch", "FragmentDefs/ADLG_Startle", "FragmentDefs/ADLG_Stingy_Out", "FragmentDefs/ADLG_Success", "FragmentDefs/ADLG_Surprised", "FragmentDefs/ADLG_Surprised_light", "FragmentDefs/ADLG_Sword_out_appoint", "FragmentDefs/ADLG_Take", "FragmentDefs/ADLG_Terminate", "FragmentDefs/ADLG_Think", "FragmentDefs/ADLG_Threat", "FragmentDefs/ADLG_Throw_Pouch", "FragmentDefs/ADLG_Throw_Up", "FragmentDefs/ADLG_TorturerDagger_In", "FragmentDefs/ADLG_TorturerDagger_Out", "FragmentDefs/ADLG_TorturerHammer_In", "FragmentDefs/ADLG_TorturerHammer_Out", "FragmentDefs/ADLG_TorturerPliers_In", "FragmentDefs/ADLG_TorturerPliers_Out", "FragmentDefs/ADLG_Torturer_In", "FragmentDefs/ADLG_Torturer_Out", "FragmentDefs/ADLG_Transfer", "FragmentDefs/ADLG_TurnLeft135", "FragmentDefs/ADLG_TurnLeft180", "FragmentDefs/ADLG_TurnLeft45", "FragmentDefs/ADLG_TurnLeft90", "FragmentDefs/ADLG_TurnRight135", "FragmentDefs/ADLG_TurnRight180", "FragmentDefs/ADLG_TurnRight45", "FragmentDefs/ADLG_TurnRight90", "FragmentDefs/ADLG_WakingSlap", "FragmentDefs/ADLG_WalkForward", "FragmentDefs/ADLG_Warning", "FragmentDefs/ADLG_WashBody", "FragmentDefs/ADLG_WashHand", "FragmentDefs/ADLG_WashLeg", "FragmentDefs/ADLG_WashLong", "FragmentDefs/ADLG_WashShort", "FragmentDefs/ADLG_Wave", "FragmentDefs/ADLG_WeaponDraw", "FragmentDefs/ADLG_Whisper", "FragmentDefs/ADLG_WindowIn", "FragmentDefs/ADLG_WindowLeaning", "FragmentDefs/ADLG_WindowOut", "FragmentDefs/ADLG_WineDealing", "FragmentDefs/ADLG_WoundedLying_In", "FragmentDefs/ADLG_Writing", "FragmentDefs/ADLG_Yawn", "FragmentDefs/ADLG_You", "FragmentDefs/ADLG_posture_change", "FragmentDefs/AfterShotReaction", "FragmentDefs/AimPose", "FragmentDefs/Aiming", "FragmentDefs/AlarmBell", "FragmentDefs/AlarmBellIn", "FragmentDefs/AlarmBellOut", "FragmentDefs/AlchemyBookTurnNext", "FragmentDefs/AlchemyBookTurnPrev", "FragmentDefs/AlchemyCloseBook", "FragmentDefs/AlchemyGunpowderFinish", "FragmentDefs/AlchemyIdle", "FragmentDefs/AlchemyIdleUpperBody", "FragmentDefs/AlchemyPickBook", "FragmentDefs/AlchemyPlaceBook", "FragmentDefs/AlchemyPutBasis", "FragmentDefs/AlchemyPutBowl", "FragmentDefs/AlchemyPutHerb", "FragmentDefs/AlchemyPutMortar", "FragmentDefs/AlchemyPutSpecialIngredience", "FragmentDefs/AlchemyReturn", "FragmentDefs/AlchemyTake", "FragmentDefs/AlchemyUse", "FragmentDefs/AlchemyUseBellow", "FragmentDefs/AngryStandLoop", "FragmentDefs/AngryStandWhisper5", "FragmentDefs/AngryThinkingLoop", "FragmentDefs/AnimationControlled", "FragmentDefs/ApothecaryAlchemy", "FragmentDefs/ApothecaryAlchemyBookIdle", "FragmentDefs/ApothecaryAlchemyBookIdleOut", "FragmentDefs/ApothecaryAlchemyBookIdleToBook", "FragmentDefs/ApothecaryAlchemyBookIdle_VAR", "FragmentDefs/ApothecaryAlchemyBookIn", "FragmentDefs/ApothecaryAlchemyBookLoop", "FragmentDefs/ApothecaryAlchemyBookOut", "FragmentDefs/ApothecaryAlchemyBookToIdle", "FragmentDefs/ApothecaryAlchemyBook_VAR", "FragmentDefs/ApothecaryAlchemyIn", "FragmentDefs/ApothecaryAlchemyOut", "FragmentDefs/ApothecaryAlchemy_VAR", "FragmentDefs/ApothecaryMortar", "FragmentDefs/ApothecaryMortarFromSeller", "FragmentDefs/ApothecaryMortarIn", "FragmentDefs/ApothecaryMortarOut", "FragmentDefs/ApothecaryMortarToSeller", "FragmentDefs/ApothecaryMortar_VAR", "FragmentDefs/ApplauseHappy", "FragmentDefs/ApplauseSad", "FragmentDefs/Armored_VAR", "FragmentDefs/Armorsmith", "FragmentDefs/ArmorsmithIn", "FragmentDefs/ArmorsmithOut", "FragmentDefs/Armorsmith_VAR", "FragmentDefs/BakerBaggingIn", "FragmentDefs/BakerBaggingLoop", "FragmentDefs/BakerBaggingLoop_VAR", "FragmentDefs/BakerBaggingOut", "FragmentDefs/BakerBakeryCheck", "FragmentDefs/BakerBakeryHeating", "FragmentDefs/BakerMillFill", "FragmentDefs/BakerMillIn", "FragmentDefs/BakerMillLoop", "FragmentDefs/BakerMillLoop_VAR", "FragmentDefs/BakerMillOut", "FragmentDefs/BakerMillRefile", "FragmentDefs/BakerPouringIn", "FragmentDefs/BakerPouringLoop", "FragmentDefs/BakerPouringOut", "FragmentDefs/BakerPouringVAR", "FragmentDefs/BakerSiftingIn", "FragmentDefs/BakerSiftingLoop", "FragmentDefs/BakerSiftingLoop_VAR", "FragmentDefs/BakerSiftingOut", "FragmentDefs/BakerSiftingRecruit", "FragmentDefs/BakerTappingIn", "FragmentDefs/BakerTappingLoop", "FragmentDefs/BakerTappingLoop_VAR", "FragmentDefs/BakerTappingOut", "FragmentDefs/Baker_bakeFinish", "FragmentDefs/Baker_bakeStart", "FragmentDefs/Baker_basketLeftRight", "FragmentDefs/Baker_basketRightLeft", "FragmentDefs/Baker_checkDough", "FragmentDefs/Baker_checkStove", "FragmentDefs/Baker_forming1", "FragmentDefs/Baker_forming2", "FragmentDefs/Baker_forming3", "FragmentDefs/Baker_forming4", "FragmentDefs/Baker_kneeding", "FragmentDefs/Baker_kneeding_var", "FragmentDefs/Baker_mixing", "FragmentDefs/Baker_pourFlour", "FragmentDefs/Baker_pourWater", "FragmentDefs/Bartender_CollectBowl", "FragmentDefs/Bartender_ServeBowl", "FragmentDefs/Bartender_TalkIn", "FragmentDefs/Bartender_TalkLoop", "FragmentDefs/Bartender_TalkLoop_VAR", "FragmentDefs/Bartender_TalkOut", "FragmentDefs/BasketChoppingPicking", "FragmentDefs/BasketChoppingPlacing", "FragmentDefs/Bath", "FragmentDefs/BathDialog", "FragmentDefs/BathIn", "FragmentDefs/BathOut", "FragmentDefs/BathToSpaWash", "FragmentDefs/BathVAR", "FragmentDefs/BattleCommand", "FragmentDefs/BattleFollowMe", "FragmentDefs/BattleIdleKneelShswShldToIdle", "FragmentDefs/BattleKneelShieldCover_In", "FragmentDefs/BattleKneelShieldCover_Loop", "FragmentDefs/BattleKneelShieldCover_Out", "FragmentDefs/BattleKneelShieldCover_VAR", "FragmentDefs/BattleKneelShswShld", "FragmentDefs/BattleKneelShswShldIn", "FragmentDefs/BattleKneelShswShld_VAR", "FragmentDefs/BattleLadderLayOnToClimb", "FragmentDefs/BattleLadderLayOnToIdle", "FragmentDefs/BattleLadderLayOnToIdle02", "FragmentDefs/BattleLadderPickup", "FragmentDefs/BattleLadder_VAR", "FragmentDefs/BattleLngsw", "FragmentDefs/BattleLngswIn", "FragmentDefs/BattleLngswToIdle", "FragmentDefs/BattleLngsw_VAR", "FragmentDefs/BattleShswShieldToIdle", "FragmentDefs/BattleShswShld", "FragmentDefs/BattleShswShldIn", "FragmentDefs/BattleShswShld_VAR", "FragmentDefs/BattleVictory", "FragmentDefs/BattleVictoryOil", "FragmentDefs/Beggar", "FragmentDefs/BeggarFaceDownGetAlms", "FragmentDefs/BeggarGive", "FragmentDefs/BeggarIn", "FragmentDefs/BeggarKneelGetAlms", "FragmentDefs/BeggarOut", "FragmentDefs/BeggarReaction", "FragmentDefs/BeggarTake", "FragmentDefs/BeggarTakeAlms", "FragmentDefs/BeggarTakePriest", "FragmentDefs/BeggarTakePriestIn", "FragmentDefs/BeggarToCombat", "FragmentDefs/BeggarVAR", "FragmentDefs/BehaviorChasingDog", "FragmentDefs/BehaviorChasingHorse", "FragmentDefs/BehaviorDrinkBarrelSmallSpigot", "FragmentDefs/BehaviorEatingBoiler", "FragmentDefs/BehaviorEatingPot", "FragmentDefs/BehaviorPoisoningBarrelSmallSpigot", "FragmentDefs/BehaviorPoisoningBoiler", "FragmentDefs/BehaviorPoisoningKitchen", "FragmentDefs/BellRinging", "FragmentDefs/BellRingingIn", "FragmentDefs/BellRingingOut", "FragmentDefs/BlacksmithBehaviorForgingIn", "FragmentDefs/BlacksmithBehaviorForgingLoop", "FragmentDefs/BlacksmithBehaviorForgingOut", "FragmentDefs/BlacksmithBehaviorForgingToHeating", "FragmentDefs/BlacksmithBehaviorHeatingIn", "FragmentDefs/BlacksmithBehaviorHeatingLoop", "FragmentDefs/BlacksmithBehaviorHeatingOut", "FragmentDefs/BlacksmithBehaviorHeatingToForging", "FragmentDefs/BlacksmithingAnvilIdle", "FragmentDefs/BlacksmithingFinishedIdle", "FragmentDefs/BlacksmithingFinishedReturnHammer", "FragmentDefs/BlacksmithingFlipWorkpiece", "FragmentDefs/BlacksmithingFlipWorkpieceBack", "FragmentDefs/BlacksmithingFlippedWorkpiece", "FragmentDefs/BlacksmithingForgeIdle", "FragmentDefs/BlacksmithingForgeInspection", "FragmentDefs/BlacksmithingForgeInspectionStop", "FragmentDefs/BlacksmithingGrabWorkpiece", "FragmentDefs/BlacksmithingPerfectStroke", "FragmentDefs/BlacksmithingStrokeFinish", "FragmentDefs/BlacksmithingStrokeStart", "FragmentDefs/BlacksmithingToAnvil", "FragmentDefs/BlacksmithingToForge", "FragmentDefs/BlacksmithingToHardening", "FragmentDefs/BlendRagdoll", "FragmentDefs/BowDown", "FragmentDefs/BrokenAnkle", "FragmentDefs/BrokenAnkleTreatment", "FragmentDefs/BucketFill", "FragmentDefs/BucketFill180", "FragmentDefs/BucketFillTub", "FragmentDefs/BucketPour", "FragmentDefs/CampArrowRepair", "FragmentDefs/CampArrowRepairChestPick", "FragmentDefs/CampArrowRepairChestPlace", "FragmentDefs/CampCarving", "FragmentDefs/CampCarvingIn", "FragmentDefs/CampCarvingOut", "FragmentDefs/CampCarving_VAR", "FragmentDefs/CampDeerHangingEjectionIn", "FragmentDefs/CampDeerHangingEjectionLoop", "FragmentDefs/CampDeerHangingEjectionLoop_VAR", "FragmentDefs/CampDeerHangingEjectionOut", "FragmentDefs/CampDeerLyingEjectionIn", "FragmentDefs/CampDeerLyingEjectionLoop", "FragmentDefs/CampDeerLyingEjectionLoop_VAR", "FragmentDefs/CampDeerLyingEjectionOut", "FragmentDefs/CampDrinkSpruit", "FragmentDefs/CampDrinkWatertube", "FragmentDefs/CampFireplaceStoking", "FragmentDefs/CampFireplaceTinkering01", "FragmentDefs/CampFireplaceTinkering02", "FragmentDefs/CampFireplaceWoodCollect", "FragmentDefs/CampFireplaceWoodCollectOut", "FragmentDefs/CampGetWaterSpruit", "FragmentDefs/CampHorseGroomingInLeft", "FragmentDefs/CampHorseGroomingInRight", "FragmentDefs/CampHorseGroomingLoopLeft", "FragmentDefs/CampHorseGroomingLoopLeftToRight", "FragmentDefs/CampHorseGroomingLoopLeft_VAR", "FragmentDefs/CampHorseGroomingLoopRight", "FragmentDefs/CampHorseGroomingLoopRightToLeft", "FragmentDefs/CampHorseGroomingLoopRight_VAR", "FragmentDefs/CampHorseGroomingOutLeft", "FragmentDefs/CampHorseGroomingOutRight", "FragmentDefs/CampHorseWaterIn", "FragmentDefs/CampHorseWaterLoop", "FragmentDefs/CampHorseWaterOut", "FragmentDefs/CampKnifeSharpeningIn", "FragmentDefs/CampKnifeSharpeningLoop", "FragmentDefs/CampKnifeSharpeningLoop_VAR", "FragmentDefs/CampKnifeSharpeningOut", "FragmentDefs/CampRazorSharpening", "FragmentDefs/CampRazorSharpeningIn", "FragmentDefs/CampRazorSharpeningOut", "FragmentDefs/CampRazorSharpening_VAR", "FragmentDefs/CampRepairGearIn", "FragmentDefs/CampRepairGearLoop", "FragmentDefs/CampRepairGearOut", "FragmentDefs/CampRepairGear_VAR", "FragmentDefs/CampSharpeningSwordIn", "FragmentDefs/CampSharpeningSwordLoop", "FragmentDefs/CampSharpeningSwordLoop_VAR", "FragmentDefs/CampSharpeningSwordOut", "FragmentDefs/CampSnoozeIn", "FragmentDefs/CampSnoozeLoop", "FragmentDefs/CampSnoozeOut", "FragmentDefs/CampTakeMeat", "FragmentDefs/CampThrowKnifeIn", "FragmentDefs/CampThrowKnifeLoop", "FragmentDefs/CampThrowKnifeOut", "FragmentDefs/CampToastingFish", "FragmentDefs/CampToastingFishIn", "FragmentDefs/CampToastingFishOut", "FragmentDefs/CampWineDrink", "FragmentDefs/CampWineDrinkDraft", "FragmentDefs/CampWineDrinkOut", "FragmentDefs/CampWineDrink_VAR", "FragmentDefs/CaponSlide", "FragmentDefs/CaponSlideIn", "FragmentDefs/CaponSlideOut", "FragmentDefs/CaponSlide_VAR", "FragmentDefs/Carpenter", "FragmentDefs/CarpenterIn", "FragmentDefs/CarpenterOut", "FragmentDefs/CarpenterVAR", "FragmentDefs/CarryItemPickup", "FragmentDefs/CarryItemPlace", "FragmentDefs/CartTow", "FragmentDefs/CartTowIn", "FragmentDefs/CartTowOut", "FragmentDefs/CastCasting", "FragmentDefs/CastHeating", "FragmentDefs/CastHeatingIn", "FragmentDefs/CastHeatingOut", "FragmentDefs/CastHeatingTongs", "FragmentDefs/CastHeatingTongsIn", "FragmentDefs/CastHeatingTongsOut", "FragmentDefs/CastHeatingTongs_VAR", "FragmentDefs/CastHeating_TakeTongs", "FragmentDefs/CastHeating_VAR", "FragmentDefs/Charge", "FragmentDefs/Charged", "FragmentDefs/CheckFlowerbed", "FragmentDefs/CheckStash", "FragmentDefs/ChestBehaviorCheckOut", "FragmentDefs/ChestCheckIn", "FragmentDefs/ChestCheckLoop", "FragmentDefs/ChestCheckOut", "FragmentDefs/Cin_s0950t_mlynaruvucen_contraband_sack", "FragmentDefs/CinematicTestWalk", "FragmentDefs/ClassifyService", "FragmentDefs/ClassifyServiceIn", "FragmentDefs/ClassifyServiceOut", "FragmentDefs/ClimbBattlement", "FragmentDefs/CoalMan", "FragmentDefs/CoalManIn", "FragmentDefs/CoalManOut", "FragmentDefs/CoalManSoft", "FragmentDefs/CoalManSoftIn", "FragmentDefs/CoalManSoftOut", "FragmentDefs/CoalManSoftVAR", "FragmentDefs/CoalManVAR", "FragmentDefs/CoalmanCharcoalIn", "FragmentDefs/CoalmanCharcoalOut", "FragmentDefs/CoalmanCharcoalTransition", "FragmentDefs/CoalmanCharcoal_VAR", "FragmentDefs/CombatAimPose", "FragmentDefs/CombatAlignOffset", "FragmentDefs/CombatAttack", "FragmentDefs/CombatAttackCombo", "FragmentDefs/CombatAttackComboDeathGen", "FragmentDefs/CombatAttackComboGen", "FragmentDefs/CombatAttackFailed", "FragmentDefs/CombatAttackFailedPB", "FragmentDefs/CombatAttackGen", "FragmentDefs/CombatAttackMercy", "FragmentDefs/CombatAttackRiposteGen", "FragmentDefs/CombatAttackSpecialGen", "FragmentDefs/CombatAttackStart", "FragmentDefs/CombatAttackStartGen", "FragmentDefs/CombatAttackSync", "FragmentDefs/CombatAttackSyncDeathGen", "FragmentDefs/CombatAttackSyncGen", "FragmentDefs/CombatBlockBroken", "FragmentDefs/CombatBlockBrokenGen", "FragmentDefs/CombatBlockGen", "FragmentDefs/CombatBlockImpact", "FragmentDefs/CombatBlockNW", "FragmentDefs/CombatBlockPerfect", "FragmentDefs/CombatBlockPerfectGen", "FragmentDefs/CombatBlockPerfectHitSyncGen", "FragmentDefs/CombatBlockPerfectSync", "FragmentDefs/CombatBlockPerfectSyncGen", "FragmentDefs/CombatBlockPunch", "FragmentDefs/CombatBlockSlash", "FragmentDefs/CombatBlockStab", "FragmentDefs/CombatClenchedHand", "FragmentDefs/CombatClinchGuardMaster", "FragmentDefs/CombatClinchGuardMasterGen", "FragmentDefs/CombatClinchGuardSlave", "FragmentDefs/CombatClinchGuardSlaveGen", "FragmentDefs/CombatClinchStartGuardMasterGen", "FragmentDefs/CombatClinchStartGuardSlaveGen", "FragmentDefs/CombatClinchTransitionMasterGen", "FragmentDefs/CombatClinchTransitionSlaveGen", "FragmentDefs/CombatDeath", "FragmentDefs/CombatDeathGen", "FragmentDefs/CombatDodge", "FragmentDefs/CombatDodgeGen", "FragmentDefs/CombatDrawWeapon", "FragmentDefs/CombatGuardPose", "FragmentDefs/CombatHit", "FragmentDefs/CombatHitCombo", "FragmentDefs/CombatHitComboDeathGen", "FragmentDefs/CombatHitComboGen", "FragmentDefs/CombatHitGen", "FragmentDefs/CombatHitLowMovementGen", "FragmentDefs/CombatHitLowTorsoGen", "FragmentDefs/CombatHitMovement", "FragmentDefs/CombatHitSync", "FragmentDefs/CombatHitSyncDeathGen", "FragmentDefs/CombatHitSyncGen", "FragmentDefs/CombatHitTorso", "FragmentDefs/CombatIdle", "FragmentDefs/CombatIdleVar", "FragmentDefs/CombatIdleVarFBGen", "FragmentDefs/CombatIdleVarGen", "FragmentDefs/CombatIdleVarLoop", "FragmentDefs/CombatIdleVarLoopGen", "FragmentDefs/CombatMasterStrike", "FragmentDefs/CombatMasterStrikeDeathGen", "FragmentDefs/CombatMasterStrikeGen", "FragmentDefs/CombatMasterStrikeHit", "FragmentDefs/CombatMasterStrikeHitDeathGen", "FragmentDefs/CombatMasterStrikeHitGen", "FragmentDefs/CombatMoveToIdle", "FragmentDefs/CombatMovement", "FragmentDefs/CombatPreBlock", "FragmentDefs/CombatPreblockGen", "FragmentDefs/CombatRiposteHitSyncDeathGen", "FragmentDefs/CombatRiposteHitSyncGen", "FragmentDefs/CombatRiposteSyncDeathGen", "FragmentDefs/CombatRiposteSyncGen", "FragmentDefs/CombatStealthAttackSuccess", "FragmentDefs/CombatStealthClinchMaster", "FragmentDefs/CombatStealthClinchSlave", "FragmentDefs/CombatStealthGrabMaster", "FragmentDefs/CombatStealthGrabSlave", "FragmentDefs/CombatStealthHitSuccess", "FragmentDefs/CombatStealthPutDownMaster", "FragmentDefs/CombatStealthPutDownSlave", "FragmentDefs/CombatStealthTransitionMasterGen", "FragmentDefs/CombatStealthTransitionSlaveGen", "FragmentDefs/CombatStopDeathSlave", "FragmentDefs/CombatStopMaster", "FragmentDefs/CombatStopSlave", "FragmentDefs/CombatSurrenderIn", "FragmentDefs/CombatSyncGuardMaster", "FragmentDefs/CombatSyncGuardSlave", "FragmentDefs/CombatTurn", "FragmentDefs/CombatTurnBig", "FragmentDefs/Come", "FragmentDefs/ComeUpperBody", "FragmentDefs/Commander_MoveThere", "FragmentDefs/Commander_Speech", "FragmentDefs/Commander_Urge", "FragmentDefs/Cooking", "FragmentDefs/CookingIn", "FragmentDefs/CookingOut", "FragmentDefs/CookingPanCamp", "FragmentDefs/CookingPanKitchen", "FragmentDefs/CookingScoopIn", "FragmentDefs/CookingScoopIngredienceChest", "FragmentDefs/CookingScoopIngredienceToKettle", "FragmentDefs/CookingScoopLoop", "FragmentDefs/CookingScoopLoop_VAR", "FragmentDefs/CookingScoopOut", "FragmentDefs/CookingScoopSpiceCollect", "FragmentDefs/CookingScoopSpiceToKettle", "FragmentDefs/CookingScoopToBowl", "FragmentDefs/CookingScoopWaterToKettle", "FragmentDefs/Cooking_VAR", "FragmentDefs/CorpseDrawTorch", "FragmentDefs/CorpseGrab", "FragmentDefs/CorpseHolsterTorch", "FragmentDefs/CorpsePut", "FragmentDefs/CountingMoney", "FragmentDefs/CountingMoneyIn", "FragmentDefs/CountingMoneyOut", "FragmentDefs/CountingMoneyVAR", "FragmentDefs/Cover", "FragmentDefs/CoverFire", "FragmentDefs/CoverIn", "FragmentDefs/CoverOut", "FragmentDefs/Cower", "FragmentDefs/CrimeCome", "FragmentDefs/CrimeCross", "FragmentDefs/CrimeDontComeBack", "FragmentDefs/CrimeGoAwayEasy", "FragmentDefs/CrimeGoAwayHard", "FragmentDefs/CrimeGoAwayMedium", "FragmentDefs/CrimeRobbedReaction", "FragmentDefs/CrimeRobbingReaction", "FragmentDefs/CrimeScareEasy", "FragmentDefs/CrimeScareHard", "FragmentDefs/CrimeScareMedium", "FragmentDefs/CrimeSurrender", "FragmentDefs/CrimeSurrenderIn", "FragmentDefs/CrimeSurrenderOut", "FragmentDefs/CrimeToIdle", "FragmentDefs/CrimeToWatch", "FragmentDefs/CrimeWatch", "FragmentDefs/CrimeWatchNonviolent_VAR", "FragmentDefs/CrossbowLoadedFirstTry", "FragmentDefs/CrossbowLoaded_VAR", "FragmentDefs/CrossbowStealthAimToIdleAim", "FragmentDefs/CrowdPeasantMaleAudience01", "FragmentDefs/CrowdPeasantMaleAudience02", "FragmentDefs/CrowdPeasantMaleAudience03", "FragmentDefs/CrowdPeasantPoint", "FragmentDefs/CruelPikeman", "FragmentDefs/CuriousUpperbody", "FragmentDefs/Dead", "FragmentDefs/DeadBody", "FragmentDefs/DeadBody_BeingInteracted_In", "FragmentDefs/DeadBody_BeingInteracted_Loop", "FragmentDefs/DeadBody_BeingInteracted_Out", "FragmentDefs/DeadBody_BeingInteracted_Waiting", "FragmentDefs/DeadBody_Hanged", "FragmentDefs/DeadBody_Interactant_In", "FragmentDefs/DeadBody_Interactant_Loop", "FragmentDefs/DeadBody_Interactant_Out", "FragmentDefs/DeadBody_Ragdoll", "FragmentDefs/DeadPose", "FragmentDefs/Death", "FragmentDefs/DecoyDraw", "FragmentDefs/DecoyPlace", "FragmentDefs/DecoyThrow", "FragmentDefs/DiceGameAccept", "FragmentDefs/DiceGameContinueTurn", "FragmentDefs/DiceGameDecline", "FragmentDefs/DiceGameEndTurn", "FragmentDefs/DiceGameFinish", "FragmentDefs/DiceGameIdle", "FragmentDefs/DiceGameIn", "FragmentDefs/DiceGameInvite", "FragmentDefs/DiceGameKibitzer", "FragmentDefs/DiceGameKibitzerExtaticHappy", "FragmentDefs/DiceGameKibitzerFacepalm", "FragmentDefs/DiceGameKibitzerIn", "FragmentDefs/DiceGameKibitzerMildlyHappy", "FragmentDefs/DiceGameKibitzerNeutral", "FragmentDefs/DiceGameKibitzerOut", "FragmentDefs/DiceGameNewTurn", "FragmentDefs/DiceGameOut", "FragmentDefs/DiceGameOut_OnlyCup", "FragmentDefs/DiceGameOut_OnlyDice", "FragmentDefs/DiceGameReaction", "FragmentDefs/DiceGameShake", "FragmentDefs/DiceIdle", "FragmentDefs/DiceNew_EndFailure", "FragmentDefs/DiceNew_EndSuccess", "FragmentDefs/DiceNew_StartFailure", "FragmentDefs/DiceNew_StartSuccess", "FragmentDefs/DiceNew_TurnFailure", "FragmentDefs/DiceNew_TurnSuccess", "FragmentDefs/DiceShake", "FragmentDefs/Digging", "FragmentDefs/Dismount", "FragmentDefs/DogInteraction", "FragmentDefs/DogPetting", "FragmentDefs/Door", "FragmentDefs/DoorAutomatic", "FragmentDefs/DoorNervousKnocking", "FragmentDefs/DoorNervousKnockingIn", "FragmentDefs/DoorNervousKnockingOut", "FragmentDefs/DoorNervousKnocking_VAR", "FragmentDefs/Door_CloseLock", "FragmentDefs/Door_LockUnlock", "FragmentDefs/Door_Locked", "FragmentDefs/Door_UnlockOpen", "FragmentDefs/DrawFromInventory", "FragmentDefs/DrawWeapon", "FragmentDefs/DrawWeaponFull", "FragmentDefs/DrinkWineskin", "FragmentDefs/DrinkingWine", "FragmentDefs/Drop", "FragmentDefs/Drunkard_VAR", "FragmentDefs/Drying", "FragmentDefs/DyingBandit", "FragmentDefs/DyingBanditKill", "FragmentDefs/Eating", "FragmentDefs/EatingBaconWine", "FragmentDefs/EatingBaconWineIn", "FragmentDefs/EatingBaconWineOut", "FragmentDefs/EatingIn", "FragmentDefs/EatingMash", "FragmentDefs/EatingMashFromWait", "FragmentDefs/EatingMashIn", "FragmentDefs/EatingMashInPray", "FragmentDefs/EatingMashOut", "FragmentDefs/EatingMashToWait", "FragmentDefs/EatingMashVAR", "FragmentDefs/EatingMashWaiting", "FragmentDefs/EatingMashWaitingIn", "FragmentDefs/EatingMashWaitingOut", "FragmentDefs/EatingOut", "FragmentDefs/EatingTableInvKielbasas", "FragmentDefs/EatingTableInvKielbasasIn", "FragmentDefs/EatingTableInvKielbasasOut", "FragmentDefs/EatingVar", "FragmentDefs/Exhausted", "FragmentDefs/ExhaustedLean", "FragmentDefs/ExhaustedLeanIn", "FragmentDefs/ExhaustedLeanOut", "FragmentDefs/ExhaustedShort", "FragmentDefs/FE_Default", "FragmentDefs/FE_DialogueIdle", "FragmentDefs/FE_DialogueSpeaking", "FragmentDefs/FE_Ragdoll", "FragmentDefs/FarmerKnockGrain", "FragmentDefs/FarmerPickGrain", "FragmentDefs/FarmerPickStoneBasket", "FragmentDefs/FarmerPlaceStoneBasket", "FragmentDefs/FarmerSowing", "FragmentDefs/FarmerStoneCollect", "FragmentDefs/FarmerStoneEmptying", "FragmentDefs/FarmerStoneSearch", "FragmentDefs/Farmer_getWater", "FragmentDefs/Fire", "FragmentDefs/FishingCast", "FragmentDefs/FishingDialog", "FragmentDefs/FishingIdle", "FragmentDefs/FishingIdle_VAR", "FragmentDefs/FishingLeave", "FragmentDefs/FollowMe", "FragmentDefs/FoolingWithAxe", "FragmentDefs/FoolingWithAxeIn", "FragmentDefs/FoolingWithAxeOut", "FragmentDefs/FoolingWithAxeVAR", "FragmentDefs/ForcedRearing", "FragmentDefs/FortificationFire", "FragmentDefs/FortificationWatch", "FragmentDefs/FreeAttack", "FragmentDefs/FreeAttackStart", "FragmentDefs/FreeBlock", "FragmentDefs/Gate", "FragmentDefs/GateAttack", "FragmentDefs/GateAttackIn", "FragmentDefs/GateAttackLoop", "FragmentDefs/GateAttackOut", "FragmentDefs/GateAttack_VAR", "FragmentDefs/GateAttack_VAR_01", "FragmentDefs/GateAttack_VAR_01_Loop", "FragmentDefs/GateAttack_VAR_02", "FragmentDefs/GateAttack_VAR_02_Loop", "FragmentDefs/GateAttack_VAR_03", "FragmentDefs/GateAttack_VAR_03_Loop", "FragmentDefs/GateAttack_VAR_04", "FragmentDefs/GateAttack_VAR_04_Loop", "FragmentDefs/GateAttack_VAR_05", "FragmentDefs/GateAttack_VAR_05_Loop", "FragmentDefs/GateAttack_VAR_06", "FragmentDefs/GateAttack_VAR_06_Loop", "FragmentDefs/GenericFastOut", "FragmentDefs/GetMash", "FragmentDefs/GetUp", "FragmentDefs/GratingBigOpenFail", "FragmentDefs/GratingOpenFail", "FragmentDefs/Grating_breakThrough", "FragmentDefs/Greetings", "FragmentDefs/GreetingsUpperBody", "FragmentDefs/Grinding", "FragmentDefs/GrindingIn", "FragmentDefs/GrindingOut", "FragmentDefs/GroomSaddleRepairIdle", "FragmentDefs/GroomSaddleRepairIn", "FragmentDefs/GroomSaddleRepairLoop", "FragmentDefs/GroomSaddleRepairOut", "FragmentDefs/GroomSaddleRepairVAR", "FragmentDefs/GroomTubFullEmptying", "FragmentDefs/Guard", "FragmentDefs/GuardHlbrd", "FragmentDefs/GuardHlbrdPushAway", "FragmentDefs/GuardHlbrdPushAway_Player", "FragmentDefs/GuardHlbrd_VAR", "FragmentDefs/GuardIn", "FragmentDefs/GuardOut", "FragmentDefs/GuardRecognition", "FragmentDefs/GuardSearchCorpse", "FragmentDefs/GuardStop", "FragmentDefs/GuardVAR", "FragmentDefs/GuardWakeup", "FragmentDefs/GuardWatchmanIgnition", "FragmentDefs/Guest_Call", "FragmentDefs/Guest_CheersBeer", "FragmentDefs/Guest_CollectBowl", "FragmentDefs/Guest_DrawTankard", "FragmentDefs/Guest_DrinkBeer", "FragmentDefs/Guest_DrinkWine", "FragmentDefs/Guest_EatingChicken", "FragmentDefs/Guest_EatingChickenIn", "FragmentDefs/Guest_EatingChickenOut", "FragmentDefs/Guest_EatingChickenTalk", "FragmentDefs/Guest_EatingIn", "FragmentDefs/Guest_EatingIn_Left", "FragmentDefs/Guest_EatingIn_Right", "FragmentDefs/Guest_EatingOut", "FragmentDefs/Guest_EatingOut_Left", "FragmentDefs/Guest_EatingOut_Right", "FragmentDefs/Guest_HolsterTankard", "FragmentDefs/Guest_MoveBowl", "FragmentDefs/Guest_PushAwayBowl", "FragmentDefs/Guest_ServeBeer", "FragmentDefs/Guest_ServeBowl", "FragmentDefs/Guest_Teasing", "FragmentDefs/HangAround", "FragmentDefs/HayForkPick", "FragmentDefs/HayForkPlace", "FragmentDefs/HayHoofCleaning", "FragmentDefs/HayLoad", "FragmentDefs/HayLoadIn", "FragmentDefs/HayLoadOut", "FragmentDefs/HayLoadVAR", "FragmentDefs/HayTurning", "FragmentDefs/HayTurningIn", "FragmentDefs/HayTurningOut", "FragmentDefs/HayUnloadWagon", "FragmentDefs/HayUnloadWagonIn", "FragmentDefs/HayUnloadWagonOut", "FragmentDefs/HayUnloadWagonVAR", "FragmentDefs/Heal", "FragmentDefs/HealIn", "FragmentDefs/HealOut", "FragmentDefs/HealingAction", "FragmentDefs/HealingAction_Left", "FragmentDefs/HealingBedAction", "FragmentDefs/HealingBedAction_Left", "FragmentDefs/HealingBedIdle", "FragmentDefs/HealingBedIn", "FragmentDefs/HealingBedOut", "FragmentDefs/HealingBedPotion", "FragmentDefs/HealingBedTyphus01Left", "FragmentDefs/HealingBedTyphus01LeftIn", "FragmentDefs/HealingBedTyphus01LeftMaster", "FragmentDefs/HealingBedTyphus01LeftMasterIn", "FragmentDefs/HealingBedTyphus01LeftMasterOut", "FragmentDefs/HealingBedTyphus01LeftMasterVar01", "FragmentDefs/HealingBedTyphus01LeftMasterVar02", "FragmentDefs/HealingBedTyphus01LeftMasterVar03", "FragmentDefs/HealingBedTyphus01LeftMasterVar04", "FragmentDefs/HealingBedTyphus01LeftMasterVar05", "FragmentDefs/HealingBedTyphus01LeftMaster_VAR", "FragmentDefs/HealingBedTyphus01LeftOut", "FragmentDefs/HealingBedTyphus01LeftSlave", "FragmentDefs/HealingBedTyphus01LeftSlaveVar01", "FragmentDefs/HealingBedTyphus01LeftSlaveVar02", "FragmentDefs/HealingBedTyphus01LeftSlaveVar03", "FragmentDefs/HealingBedTyphus01LeftSlaveVar04", "FragmentDefs/HealingBedTyphus01LeftSlaveVar05", "FragmentDefs/HealingBedTyphus01LeftSlave_Var", "FragmentDefs/HealingBedTyphus01Left_VAR", "FragmentDefs/HealingBedTyphus02Left", "FragmentDefs/HealingBedTyphus02LeftIn", "FragmentDefs/HealingBedTyphus02LeftMaster", "FragmentDefs/HealingBedTyphus02LeftMasterIn", "FragmentDefs/HealingBedTyphus02LeftMasterOut", "FragmentDefs/HealingBedTyphus02LeftMasterVar01", "FragmentDefs/HealingBedTyphus02LeftMasterVar02", "FragmentDefs/HealingBedTyphus02LeftMasterVar03", "FragmentDefs/HealingBedTyphus02LeftMasterVar04", "FragmentDefs/HealingBedTyphus02LeftMasterVar05", "FragmentDefs/HealingBedTyphus02LeftMaster_VAR", "FragmentDefs/HealingBedTyphus02LeftOut", "FragmentDefs/HealingBedTyphus02LeftSlave", "FragmentDefs/HealingBedTyphus02LeftSlaveVar01", "FragmentDefs/HealingBedTyphus02LeftSlaveVar02", "FragmentDefs/HealingBedTyphus02LeftSlaveVar03", "FragmentDefs/HealingBedTyphus02LeftSlaveVar04", "FragmentDefs/HealingBedTyphus02LeftSlaveVar05", "FragmentDefs/HealingBedTyphus02LeftSlave_VAR", "FragmentDefs/HealingBedTyphus02Left_VAR", "FragmentDefs/HealingBedTyphusFemaleLeft", "FragmentDefs/HealingBedTyphusFemaleLeftIn", "FragmentDefs/HealingBedTyphusFemaleLeftOut", "FragmentDefs/HealingBedTyphusFemaleLeftVar1", "FragmentDefs/HealingBedTyphusFemaleLeftVar2", "FragmentDefs/HealingBedTyphusFemaleLeftVar3", "FragmentDefs/HealingBedTyphusFemaleLeft_VAR", "FragmentDefs/HealingForehead_loop", "FragmentDefs/HealingGroundPotion", "FragmentDefs/HealingIdle", "FragmentDefs/HealingIn", "FragmentDefs/HealingOut", "FragmentDefs/HitDeath", "FragmentDefs/HitDeathTorso", "FragmentDefs/Hlbrd_VAR", "FragmentDefs/Hoeing", "FragmentDefs/HoeingIn", "FragmentDefs/HoeingOut", "FragmentDefs/HoeingPickup", "FragmentDefs/HoeingPlace", "FragmentDefs/HoeingWalk", "FragmentDefs/Hoeing_VAR", "FragmentDefs/HoldItemLeft", "FragmentDefs/HoldItemLeftBlendOut", "FragmentDefs/HoldItemRight", "FragmentDefs/HoldItemRightBlendOut", "FragmentDefs/HolsterToInventory", "FragmentDefs/HolsterWeapon", "FragmentDefs/HorseCombatAttack", "FragmentDefs/HorseCombatAttackSync", "FragmentDefs/HorseCombatAttackSyncFail", "FragmentDefs/HorseCombatFastStop", "FragmentDefs/HorseCombatForcedRear", "FragmentDefs/HorseCombatHitSync", "FragmentDefs/HorseCombatHitSyncFail", "FragmentDefs/HorseCombatIdle", "FragmentDefs/HorseCombatJump", "FragmentDefs/HorseCombatLand", "FragmentDefs/HorseCombatMovement", "FragmentDefs/HorseCombatRear", "FragmentDefs/HorseFall", "FragmentDefs/HorseFastStop", "FragmentDefs/HorseFeeding", "FragmentDefs/HorseHoofCleaning", "FragmentDefs/HorseMaintenance", "FragmentDefs/HorsePetting", "FragmentDefs/HorsePetting_1", "FragmentDefs/HorsePetting_2", "FragmentDefs/HorseRear", "FragmentDefs/HorseRiderGestures", "FragmentDefs/HorseSellerCombingIn", "FragmentDefs/HorseSellerCombingLoop", "FragmentDefs/HorseSellerCombingOut", "FragmentDefs/HorseSellerCombingVAR", "FragmentDefs/HousekeeperFirewoodIn", "FragmentDefs/HousekeeperFirewoodPutToStove", "FragmentDefs/HousekeeperShopping2Pay", "FragmentDefs/HousekeeperShoppingIn", "FragmentDefs/HousekeeperShoppingLoop", "FragmentDefs/HousekeeperShoppingLoop_VAR", "FragmentDefs/HousekeeperShoppingOut", "FragmentDefs/HousekeeperShoppingPayLoop", "FragmentDefs/HousekeeperShoppingPayOut", "FragmentDefs/Idle2Run", "FragmentDefs/IdleLoop", "FragmentDefs/IdleToMove", "FragmentDefs/IngameDialogPose_In", "FragmentDefs/IngameDialogPose_Loop", "FragmentDefs/IngameDialogPose_Out", "FragmentDefs/IngameDialogPose_SittingWithOrWithoutTable_In", "FragmentDefs/IngameDialogPose_SittingWithOrWithoutTable_Loop", "FragmentDefs/IngameDialogPose_SittingWithOrWithoutTable_Out", "FragmentDefs/Injured", "FragmentDefs/InspectionWalkAction", "FragmentDefs/InspectionWalkLooking", "FragmentDefs/InspectionWalkLookingIn", "FragmentDefs/InspectionWalkLookingOut", "FragmentDefs/InspectionWalkLookingVAR", "FragmentDefs/InspectionWalkLooking_VAR", "FragmentDefs/InteractWithRaven_Feed", "FragmentDefs/InteractWithRaven_Pet", "FragmentDefs/Interact_Feed", "FragmentDefs/Interact_Pet", "FragmentDefs/Juke180Left", "FragmentDefs/Juke180Right", "FragmentDefs/Juke90Left", "FragmentDefs/Juke90Right", "FragmentDefs/JumpDown", "FragmentDefs/JumpDownLand", "FragmentDefs/JumpOver", "FragmentDefs/KeyPickupFromToilet", "FragmentDefs/KeyPickupFromToiletFastOut", "FragmentDefs/KeyPickupFromToiletIn", "FragmentDefs/KeyPickupFromToiletOut", "FragmentDefs/KeyPickupFromToilet_Oneshot", "FragmentDefs/LadderClimb", "FragmentDefs/LadderGetOff", "FragmentDefs/LadderGetOn", "FragmentDefs/LaundryWash", "FragmentDefs/LayLadder", "FragmentDefs/Laze", "FragmentDefs/LeaningFront", "FragmentDefs/LeaningFrontIn", "FragmentDefs/LeaningFrontOut", "FragmentDefs/LeaningHanush", "FragmentDefs/LeaningHanushIn", "FragmentDefs/LeaningHanushNegative", "FragmentDefs/LeaningHanushOut", "FragmentDefs/LeaningHanushPositive", "FragmentDefs/LeaningHanushTransition", "FragmentDefs/LeaningHanushVAR", "FragmentDefs/LeaningRail", "FragmentDefs/LeaningRail1VAR", "FragmentDefs/LeaningRail2VAR", "FragmentDefs/LeaningRail3VAR", "FragmentDefs/LeaningRailIn", "FragmentDefs/LeaningRailOut", "FragmentDefs/Leaning_Back_In", "FragmentDefs/Leaning_Back_Loop", "FragmentDefs/Leaning_Back_Out", "FragmentDefs/Leaning_Back_VAR", "FragmentDefs/Leaning_Left_In", "FragmentDefs/Leaning_Left_Loop", "FragmentDefs/Leaning_Left_Out", "FragmentDefs/Leaning_Left_VAR", "FragmentDefs/Leaning_Right_In", "FragmentDefs/Leaning_Right_Loop", "FragmentDefs/Leaning_Right_Out", "FragmentDefs/Leaning_Right_VAR", "FragmentDefs/LedgeGrab", "FragmentDefs/LieDown", "FragmentDefs/LieDown_Injured", "FragmentDefs/Load", "FragmentDefs/LoadToIdle", "FragmentDefs/LockpickingFailIdle", "FragmentDefs/LockpickingFailOut", "FragmentDefs/LockpickingFailTurnOut", "FragmentDefs/LockpickingIdle", "FragmentDefs/LockpickingIdleOut", "FragmentDefs/LockpickingIn", "FragmentDefs/LockpickingLoop", "FragmentDefs/LockpickingTurn", "FragmentDefs/LockpickingTurnFail", "FragmentDefs/LockpickingTurnSuccess", "FragmentDefs/LookPose", "FragmentDefs/Looking", "FragmentDefs/LookingAround", "FragmentDefs/LookingForSt", "FragmentDefs/Loot", "FragmentDefs/LootIn", "FragmentDefs/LootInSlave", "FragmentDefs/LootOut", "FragmentDefs/LootOutSlave", "FragmentDefs/LootSlave", "FragmentDefs/LumberJackCut", "FragmentDefs/LumberJackCutIn", "FragmentDefs/LumberJackCutOut", "FragmentDefs/LumberJackCuttingTree", "FragmentDefs/LumberJackCuttingTreeIdle", "FragmentDefs/LumberJackCuttingTreeIn", "FragmentDefs/LumberJackCuttingTreeOut", "FragmentDefs/LumberJackCuttingTree_VAR", "FragmentDefs/LumberJackSaw", "FragmentDefs/LumberJackSawIn", "FragmentDefs/LumberJackSawOut", "FragmentDefs/LumberJackSawVAR", "FragmentDefs/Lying", "FragmentDefs/LyingDialog", "FragmentDefs/LyingDialogIn", "FragmentDefs/LyingDialogOut", "FragmentDefs/LyingInjured", "FragmentDefs/LyingInjuredBed", "FragmentDefs/LyingInjuredIn", "FragmentDefs/LyingInjuredOut", "FragmentDefs/LyingTurn", "FragmentDefs/LyingUnderTree", "FragmentDefs/LyingUnderTreeIn", "FragmentDefs/LyingUnderTreeOut", "FragmentDefs/LyingWounded", "FragmentDefs/LyingWoundedOnHighBed", "FragmentDefs/MassListener", "FragmentDefs/Meditation", "FragmentDefs/MeditationIn", "FragmentDefs/MeditationOut", "FragmentDefs/MeditationVAR", "FragmentDefs/Merchant", "FragmentDefs/Miller", "FragmentDefs/Mintage", "FragmentDefs/MintageIn", "FragmentDefs/MintageOut", "FragmentDefs/MotionIdle", "FragmentDefs/MotionIdleVAR1", "FragmentDefs/MotionIdleVAR2", "FragmentDefs/MotionIdleVARdefault", "FragmentDefs/MotionInAir", "FragmentDefs/MotionJump", "FragmentDefs/MotionJumpStart", "FragmentDefs/MotionLand", "FragmentDefs/MotionLandHeavy", "FragmentDefs/MotionMovement", "FragmentDefs/MotionMovementVAR", "FragmentDefs/MotionTurn", "FragmentDefs/MotionTurnBig", "FragmentDefs/Mount", "FragmentDefs/MoveToIdle", "FragmentDefs/MurderSigi_Henry", "FragmentDefs/MurderSigi_KillPlayer_Guard", "FragmentDefs/MurderSigi_KillPlayer_Player", "FragmentDefs/MurderSigi_Sigi", "FragmentDefs/NPC_Monologue", "FragmentDefs/NPC_MonologueIn", "FragmentDefs/NPC_MonologueOut", "FragmentDefs/Nervous", "FragmentDefs/NervousBench", "FragmentDefs/NervousBenchIn", "FragmentDefs/NervousBenchOut", "FragmentDefs/NervousStand", "FragmentDefs/NervousStand_In", "FragmentDefs/NoWeaponSurrender", "FragmentDefs/NoobSwordPlay", "FragmentDefs/NoobSwordPlayIn", "FragmentDefs/NoobSwordPlayOut", "FragmentDefs/Observing", "FragmentDefs/OpenVisor", "FragmentDefs/OpenVisorInstant", "FragmentDefs/OverlookingTable", "FragmentDefs/OverlookingTableIn", "FragmentDefs/OverlookingTableOut", "FragmentDefs/OverlookingTableVAR", "FragmentDefs/PainterCleanBrush", "FragmentDefs/PainterCleanBrushIn", "FragmentDefs/PainterCleanBrushOut", "FragmentDefs/PainterCleanBrush_VAR", "FragmentDefs/PainterSkullListen", "FragmentDefs/PainterSkullListenIn", "FragmentDefs/PainterSkullListenOut", "FragmentDefs/PainterSkullListen_VAR", "FragmentDefs/Party_Barrel_Drinking_HoldingCup", "FragmentDefs/Party_Barrel_Drunk_Drinking_HoldingCup", "FragmentDefs/Party_DancingPlayerWithFemale_Player", "FragmentDefs/Party_Duo_Sitting_Drunk_TalkingAndDrinkingAndCheering_PickingCup_01_Gestures_Leader", "FragmentDefs/Party_Duo_Sitting_Drunk_TalkingAndDrinkingAndCheering_PickingCup_01_Gestures_Minion", "FragmentDefs/Party_Duo_Sitting_Drunk_TalkingAndDrinkingAndCheering_PickingCup_Leader", "FragmentDefs/Party_Duo_Sitting_Drunk_TalkingAndDrinkingAndCheering_PickingCup_Minion", "FragmentDefs/Party_Duo_Sitting_TalkingAndDrinkingAndCheering_PickingCup_01_Gestures_Leader", "FragmentDefs/Party_Duo_Sitting_TalkingAndDrinkingAndCheering_PickingCup_01_Gestures_Minion", "FragmentDefs/Party_Duo_Sitting_TalkingAndDrinkingAndCheering_PickingCup_Leader", "FragmentDefs/Party_Duo_Sitting_TalkingAndDrinkingAndCheering_PickingCup_Minion", "FragmentDefs/Party_Duo_Standing_Dancing_In", "FragmentDefs/Party_Duo_Standing_Dancing_Loop", "FragmentDefs/Party_Duo_Standing_Dancing_Out", "FragmentDefs/Party_Duo_Standing_Drunk_TalkingAndDrinkingAndCheering_HoldingCup_01_Gestures_Leader", "FragmentDefs/Party_Duo_Standing_Drunk_TalkingAndDrinkingAndCheering_HoldingCup_01_Gestures_Minion", "FragmentDefs/Party_Duo_Standing_Drunk_TalkingAndDrinkingAndCheering_HoldingCup_Leader", "FragmentDefs/Party_Duo_Standing_Drunk_TalkingAndDrinkingAndCheering_HoldingCup_Minion", "FragmentDefs/Party_Duo_Standing_TalkingAndDrinkingAndCheering_HoldingCup_01_Gestures_Leader", "FragmentDefs/Party_Duo_Standing_TalkingAndDrinkingAndCheering_HoldingCup_01_Gestures_Minion", "FragmentDefs/Party_Duo_Standing_TalkingAndDrinkingAndCheering_HoldingCup_Leader", "FragmentDefs/Party_Duo_Standing_TalkingAndDrinkingAndCheering_HoldingCup_Minion", "FragmentDefs/Party_Duo_Standing_Talking_Leader", "FragmentDefs/Party_Duo_Standing_Talking_Minion", "FragmentDefs/Party_Kneeling_Drunk_ThrowingUp", "FragmentDefs/Party_Leaning_Drinking_HoldingCup", "FragmentDefs/Party_Leaning_Drinking_HoldingCup_In", "FragmentDefs/Party_Leaning_Drinking_HoldingCup_Out", "FragmentDefs/Party_Leaning_Drunk_ThrowingUp", "FragmentDefs/Party_Lying_Drunk_Resting", "FragmentDefs/Party_Sitting_Drunk_Drinking_PickingCup", "FragmentDefs/Party_Sitting_Drunk_Drinking_PickingCup_VAR", "FragmentDefs/Party_Sitting_Talking", "FragmentDefs/Party_Sitting_Talking_VAR", "FragmentDefs/Party_Standing_Dancing", "FragmentDefs/Party_Standing_Dancing_In", "FragmentDefs/Party_Standing_Dancing_Out", "FragmentDefs/Party_Standing_Drinking_HoldingCup", "FragmentDefs/Party_Standing_Drinking_HoldingCup_In", "FragmentDefs/Party_Standing_Drinking_HoldingCup_Out", "FragmentDefs/Party_Standing_Drunk_Drinking_HoldingCup", "FragmentDefs/Party_Standing_Drunk_Talking", "FragmentDefs/Party_Standing_Drunk_TalkingAndDrinking_HoldingCup", "FragmentDefs/Party_Standing_PlayingFlute_HoldingFlute", "FragmentDefs/Party_Standing_PlayingLute_HoldingLute", "FragmentDefs/Party_Standing_Talking", "FragmentDefs/Party_Standing_TalkingAndDrinking_HoldingCup", "FragmentDefs/Party_Standing_TalkingAndDrinking_HoldingCup_In", "FragmentDefs/Party_Standing_TalkingAndDrinking_HoldingCup_Out", "FragmentDefs/PaviseKneel", "FragmentDefs/PaviseKneel2Stealth", "FragmentDefs/PaviseKneelIn", "FragmentDefs/PaviseKneelOut", "FragmentDefs/PaviseLaydown", "FragmentDefs/PaviseStealth", "FragmentDefs/PaviseStealth2Idle", "FragmentDefs/PaviseStealth2Kneel", "FragmentDefs/PickAxe", "FragmentDefs/PickFishingRod", "FragmentDefs/PickFrom", "FragmentDefs/PickLadder", "FragmentDefs/PickScuttle", "FragmentDefs/Picking", "FragmentDefs/PickingHerbs", "FragmentDefs/PickingHerbsNPC", "FragmentDefs/PickingHerbsNPCIn", "FragmentDefs/PickingHerbsNPCOut", "FragmentDefs/PickingRose", "FragmentDefs/Pillory", "FragmentDefs/PilloryOut", "FragmentDefs/Piss", "FragmentDefs/PissDrunk", "FragmentDefs/PlaceAxe", "FragmentDefs/PlaceFishingRod", "FragmentDefs/PlaceScuttle", "FragmentDefs/PlaceTo", "FragmentDefs/Placing", "FragmentDefs/PlacingFromInventory", "FragmentDefs/PlayFluteSong", "FragmentDefs/PlayingFlute", "FragmentDefs/PlayingFluteIn", "FragmentDefs/PlayingFluteOut", "FragmentDefs/PlayingFlute_VAR", "FragmentDefs/Poacher", "FragmentDefs/PoacherOut", "FragmentDefs/Pointing", "FragmentDefs/PolearmFallToSleep", "FragmentDefs/PolearmFallToSleepIn", "FragmentDefs/PolearmFallToSleepInFromIdle", "FragmentDefs/PolearmFallToSleepOut", "FragmentDefs/PolearmFallToSleepOutToIdle", "FragmentDefs/PrayKneeler", "FragmentDefs/PrayKneelerIn", "FragmentDefs/PrayKneelerOut", "FragmentDefs/PrayKneeling", "FragmentDefs/PrayKneelingBed", "FragmentDefs/PrayKneelingIn", "FragmentDefs/PrayKneelingOut", "FragmentDefs/PraySitting", "FragmentDefs/PrayStand", "FragmentDefs/PrayStandIn", "FragmentDefs/PrayStandLong", "FragmentDefs/PrayStandOut", "FragmentDefs/PrayStandShort", "FragmentDefs/PretendingIllness", "FragmentDefs/PriestBeggarFaceDownGift", "FragmentDefs/PriestBeggarFaceDownIn", "FragmentDefs/PriestBeggarFaceDownOut", "FragmentDefs/PriestBeggarKneelGift", "FragmentDefs/PriestBeggarKneelIn", "FragmentDefs/PriestBeggarKneelOut", "FragmentDefs/PriestConfession", "FragmentDefs/PriestConfessionIn", "FragmentDefs/PriestConfessionOut", "FragmentDefs/PriestConfessionSinner", "FragmentDefs/PriestConfessionSinnerIn", "FragmentDefs/PriestConfessionSinnerOut", "FragmentDefs/PriestConfessionSinner_VAR", "FragmentDefs/PriestConfession_VAR", "FragmentDefs/PriestRepairFloorHammerIn", "FragmentDefs/PriestRepairFloorHammerOut", "FragmentDefs/PriestRepairFloorIn", "FragmentDefs/PriestRepairFloorLoop", "FragmentDefs/PriestRepairFloorLoop_VAR", "FragmentDefs/PriestRepairFloorNext", "FragmentDefs/PriestRepairFloorOut", "FragmentDefs/PriestSermon", "FragmentDefs/PriestSermonIn", "FragmentDefs/PriestSermonOut", "FragmentDefs/PriestSermonOutdoor", "FragmentDefs/PriestSermonVAR", "FragmentDefs/PriestSickCheckIn", "FragmentDefs/PriestSickCheckLoop", "FragmentDefs/PriestSickCheckOut", "FragmentDefs/PutMoneyOnGround", "FragmentDefs/QuestSoldierHidingBarricadeFront", "FragmentDefs/QuestSoldierHidingBarricadeFrontIn", "FragmentDefs/QuestSoldierHidingBarricadeFrontOut", "FragmentDefs/QuestSoldierHidingBarricadeFront_VAR", "FragmentDefs/QuestSoldierHidingBarricadeLeftOut", "FragmentDefs/QuestVineDealingIn", "FragmentDefs/QuestVineDealingLoop", "FragmentDefs/QuestVineDealingLoop_VAR", "FragmentDefs/QuestVineDealingOut", "FragmentDefs/Quest_AlbieInjuredBed", "FragmentDefs/Quest_AlbieInjuredGround", "FragmentDefs/Quest_AlbieInjuredPickupBedAlbie", "FragmentDefs/Quest_AlbieInjuredPickupBedPlayer", "FragmentDefs/Quest_Ambush", "FragmentDefs/Quest_AssassinThreat", "FragmentDefs/Quest_AssassinThreatAxe", "FragmentDefs/Quest_AssassinThreatMace", "FragmentDefs/Quest_AssassinThreatSword", "FragmentDefs/Quest_AttackOnFemale", "FragmentDefs/Quest_AttackOnFemaleDrowning", "FragmentDefs/Quest_AttackOnFemalePullOnGround", "FragmentDefs/Quest_AttackOnFemaleUndercutting", "FragmentDefs/Quest_AttackOnLyingFemale", "FragmentDefs/Quest_AttackOnLyingFemaleOut", "FragmentDefs/Quest_AttackOnMale", "FragmentDefs/Quest_AttackOnMaleDrowning", "FragmentDefs/Quest_AttackOnMaleDrowningFirstFrame", "FragmentDefs/Quest_AttackOnMaleDrowningFirstFrameIn", "FragmentDefs/Quest_AttackOnMaleDrowningFirstFrameInSlave", "FragmentDefs/Quest_AttackOnMaleDrowningFirstFrameSlave", "FragmentDefs/Quest_AttackOnMaleDrowningSlave", "FragmentDefs/Quest_AttackOnMaleHigherWall", "FragmentDefs/Quest_AttackOnMaleHigherWallIn", "FragmentDefs/Quest_AttackOnMaleHigherWallInSlave", "FragmentDefs/Quest_AttackOnMaleHigherWallOut", "FragmentDefs/Quest_AttackOnMaleHigherWallOutSlave", "FragmentDefs/Quest_AttackOnMaleHigherWallOutSlave_AlteredSound", "FragmentDefs/Quest_AttackOnMaleHigherWallSlave", "FragmentDefs/Quest_AttackOnMaleHigherWallSlave_VAR", "FragmentDefs/Quest_AttackOnMaleHigherWall_VAR", "FragmentDefs/Quest_AttackOnMaleSlave", "FragmentDefs/Quest_AttackOnMaleUndercutting", "FragmentDefs/Quest_AttackOnMaleUndercuttingSlave", "FragmentDefs/Quest_AttackOnMaleWall", "FragmentDefs/Quest_AttackOnMaleWallIn", "FragmentDefs/Quest_AttackOnMaleWallInSlave", "FragmentDefs/Quest_AttackOnMaleWallOut", "FragmentDefs/Quest_AttackOnMaleWallOutSlave", "FragmentDefs/Quest_AttackOnMaleWallSlave", "FragmentDefs/Quest_AttackOnMaleWallSlave_VAR", "FragmentDefs/Quest_AttackOnMaleWall_VAR", "FragmentDefs/Quest_BattleLngswCharge", "FragmentDefs/Quest_BattleLngswCommand", "FragmentDefs/Quest_BattleLngswDuckDown", "FragmentDefs/Quest_BattleLngswGoThere", "FragmentDefs/Quest_BattleLngswLookAround", "FragmentDefs/Quest_BattleLngsw_NoVariants", "FragmentDefs/Quest_BlockadeFireSC04Synagogue", "FragmentDefs/Quest_BlockadeFireSC04SynagogueSlave", "FragmentDefs/Quest_BrabantHidingCart", "FragmentDefs/Quest_BrabantHidingCartFrontIn", "FragmentDefs/Quest_BrabantHidingCartFrontOut", "FragmentDefs/Quest_BrabantHidingCartRightIn", "FragmentDefs/Quest_BrabantHidingCartRightOut", "FragmentDefs/Quest_BrabantHidingCart_VAR", "FragmentDefs/Quest_BrabantHidingStairs", "FragmentDefs/Quest_BrabantHidingStairsIn", "FragmentDefs/Quest_BrabantHidingStairsOut", "FragmentDefs/Quest_BrabantHidingStairs_VAR", "FragmentDefs/Quest_ButtHit", "FragmentDefs/Quest_ButtHittFall", "FragmentDefs/Quest_CaponBreathingIn", "FragmentDefs/Quest_CaponBreathingLoop", "FragmentDefs/Quest_CaponBreathingOut", "FragmentDefs/Quest_CaponLookAround", "FragmentDefs/Quest_CaponLookAroundIn", "FragmentDefs/Quest_CaponLookAroundOut", "FragmentDefs/Quest_CaponPass", "FragmentDefs/Quest_CaponSneaking", "FragmentDefs/Quest_CaptiveCuttofDeath", "FragmentDefs/Quest_CaptiveCuttofIdle", "FragmentDefs/Quest_CaptiveIdle", "FragmentDefs/Quest_CaptiveIdleDeath", "FragmentDefs/Quest_ChargeForward", "FragmentDefs/Quest_CheckingArtOnWall", "FragmentDefs/Quest_ChokeToDeath", "FragmentDefs/Quest_ChokeToDeathSlave", "FragmentDefs/Quest_CleaningVomit", "FragmentDefs/Quest_CollectionCarcasses", "FragmentDefs/Quest_CombatAttackComboDeath", "FragmentDefs/Quest_CombatHitComboDeath", "FragmentDefs/Quest_CrawlingShotToDeath", "FragmentDefs/Quest_CrawlingToDeath", "FragmentDefs/Quest_CrossbowCrouchIdleAim", "FragmentDefs/Quest_CrossbowCrouchIdleAimIn", "FragmentDefs/Quest_CrossbowCrouchIdleAimOut", "FragmentDefs/Quest_CrossbowHitFallFromWall", "FragmentDefs/Quest_CrossbowIdleAim", "FragmentDefs/Quest_CrossbowIdleAimIn", "FragmentDefs/Quest_CrossbowIdleAimOut", "FragmentDefs/Quest_CrouchWithRangedWeapon", "FragmentDefs/Quest_DoorBeakThroughAction", "FragmentDefs/Quest_DoorBeakThroughLoop", "FragmentDefs/Quest_DoorKickedOut", "FragmentDefs/Quest_DrinkingOnBench", "FragmentDefs/Quest_DrinkingOnBench02", "FragmentDefs/Quest_DrinkingOnBenchIn", "FragmentDefs/Quest_DrinkingOnBenchIn02", "FragmentDefs/Quest_DrinkingOnBenchOut", "FragmentDefs/Quest_DrunkFall", "FragmentDefs/Quest_DyingHerbalist", "FragmentDefs/Quest_DyingHerbalistDead", "FragmentDefs/Quest_ExpellingDogIn", "FragmentDefs/Quest_ExpellingDogLoop", "FragmentDefs/Quest_ExpellingDogOut", "FragmentDefs/Quest_FakePick", "FragmentDefs/Quest_FakePlace", "FragmentDefs/Quest_FindingLetter", "FragmentDefs/Quest_Firestarter", "FragmentDefs/Quest_FistFightSurrenderTaunt", "FragmentDefs/Quest_FreeBlock", "FragmentDefs/Quest_FreeBlock_Out", "FragmentDefs/Quest_GovernorCommand", "FragmentDefs/Quest_GroundDaggerKill", "FragmentDefs/Quest_GroundDaggerKillSlave", "FragmentDefs/Quest_Guard", "FragmentDefs/Quest_GuardHlbrd", "FragmentDefs/Quest_GuardHlbrdIn", "FragmentDefs/Quest_GuardHlbrdInFromIdle", "FragmentDefs/Quest_GuardHlbrdOut", "FragmentDefs/Quest_GuardHlbrdOutToIdle", "FragmentDefs/Quest_GuardHlbrd_VAR", "FragmentDefs/Quest_GuardVAR", "FragmentDefs/Quest_HangmanCowLoop", "FragmentDefs/Quest_HangmanCutoff", "FragmentDefs/Quest_HangmanCutoffSlave", "FragmentDefs/Quest_HangmanDeath", "FragmentDefs/Quest_HangmanDeathLoop", "FragmentDefs/Quest_HangmanLoop", "FragmentDefs/Quest_HeadShot", "FragmentDefs/Quest_HenryStoppedByBandit", "FragmentDefs/Quest_HenryStoppedByBanditSlave", "FragmentDefs/Quest_HerbalistRescue", "FragmentDefs/Quest_HerbalistRescue_stone", "FragmentDefs/Quest_HeroPose", "FragmentDefs/Quest_HitFallFromWall", "FragmentDefs/Quest_HoldDoor", "FragmentDefs/Quest_HoldDoorOut", "FragmentDefs/Quest_HorsePointingDirections", "FragmentDefs/Quest_HostageSituation_HoldHostage_Calm", "FragmentDefs/Quest_HostageSituation_HoldHostage_CalmToTense", "FragmentDefs/Quest_HostageSituation_HoldHostage_Calm_In", "FragmentDefs/Quest_HostageSituation_HoldHostage_Tense", "FragmentDefs/Quest_HostageSituation_HoldHostage_TenseToCalm", "FragmentDefs/Quest_HostageSituation_HoldHostage_Tense_In", "FragmentDefs/Quest_HostageSituation_HostageGetsHit_HostageDies_KidnapperToCombat", "FragmentDefs/Quest_HostageSituation_KidnapperGetsHit_KidnapperDies_HostageToGround", "FragmentDefs/Quest_HostageSituation_KidnapperGetsHit_KidnapperToCombat_HostageToGround", "FragmentDefs/Quest_HostageSituation_KidnapperGoesToCombat", "FragmentDefs/Quest_HostageSituation_KidnapperKillsHostage_KidnapperToCombat", "FragmentDefs/Quest_HostageSituation_KidnapperKillsHostage_KidnapperToIdle", "FragmentDefs/Quest_HostageSituation_KidnapperReleasesHostage_BothToIdle", "FragmentDefs/Quest_HostageSituation_KidnapperReleasesHostage_HostageKillsKidnapper", "FragmentDefs/Quest_HostageSituation_PlayerUntyingHostageOnGround", "FragmentDefs/Quest_HugLong", "FragmentDefs/Quest_HugShort", "FragmentDefs/Quest_HunterInjury_idle", "FragmentDefs/Quest_HunterInjury_idleLie", "FragmentDefs/Quest_HunterInjury_idleScared", "FragmentDefs/Quest_HunterInjury_idleScared_toIdle", "FragmentDefs/Quest_HunterInjury_idleStand", "FragmentDefs/Quest_HunterInjury_jump", "FragmentDefs/Quest_HunterInjury_lieDown", "FragmentDefs/Quest_HunterInjury_standup", "FragmentDefs/Quest_IdleToTreating", "FragmentDefs/Quest_IdleWithWeapon", "FragmentDefs/Quest_InjuryLaydownGetUpDeath", "FragmentDefs/Quest_InjurySleepToIdle", "FragmentDefs/Quest_IntestinalLavatory", "FragmentDefs/Quest_IntestinalLavatoryBlock", "FragmentDefs/Quest_IntestinalStart", "FragmentDefs/Quest_KickedOutDoor", "FragmentDefs/Quest_Leaning", "FragmentDefs/Quest_LeaningGesture", "FragmentDefs/Quest_Leans02In", "FragmentDefs/Quest_Leans02Loop", "FragmentDefs/Quest_Leans02Out", "FragmentDefs/Quest_LeansIn", "FragmentDefs/Quest_LeansLoop", "FragmentDefs/Quest_LeansOut", "FragmentDefs/Quest_LidRemoval", "FragmentDefs/Quest_ListeningCareful", "FragmentDefs/Quest_ListeningTorch", "FragmentDefs/Quest_LockedDoor", "FragmentDefs/Quest_LockedDoorIn", "FragmentDefs/Quest_LockedDoorStepAwayLeft", "FragmentDefs/Quest_LockedDoorStepOnLeft", "FragmentDefs/Quest_LockedDoor_VAR", "FragmentDefs/Quest_LostKeys_Argument", "FragmentDefs/Quest_LouteTake", "FragmentDefs/Quest_MagicArrowTest", "FragmentDefs/Quest_ManSittingPrison", "FragmentDefs/Quest_ManSittingPrisonIn", "FragmentDefs/Quest_ManSittingPrisonOut", "FragmentDefs/Quest_Maypole", "FragmentDefs/Quest_MotionIdleWithoutVariations", "FragmentDefs/Quest_NervousStand", "FragmentDefs/Quest_OpeningGate", "FragmentDefs/Quest_PassedOutDrunk", "FragmentDefs/Quest_PettingHorseIn", "FragmentDefs/Quest_PettingHorseLoop", "FragmentDefs/Quest_PettingHorseOut", "FragmentDefs/Quest_PickingDagger", "FragmentDefs/Quest_PickingDaggerFromCorpse", "FragmentDefs/Quest_PickingHuntingSword", "FragmentDefs/Quest_PickupFemale", "FragmentDefs/Quest_PoisoningTankardSitting", "FragmentDefs/Quest_PoisoningTankardStanding", "FragmentDefs/Quest_PourWine", "FragmentDefs/Quest_PourWine_Red", "FragmentDefs/Quest_PrayingDead", "FragmentDefs/Quest_PrayingDeadIn", "FragmentDefs/Quest_PrayingDeadOut", "FragmentDefs/Quest_PrayingJew", "FragmentDefs/Quest_PrayingJewIn", "FragmentDefs/Quest_PrayingJewOut", "FragmentDefs/Quest_Prepadeni_StoppedByBandit_Bandit", "FragmentDefs/Quest_Prepadeni_StoppedByBandit_Player", "FragmentDefs/Quest_PushLadder", "FragmentDefs/Quest_PutdownFemale", "FragmentDefs/Quest_RunToIdle", "FragmentDefs/Quest_SalesAssistant", "FragmentDefs/Quest_SalesAssistantIn", "FragmentDefs/Quest_SalesAssistantOut", "FragmentDefs/Quest_SalesAssistant_Lure", "FragmentDefs/Quest_SearchWithTorch", "FragmentDefs/Quest_SearchWithTorchFront", "FragmentDefs/Quest_SearchWithTorchLeft", "FragmentDefs/Quest_SearchWithTorchRight", "FragmentDefs/Quest_SearchingBushIn", "FragmentDefs/Quest_SearchingBushLoop", "FragmentDefs/Quest_SearchingBushOut", "FragmentDefs/Quest_SearchingDeathbodyFound", "FragmentDefs/Quest_SearchingDeathbodyVAR", "FragmentDefs/Quest_SecretOutKnife", "FragmentDefs/Quest_Sharlatan", "FragmentDefs/Quest_ShowOff", "FragmentDefs/Quest_ShowOffIn", "FragmentDefs/Quest_ShowOffOut", "FragmentDefs/Quest_ShowOff_VAR", "FragmentDefs/Quest_SittingSad", "FragmentDefs/Quest_SittingSadIn", "FragmentDefs/Quest_SittingSadOut", "FragmentDefs/Quest_SittingSimek", "FragmentDefs/Quest_SittingTableToNoTable", "FragmentDefs/Quest_SittingTableToNoTableIn", "FragmentDefs/Quest_SittingTableToNoTableOut", "FragmentDefs/Quest_SleepPotion", "FragmentDefs/Quest_SoldierBoredIn", "FragmentDefs/Quest_SoldierBoredLoop", "FragmentDefs/Quest_SoldierBoredOut", "FragmentDefs/Quest_SpillingPotion", "FragmentDefs/Quest_StandByObstacleDaggerKill", "FragmentDefs/Quest_StandByObstacleDaggerKillSlave", "FragmentDefs/Quest_StandHlbrdKill", "FragmentDefs/Quest_StandHlbrdKillSlave", "FragmentDefs/Quest_StandHlbrdKilledFallDown", "FragmentDefs/Quest_StandSalute", "FragmentDefs/Quest_StandSalute_Guard", "FragmentDefs/Quest_StealSwordPick", "FragmentDefs/Quest_StealSwordPlace", "FragmentDefs/Quest_StomachShot", "FragmentDefs/Quest_SwapRope", "FragmentDefs/Quest_Tailor", "FragmentDefs/Quest_TailorIn", "FragmentDefs/Quest_TailorOut", "FragmentDefs/Quest_TailorVAR", "FragmentDefs/Quest_TakeArtefactFromGrave_Bandits", "FragmentDefs/Quest_TakeArtefactFromGrave_NoBandits", "FragmentDefs/Quest_TakeSwordFromGrave", "FragmentDefs/Quest_TarasMuraHalt", "FragmentDefs/Quest_TarasMuraTorch", "FragmentDefs/Quest_TastingSaltpeter", "FragmentDefs/Quest_ThrowDecoy", "FragmentDefs/Quest_ThrowDecoyIn", "FragmentDefs/Quest_ThrowDecoyOut", "FragmentDefs/Quest_ThrowDecoy_OneShot", "FragmentDefs/Quest_ThrustBull", "FragmentDefs/Quest_ThrustBullIn", "FragmentDefs/Quest_ThrustBullOut", "FragmentDefs/Quest_ThrustBullSleeping", "FragmentDefs/Quest_TiedUp_SittingWithoutPole_Out", "FragmentDefs/Quest_TiedUp_Wounded_In", "FragmentDefs/Quest_TiedUp_Wounded_Loop", "FragmentDefs/Quest_TiedUp_Wounded_Out", "FragmentDefs/Quest_TiedUp_Wounded_Released", "FragmentDefs/Quest_Tracer", "FragmentDefs/Quest_TracerVar1", "FragmentDefs/Quest_TracerVar2", "FragmentDefs/Quest_TracerVar3", "FragmentDefs/Quest_Treating", "FragmentDefs/Quest_TreatingIn", "FragmentDefs/Quest_TreatingOut", "FragmentDefs/Quest_TreatingToIdle", "FragmentDefs/Quest_TreatingWounded", "FragmentDefs/Quest_Treating_AllInOne", "FragmentDefs/Quest_Treating_VAR", "FragmentDefs/Quest_Treating_oneShot", "FragmentDefs/Quest_UnderHorse", "FragmentDefs/Quest_UnderHorseRelease", "FragmentDefs/Quest_UnderHorseReleaseCapon", "FragmentDefs/Quest_UnderHorseReleaseMaster", "FragmentDefs/Quest_UnderHorseReleaseSlave", "FragmentDefs/Quest_UnsuccessfulDoorBreak", "FragmentDefs/Quest_UnsuccessfulDoorBreakIn", "FragmentDefs/Quest_UnsuccessfulDoorBreakOut", "FragmentDefs/Quest_UnsuccessfulDoorBreak_VAR", "FragmentDefs/Quest_UnsureKiller", "FragmentDefs/Quest_Watcher", "FragmentDefs/Quest_WatcherIn", "FragmentDefs/Quest_WatcherInSlave", "FragmentDefs/Quest_WatcherLookAt", "FragmentDefs/Quest_WatcherOut", "FragmentDefs/Quest_WatcherOutSlave", "FragmentDefs/Quest_WatcherSide", "FragmentDefs/Quest_WatcherSideIn", "FragmentDefs/Quest_WatcherSideInSlave", "FragmentDefs/Quest_WatcherSideOut", "FragmentDefs/Quest_WatcherSideOutSlave", "FragmentDefs/Quest_WatcherSideSlave", "FragmentDefs/Quest_WatcherSideSlave_Stare", "FragmentDefs/Quest_WatcherSide_Stare", "FragmentDefs/Quest_WatcherSlave", "FragmentDefs/Quest_WatcherSlave_Stare", "FragmentDefs/Quest_Watcher_Stare", "FragmentDefs/Quest_WineDealing_1", "FragmentDefs/Quest_WineDealing_2", "FragmentDefs/Quest_WineDealing_In", "FragmentDefs/Quest_WineDealing_Loop", "FragmentDefs/Quest_WineDealing_Out", "FragmentDefs/Quest_Zachrana_DarkWoods_Capon", "FragmentDefs/Quest_Zachrana_DarkWoods_Player", "FragmentDefs/Quest_Zachrana_DarkWoods_SynchroWalk_Capon", "FragmentDefs/Quest_Zachrana_DarkWoods_SynchroWalk_Player", "FragmentDefs/Quest_artefakt_lgswOnShoulder", "FragmentDefs/Ragdoll", "FragmentDefs/RagdollAction", "FragmentDefs/ReadingBook", "FragmentDefs/ReadingBookIn", "FragmentDefs/ReadingBookOut", "FragmentDefs/ReadingBookVAR", "FragmentDefs/ReadingBookstand", "FragmentDefs/ReadingBookstandIn", "FragmentDefs/ReadingBookstandOut", "FragmentDefs/ReadingFromShelfIn", "FragmentDefs/ReadingFromShelfOut", "FragmentDefs/ReeveControll", "FragmentDefs/ReeveControllIn", "FragmentDefs/ReeveControllOut", "FragmentDefs/RepairFence", "FragmentDefs/RepairFenceHammer", "FragmentDefs/RepairFenceHammerIn", "FragmentDefs/RepairFenceHammerOut", "FragmentDefs/RepairFenceHammer_VAR", "FragmentDefs/RepairFenceIn", "FragmentDefs/RepairFenceOut", "FragmentDefs/ResinCarriers", "FragmentDefs/RifleLoaded_VAR", "FragmentDefs/RoasterEmptyBasket", "FragmentDefs/RoasterService", "FragmentDefs/RoasterServiceIn", "FragmentDefs/RoasterServiceOut", "FragmentDefs/RoasterServiceVAR", "FragmentDefs/SackWagoonPick", "FragmentDefs/SackWagoonPlace", "FragmentDefs/SaddleBondingCaress", "FragmentDefs/SaddleBondingPat", "FragmentDefs/SamuelWallProspectingFail", "FragmentDefs/SamuelWallProspectingSuccess", "FragmentDefs/Scare", "FragmentDefs/Scared", "FragmentDefs/ScaredIdle", "FragmentDefs/Schumacher", "FragmentDefs/SchumacherIn", "FragmentDefs/SchumacherOut", "FragmentDefs/SchumacherVAR", "FragmentDefs/Scooping", "FragmentDefs/ScribeStand", "FragmentDefs/ScribeStandIn", "FragmentDefs/ScribeStandOut", "FragmentDefs/Scribe_BookFromRead", "FragmentDefs/Scribe_BookReturn", "FragmentDefs/Scribe_BookTake", "FragmentDefs/Scribe_BookTakeIn", "FragmentDefs/Scribe_BookTakeLoop", "FragmentDefs/Scribe_BookTakeLoop_VAR", "FragmentDefs/Scribe_BookTakeOut", "FragmentDefs/Scribe_BookToRead", "FragmentDefs/Scribe_TableIn", "FragmentDefs/Scribe_TableListeningIn", "FragmentDefs/Scribe_TableListeningLoop", "FragmentDefs/Scribe_TableListeningLoop_VAR", "FragmentDefs/Scribe_TableListeningOut", "FragmentDefs/Scribe_TableLoop", "FragmentDefs/Scribe_TableLoop_VAR", "FragmentDefs/Scribe_TableOathIn", "FragmentDefs/Scribe_TableOathLoop", "FragmentDefs/Scribe_TableOathOut", "FragmentDefs/Scribe_TableOut", "FragmentDefs/Scribe_TableSit", "FragmentDefs/Scribe_TableStand", "FragmentDefs/SearchStand", "FragmentDefs/SearchStandLoop", "FragmentDefs/SearchingChest", "FragmentDefs/SearchingChestIn", "FragmentDefs/SearchingChestOut", "FragmentDefs/SelfBandaging", "FragmentDefs/Seller1Loop", "FragmentDefs/Seller2In", "FragmentDefs/Seller2Loop", "FragmentDefs/Seller2Loop_VAR", "FragmentDefs/Seller2Out", "FragmentDefs/Seller2ToSeller", "FragmentDefs/SellerDogReaction", "FragmentDefs/SellerIn", "FragmentDefs/SellerInvite", "FragmentDefs/SellerLoop", "FragmentDefs/SellerLoop_VAR", "FragmentDefs/SellerOut", "FragmentDefs/SellerSale", "FragmentDefs/SellerShopping2Pay", "FragmentDefs/SellerToSeller2", "FragmentDefs/SetFree", "FragmentDefs/Sharpening", "FragmentDefs/SharpeningDialog", "FragmentDefs/SharpeningDialog_VAR", "FragmentDefs/SharpeningIn", "FragmentDefs/SharpeningMinigame", "FragmentDefs/SharpeningMinigameIn", "FragmentDefs/SharpeningMinigameOut", "FragmentDefs/SharpeningOut", "FragmentDefs/Shopping", "FragmentDefs/ShoppingIn", "FragmentDefs/ShoppingOut", "FragmentDefs/ShoppingVAR", "FragmentDefs/ShortButchering", "FragmentDefs/SickPotion", "FragmentDefs/SickPotionFemaleSlave", "FragmentDefs/SickPotionSlave", "FragmentDefs/SickPotion_Bed", "FragmentDefs/SickPotion_Ground", "FragmentDefs/SitDown", "FragmentDefs/Sitting", "FragmentDefs/SittingIdle", "FragmentDefs/SittingIdle_VAR", "FragmentDefs/SittingShitty", "FragmentDefs/SittingTableChatListener", "FragmentDefs/SittingTableChatListenerIn", "FragmentDefs/SittingTableChatListenerInMirrored", "FragmentDefs/SittingTableChatListenerMirrored", "FragmentDefs/SittingTableChatListenerOut", "FragmentDefs/SittingTableChatListenerOutMirrored", "FragmentDefs/SittingTableChatListener_Var01", "FragmentDefs/SittingTableChatListener_Var01In", "FragmentDefs/SittingTableChatListener_Var01InMirrored", "FragmentDefs/SittingTableChatListener_Var01Mirrored", "FragmentDefs/SittingTableChatListener_Var01Out", "FragmentDefs/SittingTableChatListener_Var01OutMirrored", "FragmentDefs/SittingTableChatListener_Var02", "FragmentDefs/SittingTableChatListener_Var02In", "FragmentDefs/SittingTableChatListener_Var02InMirrored", "FragmentDefs/SittingTableChatListener_Var02Mirrored", "FragmentDefs/SittingTableChatListener_Var02Out", "FragmentDefs/SittingTableChatListener_Var02OutMirrored", "FragmentDefs/SittingTableChatTeller", "FragmentDefs/SittingTableChatTellerIn", "FragmentDefs/SittingTableChatTellerInMirrored", "FragmentDefs/SittingTableChatTellerMirrored", "FragmentDefs/SittingTableChatTellerOut", "FragmentDefs/SittingTableChatTellerOutMirrored", "FragmentDefs/SittingTableChatTeller_Var", "FragmentDefs/SittingTableChatTeller_VarIn", "FragmentDefs/SittingTableChatTeller_VarInMirrored", "FragmentDefs/SittingTableChatTeller_VarMirrored", "FragmentDefs/SittingTableChatTeller_VarOut", "FragmentDefs/SittingTableChatTeller_VarOutMirrored", "FragmentDefs/SittingVariationIn", "FragmentDefs/SittingVariationLoop", "FragmentDefs/SittingVariationOut", "FragmentDefs/SkalitzAbuse", "FragmentDefs/SkalitzAbuse_ToCombat", "FragmentDefs/SleepOnTable", "FragmentDefs/SleepOnTableIn", "FragmentDefs/SleepOnTableOut", "FragmentDefs/SmithForging", "FragmentDefs/SmithForgingCoop", "FragmentDefs/SmithForgingCoopCallHelper", "FragmentDefs/SmithForgingCoopIn", "FragmentDefs/SmithForgingCoopOut", "FragmentDefs/SmithForgingDialog", "FragmentDefs/SmithForgingDialogIn", "FragmentDefs/SmithForgingDialogOut", "FragmentDefs/SmithForgingDialog_VAR", "FragmentDefs/SmithForgingToHeating", "FragmentDefs/SmithGrab", "FragmentDefs/SmithHarden", "FragmentDefs/SmithHardenToNew", "FragmentDefs/SmithHeating", "FragmentDefs/SmithHeatingDialog", "FragmentDefs/SmithHeatingDialogIn", "FragmentDefs/SmithHeatingDialogOut", "FragmentDefs/SmithHeatingDialog_VAR", "FragmentDefs/SmithHeatingToForging", "FragmentDefs/SmithPlate", "FragmentDefs/SmithPlateIn", "FragmentDefs/SmithPlateOut", "FragmentDefs/SmithStokeFurnace", "FragmentDefs/SmithSwordGrab", "FragmentDefs/SmithSwordInsert", "FragmentDefs/SmokehouseSniff", "FragmentDefs/Soldier_Attention", "FragmentDefs/Soldier_Cheers", "FragmentDefs/SpaWash", "FragmentDefs/SpaWashIn", "FragmentDefs/SpaWashOut", "FragmentDefs/SpaWashToBath", "FragmentDefs/Speak", "FragmentDefs/SpillPotion", "FragmentDefs/SpillPotionTub", "FragmentDefs/StancePose", "FragmentDefs/StandBondingCaress", "FragmentDefs/StandBondingPat", "FragmentDefs/StandPlaingFluteIn", "FragmentDefs/StandPlaingFluteLoopFast", "FragmentDefs/StandPlaingFluteLoopSlow", "FragmentDefs/StandPlaingFluteOut", "FragmentDefs/StandUp", "FragmentDefs/StandingNervous", "FragmentDefs/StartFire", "FragmentDefs/StealthHidenCabinetIn", "FragmentDefs/StealthHidenCabinetLoop", "FragmentDefs/StealthHidenCabinetOut", "FragmentDefs/StealthHidenCabinetPullOut", "FragmentDefs/StealthHidenCabinetPullOut_NPC", "FragmentDefs/StealthRecognitionSmell", "FragmentDefs/StealthRecognitionStabilization", "FragmentDefs/StealthRecognitionStartle", "FragmentDefs/StockadeBarrel", "FragmentDefs/StockadeClimb", "FragmentDefs/StokeFireplace", "FragmentDefs/StokeKiln", "FragmentDefs/StokeKilnIn", "FragmentDefs/StokeKilnOut", "FragmentDefs/StokeStove", "FragmentDefs/StomachPainIdle", "FragmentDefs/StomachPainIdleDialog", "FragmentDefs/StomachPainIdle_VAR", "FragmentDefs/StomachPainOuthouse", "FragmentDefs/StomachPainOuthouseIn", "FragmentDefs/StomachPainOuthouseOut", "FragmentDefs/StomachPainSitdown", "FragmentDefs/StomachPainStandup", "FragmentDefs/StoneThrowingIn", "FragmentDefs/StoneThrowingMovement", "FragmentDefs/StoneThrowingOut", "FragmentDefs/StoneThrowingThrow", "FragmentDefs/StonemasonBasketClassifyServicePickup", "FragmentDefs/StonemasonBasketClassifyServicePlace", "FragmentDefs/StonemasonBasketGround", "FragmentDefs/StonemasonBasketOverWall", "FragmentDefs/StonemasonBasketPickup", "FragmentDefs/StonemasonBasketPlace", "FragmentDefs/StonemasonChisel", "FragmentDefs/StonemasonChiselIn", "FragmentDefs/StonemasonChiselOut", "FragmentDefs/StonemasonChiselVAR", "FragmentDefs/StonemasonDiggingIn", "FragmentDefs/StonemasonDiggingLoop", "FragmentDefs/StonemasonDiggingOut", "FragmentDefs/StonemasonDiggingVAR", "FragmentDefs/StonemasonPick", "FragmentDefs/StonemasonPickIdle", "FragmentDefs/StonemasonPickIn", "FragmentDefs/StonemasonPickInOnehand", "FragmentDefs/StonemasonPickOut", "FragmentDefs/StonemasonPickOutOnehand", "FragmentDefs/StonemasonPickSoft", "FragmentDefs/StonemasonPickSoftIn", "FragmentDefs/StonemasonPickSoftOut", "FragmentDefs/StonemasonPickSoftVAR", "FragmentDefs/StonemasonPickVAR", "FragmentDefs/StonemasonToCombat", "FragmentDefs/StoupaService", "FragmentDefs/StoupaServiceIn", "FragmentDefs/StoupaServiceOut", "FragmentDefs/Surrender", "FragmentDefs/SurrenderDialog", "FragmentDefs/SurrenderDialogToCombat", "FragmentDefs/SurrenderDialogToIdle", "FragmentDefs/SurrenderDialogToMove", "FragmentDefs/SurrenderIn", "FragmentDefs/SurrenderToCombat", "FragmentDefs/SurrenderToMove", "FragmentDefs/SwapWeapon", "FragmentDefs/Sweeping", "FragmentDefs/SweepingFloor", "FragmentDefs/SweepingFloorDialog", "FragmentDefs/SweepingFloorWalking", "FragmentDefs/SynchrowalkLoop", "FragmentDefs/Tailor", "FragmentDefs/TailorIn", "FragmentDefs/TailorOut", "FragmentDefs/TailorPattern", "FragmentDefs/TailorPatternIn", "FragmentDefs/TailorPatternOut", "FragmentDefs/TailorPattern_VAR", "FragmentDefs/TailorSewingIn", "FragmentDefs/TailorSewingLoop", "FragmentDefs/TailorSewingLoop_VAR", "FragmentDefs/TailorSewingOut", "FragmentDefs/TailorVAR", "FragmentDefs/TalmLadderSiege1Action", "FragmentDefs/TalmLadderSiege1Idle", "FragmentDefs/TalmLadderSiege2Action", "FragmentDefs/TalmLadderSiege2Idle", "FragmentDefs/TalmLadderSiege3Action", "FragmentDefs/TalmLadderSiege3Idle", "FragmentDefs/TannerScraping", "FragmentDefs/TannerScrapingIn", "FragmentDefs/TannerScrapingOut", "FragmentDefs/TannerScrapingVAR", "FragmentDefs/TannerWashing", "FragmentDefs/TannerWashingIn", "FragmentDefs/TannerWashingOut", "FragmentDefs/TannerWashingVAR", "FragmentDefs/Test_Emphasis", "FragmentDefs/Test_HalberdierGuard_Oneshot", "FragmentDefs/Test_HalberdierGuard_Transition", "FragmentDefs/Test_IngameDialogPose_In", "FragmentDefs/Test_IngameDialogPose_Loop", "FragmentDefs/Test_IngameDialogPose_Out", "FragmentDefs/Test_Party_Standing_Dancing_In", "FragmentDefs/Test_SynchroWalk_Capon", "FragmentDefs/Test_SynchroWalk_Fail_Capon", "FragmentDefs/Test_SynchroWalk_Fail_Player", "FragmentDefs/Test_SynchroWalk_Player", "FragmentDefs/Test_SynchroWalk_Success_Capon", "FragmentDefs/Test_SynchroWalk_Success_Player", "FragmentDefs/Test_SynchroWalk_V2_Fail_Capon", "FragmentDefs/Test_SynchroWalk_V2_Fail_Player", "FragmentDefs/Test_SynchroWalk_V2_Start_Capon", "FragmentDefs/Test_SynchroWalk_V2_Start_Player", "FragmentDefs/Test_SynchroWalk_V2_Success_Capon", "FragmentDefs/Test_SynchroWalk_V2_Success_Player", "FragmentDefs/Test_SynchroWalk_V3_Fail_Capon", "FragmentDefs/Test_SynchroWalk_V3_Fail_Player", "FragmentDefs/Test_SynchroWalk_V3_Success_Capon", "FragmentDefs/Test_SynchroWalk_V3_Success_Player", "FragmentDefs/Tied", "FragmentDefs/TiedToTree", "FragmentDefs/TiedUpIdle_Slave", "FragmentDefs/TiedUpIn_Slave", "FragmentDefs/TiedUpOut_Master", "FragmentDefs/TiedUpOut_Slave", "FragmentDefs/Tied_VAR", "FragmentDefs/TournamentBlowhorn", "FragmentDefs/TournamentBlowhornIn", "FragmentDefs/TournamentBlowhornOut", "FragmentDefs/TournamentCheersHappy", "FragmentDefs/TournamentCheersHappyGesture", "FragmentDefs/TournamentCheersSad", "FragmentDefs/TournamentCheersSadGesture", "FragmentDefs/TournamentCrowdHappy", "FragmentDefs/TournamentCrowdLeaningIn", "FragmentDefs/TournamentCrowdLeaningLoop", "FragmentDefs/TournamentCrowdLeaningOut", "FragmentDefs/TournamentCrowdSad", "FragmentDefs/TournamentCrowdStandingIn", "FragmentDefs/TournamentCrowdStandingLoop", "FragmentDefs/TournamentCrowdStandingOut", "FragmentDefs/TournamentCrowdStanding_VAR1", "FragmentDefs/TournamentCrowdStanding_VAR2", "FragmentDefs/TournamentCrowdStanding_VAR3", "FragmentDefs/TournamentCrowdStanding_VAR4", "FragmentDefs/TournamentIntro", "FragmentDefs/TournamentIntroCutscene", "FragmentDefs/TournamentIntroShld", "FragmentDefs/TournamentLost", "FragmentDefs/TournamentLostReaction", "FragmentDefs/TournamentSittingReaction", "FragmentDefs/TournamentSittingStretch", "FragmentDefs/TournamentStandStretch", "FragmentDefs/TournamentSurrender", "FragmentDefs/TournamentWon", "FragmentDefs/Tracer1", "FragmentDefs/Tracer2", "FragmentDefs/TranscribingIdle", "FragmentDefs/TranscribingIn", "FragmentDefs/TranscribingLoop", "FragmentDefs/TranscribingOut", "FragmentDefs/Trebuchet", "FragmentDefs/Uncharge", "FragmentDefs/Unload", "FragmentDefs/ViewingGround", "FragmentDefs/ViewingGroundIn", "FragmentDefs/ViewingGroundOut", "FragmentDefs/Vomit", "FragmentDefs/VomitDrunk", "FragmentDefs/WagonGo", "FragmentDefs/WagonIdle", "FragmentDefs/WagonIdle_VAR", "FragmentDefs/WagonIn", "FragmentDefs/WagonOut", "FragmentDefs/WagonOutFast", "FragmentDefs/WagonPush", "FragmentDefs/WagonPush2", "FragmentDefs/WagonPushIn", "FragmentDefs/WagonPushIn2", "FragmentDefs/WagonPushOut", "FragmentDefs/WagonPushOut2", "FragmentDefs/WagonStop", "FragmentDefs/WaitingStand", "FragmentDefs/WaitingStand2", "FragmentDefs/WaitingStand2_VAR", "FragmentDefs/WaitingStand3", "FragmentDefs/WaitingStand3_VAR", "FragmentDefs/WaitingStand4", "FragmentDefs/WaitingStand4_VAR", "FragmentDefs/WaitingStand5", "FragmentDefs/WaitingStand5_VAR", "FragmentDefs/WaitingStand6", "FragmentDefs/WaitingStand6_VAR", "FragmentDefs/WaitingStandIn", "FragmentDefs/WaitingStandIn2", "FragmentDefs/WaitingStandIn3", "FragmentDefs/WaitingStandNervous", "FragmentDefs/WaitingStandNervous2", "FragmentDefs/WaitingStandNervous2_VAR", "FragmentDefs/WaitingStandNervousIn", "FragmentDefs/WaitingStandNervousIn2", "FragmentDefs/WaitingStandNervousOut", "FragmentDefs/WaitingStandNervousOut2", "FragmentDefs/WaitingStandNervous_VAR", "FragmentDefs/WaitingStandOut", "FragmentDefs/WaitingStandOut2", "FragmentDefs/WaitingStandOut3", "FragmentDefs/WaitingStand_VAR", "FragmentDefs/Waiting_Nervous_LookingAround_In", "FragmentDefs/Waiting_Nervous_LookingAround_Loop", "FragmentDefs/Waiting_Nervous_LookingAround_Out", "FragmentDefs/WalkThrough", "FragmentDefs/WallLook", "FragmentDefs/WallLookIn", "FragmentDefs/WallLookOut", "FragmentDefs/WarmingHands", "FragmentDefs/WashFace", "FragmentDefs/WashFaceTub", "FragmentDefs/WashFaceTubIn", "FragmentDefs/WashFaceTubOut", "FragmentDefs/WashFaceTub_VAR", "FragmentDefs/WatchmanBlowhorn", "FragmentDefs/WeaponHolsterFull", "FragmentDefs/WeaponIdle", "FragmentDefs/WeaponShake", "FragmentDefs/Weeding", "FragmentDefs/WeedingIn", "FragmentDefs/WeedingOut", "FragmentDefs/WeedingVAR", "FragmentDefs/Well", "FragmentDefs/WellThrow", "FragmentDefs/Whittling", "FragmentDefs/WhittlingIn", "FragmentDefs/WhittlingOut", "FragmentDefs/WoodChopping_choppedFromStack", "FragmentDefs/WoodChopping_choppedToBasket", "FragmentDefs/WoodChopping_choppedToStack", "FragmentDefs/WoodChopping_choppedToStackIn", "FragmentDefs/WoodChopping_choppedToStackLoop", "FragmentDefs/WoodChopping_choppedToStackOut", "FragmentDefs/WoodChopping_in", "FragmentDefs/WoodChopping_logsToBasket", "FragmentDefs/WoodChopping_logsToBasketIn", "FragmentDefs/WoodChopping_logsToBasketLoop", "FragmentDefs/WoodChopping_logsToBasketOut", "FragmentDefs/WoodChopping_loop", "FragmentDefs/WoodChopping_out", "FragmentDefs/WoundedAulitzSleep", "FragmentDefs/WoundedLying", "FragmentDefs/WoundedLying_1", "FragmentDefs/WoundedLying_2", "FragmentDefs/WoundedLying_3", "FragmentDefs/WoundedLying_4", "FragmentDefs/WoundedLying_5", "FragmentDefs/WoundedLying_Carryable", "FragmentDefs/Wounded_VAR", "FragmentDefs/WritingLetter", "FragmentDefs/testFragmentID", "FragmentDefs/testLookat", "FragmentDefs/trailer_peacherAndPeople", "FragmentDefs/trailer_pearcherAndPeopleIdleVar", "FragmentDefsImports/FragmentDefsImport", "ScopeContextDefs/Char3P", "ScopeContextDefs/DialogCameras", "ScopeContextDefs/SecondaryWeapon", "ScopeContextDefs/SlaveChar", "ScopeContextDefs/SlaveObject", "ScopeContextDefs/Weapon", "ScopeDefs/AimPose", "ScopeDefs/Aiming", "ScopeDefs/AlignOffset", "ScopeDefs/Alignment", "ScopeDefs/CombatCamera", "ScopeDefs/DialogCameras", "ScopeDefs/FacialExpression", "ScopeDefs/FullBody", "ScopeDefs/GameLogic", "ScopeDefs/Head", "ScopeDefs/HoldItem", "ScopeDefs/HoldItemLeft", "ScopeDefs/HoldItemRight", "ScopeDefs/LipSync", "ScopeDefs/LookPose", "ScopeDefs/Looking", "ScopeDefs/SlaveChar", "ScopeDefs/SlaveObject", "ScopeDefs/TorsoDetail", "ScopeDefs/UpperBody", "ScopeDefs/Weapon"], children_open: false, rows_open: true },
    GameXmlShape { root: "Cover", children: &["DynamicSurfaceEntities"], rows: &["DynamicSurfaceEntities/EntityClass"], children_open: false, rows_open: false },
    GameXmlShape { root: "CreekLibrary", children: &["CreekTemplate"], rows: &["CreekTemplate/Segments"], children_open: false, rows_open: false },
    GameXmlShape { root: "Definition", children: &["Array", "Property"], rows: &["Array/Array", "Array/Property"], children_open: false, rows_open: false },
    GameXmlShape { root: "Definitions", children: &["Nodes", "Types"], rows: &["Nodes/Definition", "Types/Type"], children_open: false, rows_open: false },
    GameXmlShape { root: "DialogFlownodeBuffers", children: &["Buffer"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "DiceAiConfig", children: &["DontThrowFunction", "ThrowAgainFunction", "ThrowMaybeFunction", "ThrowStrongFunction"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "EntityPoolDefinitions", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "EntityPrototypeLibrary", children: &["EntityPrototype"], rows: &["EntityPrototype/ObjectVars", "EntityPrototype/Properties"], children_open: false, rows_open: false },
    GameXmlShape { root: "EntityScheduler", children: &["Class", "Default"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "EntitySerialization", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "FTGeneratorConfig", children: &["Combat"], rows: &["Combat/Shield", "Combat/Weapons"], children_open: false, rows_open: false },
    GameXmlShape { root: "FXLib", children: &["Effect"], rows: &["Effect/Audio", "Effect/FlowGraph", "Effect/RandEffect", "Effect/Sound"], children_open: false, rows_open: false },
    GameXmlShape { root: "Factions", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "FeatureTester", children: &["Settings", "Tests"], rows: &["Settings/AlwaysFailWhenHit", "Settings/ListEntitiesWhenFail", "Tests/FeatureTest"], children_open: false, rows_open: false },
    GameXmlShape { root: "FlowGraph", children: &["Edges", "Nodes"], rows: &["Edges/Edge", "Nodes/Condition", "Nodes/Delay", "Nodes/Join", "Nodes/Log", "Nodes/Pulse", "Nodes/Start", "Nodes/TestScripted"], children_open: false, rows_open: false },
    GameXmlShape { root: "FormationDefinitions", children: &["Formation"], rows: &["Formation/Spot"], children_open: false, rows_open: false },
    GameXmlShape { root: "FragmentDefs", children: &["Test_AAS", "Test_AnimEvents", "Test_SitDown", "Test_StandUp"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "GameCodeCoverage", children: &["Checkpoints", "ListDefinitions"], rows: &["Checkpoints/ActorStance_LocalActorStartCrouch", "Checkpoints/ActorStance_LocalActorStartStand", "Checkpoints/ActorStance_LocalActorStartSwim", "Checkpoints/ActorStance_LocalActorStopCrouch", "Checkpoints/ActorStance_LocalActorStopStand", "Checkpoints/ActorStance_LocalActorStopSwim", "Checkpoints/ActorStance_OtherActorStartCrouch", "Checkpoints/ActorStance_OtherActorStartStand", "Checkpoints/ActorStance_OtherActorStartSwim", "Checkpoints/ActorStance_OtherActorStopCrouch", "Checkpoints/ActorStance_OtherActorStopStand", "Checkpoints/ActorStance_OtherActorStopSwim", "Checkpoints/Actor_PhysicalizeLocalPlayer", "Checkpoints/Actor_PhysicalizeNPC", "Checkpoints/Actor_PhysicalizeOtherPlayer", "Checkpoints/Actor_PhysicalizePlayerWhileNoClient", "Checkpoints/Audio_ScriptPlayEntitySignal", "Checkpoints/Audio_ScriptStopEntitySignal", "Checkpoints/C4_ClientSendDetonateRequest", "Checkpoints/C4_ReceiveDetonateInput", "Checkpoints/C4_ReceiveNetDetonateInput", "Checkpoints/Camera_DoShake", "Checkpoints/CaptureObjective_RemoveIcon", "Checkpoints/CaptureObjective_SetNewIcon", "Checkpoints/CaptureObjective_SiteCapturedByEnemyTeam", "Checkpoints/CaptureObjective_SiteCapturedByFriendlyTeam", "Checkpoints/CaptureObjective_SiteStartCapturingByEnemyTeam", "Checkpoints/CaptureObjective_SiteStartCapturingByFriendlyTeam", "Checkpoints/CarryHelper_LocalPlayerEnterArea", "Checkpoints/CarryHelper_LocallyPickupableEntityIsNowSet", "Checkpoints/CarryHelper_NonLocalPlayerEnterArea", "Checkpoints/CombiCaptureObj_CaptureProgressUpdated", "Checkpoints/CombiCaptureObj_ClSiteCaptureStarted", "Checkpoints/CombiCaptureObj_SetNewIcon", "Checkpoints/CombiCaptureObj_SiteAreaEntered", "Checkpoints/CombiCaptureObj_SiteAreaLeft", "Checkpoints/CombiCaptureObj_SiteStartCapturingByEnemyTeam", "Checkpoints/CombiCaptureObj_SiteStartCapturingByFriendlyTeam", "Checkpoints/CombiCaptureObj_SvAttackersWonRound", "Checkpoints/CombiCaptureObj_SvDefendersWonRound_KilledAll", "Checkpoints/CombiCaptureObj_SvSiteBeingCaptured", "Checkpoints/CombiCaptureObj_SvSiteInsideStateChanged", "Checkpoints/DetonateFireMode_CannotFire", "Checkpoints/DetonateFireMode_CannotFire_TimerNotReachedZero", "Checkpoints/DetonateFireMode_ProjectileFailedToDetonate", "Checkpoints/DetonateFireMode_ProjectileHasBeenDetonated", "Checkpoints/DetonateFireMode_StartFireOK", "Checkpoints/DetonateFireMode_TimerHasReachedZero", "Checkpoints/EquipmentLoadout_DoRandomGenerated", "Checkpoints/EquipmentLoadout_DoRandomPackage", "Checkpoints/EquipmentLoadout_DoRandomPackageSpread", "Checkpoints/EquipmentLoadout_ServerOverrideLoadout", "Checkpoints/FlashBang_Explode_BlindLocalPlayer", "Checkpoints/FlashBang_Explode_NearbyButBlockedByGeometry", "Checkpoints/FrontEnd_MPHubToldMainMenuHasOpened", "Checkpoints/FrontEnd_MenuButtonCallbackClear", "Checkpoints/FrontEnd_OnLoadingComplete", "Checkpoints/FrontEnd_OnLoadingStart", "Checkpoints/FrontEnd_ReadFromFile", "Checkpoints/FrontEnd_ReturnToMain", "Checkpoints/FrontEnd_ScreenForward", "Checkpoints/GameLobby_CreateSession", "Checkpoints/GameLobby_JoinServer", "Checkpoints/GameLobby_ShowJoinableGame", "Checkpoints/GameLobby_StartGame", "Checkpoints/GameLobby_StartSearchingForServers", "Checkpoints/GameLobby_UpdateComplete", "Checkpoints/GameRulesStandardState_EnterInGame", "Checkpoints/GameRules_ClModifyScore", "Checkpoints/GameRules_ClRenameEntity", "Checkpoints/GameRules_ClientConnect_NotReset", "Checkpoints/GameRules_ClientConnect_Reset", "Checkpoints/GameRules_ClientEnteredGame_NotReset", "Checkpoints/GameRules_ClientEnteredGame_Reset", "Checkpoints/GameRules_Destroyed", "Checkpoints/GameRules_GameOverDraw", "Checkpoints/GameRules_GameOverLose", "Checkpoints/GameRules_GameOverWin", "Checkpoints/GameRules_Init", "Checkpoints/GameRules_OnEndGame", "Checkpoints/GameRules_PostInit", "Checkpoints/GameRules_Release", "Checkpoints/GameRules_Restart", "Checkpoints/GameRules_SvGameStartCountdownAbort", "Checkpoints/GameRules_SvGameStartCountdownBegin", "Checkpoints/GameRules_SvModifyScore", "Checkpoints/HUD_CrosshairMovesOverEnemy", "Checkpoints/HUD_CrosshairMovesOverFriend", "Checkpoints/HUD_CrosshairMovesOverNone", "Checkpoints/HUD_DisplayScoreDecrease", "Checkpoints/HUD_DisplayScoreIncrease", "Checkpoints/HitRecoil_CameraShake", "Checkpoints/HoldObjective_AddEntity", "Checkpoints/HoldObjective_BothTeamsNowInProximity", "Checkpoints/HoldObjective_CleanUpActiveCaptureEntity", "Checkpoints/HoldObjective_LocalPlayerEnterArea", "Checkpoints/HoldObjective_LocalPlayerLeaveArea", "Checkpoints/HoldObjective_NeitherTeamNowInProximity", "Checkpoints/HoldObjective_PlayerWithinRangeKilled", "Checkpoints/HoldObjective_TeamCellNowInProximity", "Checkpoints/HoldObjective_TeamMarinesNowInProximity", "Checkpoints/HostMigration_OnDemoteToClient", "Checkpoints/HostMigration_OnFinalise", "Checkpoints/HostMigration_OnInitiate", "Checkpoints/HostMigration_OnPromoteToServer", "Checkpoints/HostMigration_OnReconnectClient", "Checkpoints/Item_DroppedAndHasNoOwner", "Checkpoints/Item_DroppedWhileCurrentItem", "Checkpoints/Item_DroppedWhileNotCurrentItem", "Checkpoints/Item_PickUpAndSelect_NoSound", "Checkpoints/Item_PickUpAndSelect_PlaySound", "Checkpoints/Item_PickUpAndStore_NoSound", "Checkpoints/Item_PickUpAndStore_PlaySound", "Checkpoints/Item_Remove", "Checkpoints/KVolt_ChainReaction", "Checkpoints/KVolt_DamageEnemy", "Checkpoints/KVolt_HitActor", "Checkpoints/KVolt_LoadStuckParticle", "Checkpoints/KVolt_SpawnDestroyParticle", "Checkpoints/KVolt_StickToEntity", "Checkpoints/KVolt_StickToWorld", "Checkpoints/KillObjective_EntityKilled", "Checkpoints/KillObjective_SetNewIcon", "Checkpoints/KingOfTheHillObjective_RemoveIcon", "Checkpoints/KingOfTheHillObjective_SetNewIcon", "Checkpoints/KingOfTheHillObjective_SiteCapturedByEnemyTeam", "Checkpoints/KingOfTheHillObjective_SiteCapturedByFriendlyTeam", "Checkpoints/KingOfTheHillObjective_SiteLostByEnemyTeam", "Checkpoints/KingOfTheHillObjective_SiteLostByFriendlyTeam", "Checkpoints/KingOfTheHillObjective_TeamCellScored", "Checkpoints/KingOfTheHillObjective_TeamMarinesScored", "Checkpoints/MPSpawningWithLives_ListenedEntityKilled", "Checkpoints/MPSpawningWithLives_SvListenedEntityKilled_KillsSumIncreased", "Checkpoints/MPSpawningWithLives_SvListenedEntityKilled_SurvivorChangeNotified", "Checkpoints/MPSpawningWithLives_SvListenedEntityRevived", "Checkpoints/MPSpawningWithLives_SvListenedEntityRevived_SurvivorChangeNotified", "Checkpoints/MPSpawningWithLives_SvPerformReviveAllowed", "Checkpoints/MPSpawningWithLives_SvPerformReviveDenied_NoLives", "Checkpoints/MPSpawningWithLives_SvPerformReviveDenied_OthersDiedAlready", "Checkpoints/MPSpawningWithLives_SvPerformReviveDenied_SuddenDeath", "Checkpoints/MPSpawningWithLives_SvPlayerJoined_SurvivorChangeNotified", "Checkpoints/MPSpawningWithLives_SvPlayerLeft_SurvivorChangeNotified", "Checkpoints/MPSpawningWithLives_SvReviveAllPlayers_SurvivorChangeNotified", "Checkpoints/MPSpawningWithLives_SvUpdateEnteredSuddenDeath_SurvivorChangeNotified", "Checkpoints/Melee_HitSomethingWithRayCast", "Checkpoints/Melee_LocalActorMelee", "Checkpoints/Melee_NonLocalActorMelee", "Checkpoints/Melee_PerformLocal", "Checkpoints/Melee_PerformRemote", "Checkpoints/Melee_PressedButMeleeNotAllowed", "Checkpoints/Melee_SuccessfullyHitAutoTarget", "Checkpoints/Melee_SwingAndAMiss", "Checkpoints/Net_ChannelDestroyed", "Checkpoints/Net_ConnectFailed", "Checkpoints/Net_GetServerIp", "Checkpoints/Net_GetServerName", "Checkpoints/Perk_ConcentratedFire_ScaledFireSpeed", "Checkpoints/Perk_Deflection_AudioAndVisuals", "Checkpoints/Perk_Deflection_ScaledDamage", "Checkpoints/Perk_EagleVision_Highlight", "Checkpoints/Perk_FragResistant_AudioAndVisuals", "Checkpoints/Perk_FragResistant_ScaledDamage", "Checkpoints/Perk_MaximumSuit_Enter", "Checkpoints/Perk_MaximumSuit_Exit", "Checkpoints/Perk_Phantom_Enter", "Checkpoints/Perk_Phantom_Exit", "Checkpoints/Perk_ProximityAlarm_DetectedNearbyPlayer", "Checkpoints/Perk_SilentFeet_AdjustFootstep", "Checkpoints/Perk_SilentFeet_AdjustJump", "Checkpoints/Perk_Stamp_DoDamage", "Checkpoints/Perk_Stamp_HitGround", "Checkpoints/Perk_Stamp_Triggered", "Checkpoints/Perk_ThreatTrails_RenderBulletTrail", "Checkpoints/Perk_ThreatTrails_RenderGrenadeTrail", "Checkpoints/Perk_Tracker_PlacedTrackerParticle", "Checkpoints/Perk_VisorProtector_ScaleFlashbangEffect", "Checkpoints/PlayerMovement_IgnoreCrouchAction", "Checkpoints/PlayerMovement_LocalPlayerLanded", "Checkpoints/PlayerMovement_LocalPlayerNormalJump", "Checkpoints/PlayerMovement_LocalPlayerStartCrouch", "Checkpoints/PlayerMovement_LocalPlayerStopCrouch", "Checkpoints/PlayerMovement_NonLocalPlayerLanded", "Checkpoints/PlayerMovement_NonLocalPlayerNormalJump", "Checkpoints/PlayerMovement_NonLocalPlayerStartCrouch", "Checkpoints/PlayerMovement_NonLocalPlayerStopCrouch", "Checkpoints/PlayerMovement_PressJumpInputIgnored", "Checkpoints/PlayerMovement_PressJumpWhileCrouchedToStandUp", "Checkpoints/PlayerMovement_PressJumpWhileNotAllowedToJump", "Checkpoints/PlayerMovement_SprintRequestIgnored", "Checkpoints/PlayerMovement_SprintRequestOff", "Checkpoints/PlayerMovement_SprintRequestOn", "Checkpoints/PlayerMovement_ToggleCrouchActionOff", "Checkpoints/PlayerMovement_ToggleCrouchActionOn", "Checkpoints/PlayerProfile_SignIn", "Checkpoints/PlayerProfile_Verify", "Checkpoints/PlayerProgression_GameOver", "Checkpoints/PlayerProgression_MatchBonusDraw", "Checkpoints/PlayerProgression_MatchBonusLose", "Checkpoints/PlayerProgression_MatchBonusWin", "Checkpoints/PlayerState_CannotSpawnBecauseIsAlive", "Checkpoints/PlayerState_CreateInputClassDuringUpdate", "Checkpoints/PlayerState_FlyMode_FlyCollisionsOff", "Checkpoints/PlayerState_FlyMode_FlyCollisionsOn", "Checkpoints/PlayerState_FlyMode_Off", "Checkpoints/PlayerState_FullSerializeRead", "Checkpoints/PlayerState_FullSerializeWrite", "Checkpoints/PlayerState_Init", "Checkpoints/PlayerState_LocalPlayerBeingDestroyed", "Checkpoints/PlayerState_LocalPlayerCloneOnDeath", "Checkpoints/PlayerState_LocalPlayerDied", "Checkpoints/PlayerState_LocalPlayerHealthReduced", "Checkpoints/PlayerState_LocalPlayerNowTargettingNobody", "Checkpoints/PlayerState_LocalPlayerNowTargettingSomebody", "Checkpoints/PlayerState_LocalPlayerSpawn", "Checkpoints/PlayerState_NetSerializeReadNewPosition_DoSnap", "Checkpoints/PlayerState_NonLocalPlayerBeingDestroyed", "Checkpoints/PlayerState_NonLocalPlayerCloneOnDeath", "Checkpoints/PlayerState_NonLocalPlayerDied", "Checkpoints/PlayerState_NonLocalPlayerSpawn", "Checkpoints/PlayerState_OtherPlayerHealthReduced", "Checkpoints/PlayerState_PostInit", "Checkpoints/PlayerState_RemotePlayerNowTargettingNobody", "Checkpoints/PlayerState_RemotePlayerNowTargettingSomebody", "Checkpoints/PlayerState_SetInputCallbacks", "Checkpoints/PlayerState_SvDoNotReviveTooSoonAfterDeath", "Checkpoints/PlayerState_SvPerformRevive", "Checkpoints/PlayerWeapon_IronSightOff", "Checkpoints/PlayerWeapon_IronSightOn", "Checkpoints/PlayerWeapon_IronSightStartZoomIn", "Checkpoints/PlayerWeapon_IronSightStartZoomOut", "Checkpoints/PlayerWeapon_SniperScopeOff", "Checkpoints/PlayerWeapon_SniperScopeOn", "Checkpoints/Projectile_BulletDestroyed", "Checkpoints/Projectile_BulletLaunched", "Checkpoints/Projectile_Explode", "Checkpoints/Projectile_FlashbangExplode", "Checkpoints/Projectile_GrenadeDestroyed", "Checkpoints/Projectile_GrenadeLaunched", "Checkpoints/Shotgun_Fired", "Checkpoints/Shotgun_NetShoot", "Checkpoints/Shotgun_ReloadShell", "Checkpoints/Shotgun_TryShoot", "Checkpoints/Shotgun_TryShootWhileCannotBeFired", "Checkpoints/Shotgun_TryShootWhileOutOfAmmo", "Checkpoints/Shotgun_TryShootWhileReloading", "Checkpoints/Single_ApplySpreadQuadrant", "Checkpoints/Single_ApplySpreadRandom", "Checkpoints/Single_EmitTracer", "Checkpoints/Single_EndReload", "Checkpoints/Single_NetShoot", "Checkpoints/Single_Shoot", "Checkpoints/Single_StartFire", "Checkpoints/Single_StartReload", "Checkpoints/Single_StopFire", "Checkpoints/SubservientGunTurret_SerializeCurrentController", "Checkpoints/SubservientGunTurret_StopControllingBecauseDiedOrLeftGame", "Checkpoints/SubservientGunTurret_StopControllingBecauseGotTooFarAway", "Checkpoints/SubservientGunTurret_Use", "Checkpoints/SurvivorOneVictoryConditions_SvDrawScoreEvent", "Checkpoints/SurvivorOneVictoryConditions_SvSurvivorOneEndGame", "Checkpoints/SurvivorOneVictoryConditions_SvSurvivorOneScoreEvent", "Checkpoints/SurvivorOneVictoryConditions_SvTimeLimitReached", "Checkpoints/Throw_AutomaticThrow", "Checkpoints/Throw_NetShoot", "Checkpoints/Throw_NetStart", "Checkpoints/Throw_NetStop", "Checkpoints/Throw_Prime", "Checkpoints/Throw_Shoot", "Checkpoints/Throw_Start", "Checkpoints/Throw_Stop", "Checkpoints/Throw_SwitchBack", "Checkpoints/VictoryConditionsPlayer_SvEndSuddenDeath", "Checkpoints/VictoryConditionsPlayer_SvStartSuddenDeath", "Checkpoints/VictoryConditionsPlayer_SvSuddenDeathTimeExpired", "Checkpoints/VictoryConditionsTeam_SvScoreLimitReached", "Checkpoints/VictoryConditionsTeam_SvTimeLimitExpired", "Checkpoints/WeaponSystem_OnLoadingComplete", "Checkpoints/WeaponSystem_OnLoadingStart", "ListDefinitions/List"], children_open: false, rows_open: true },
    GameXmlShape { root: "GlobalEnums", children: &["ActionType", "BirdsTakeoffPreset", "BirdsTakeoffType", "CheeringSpot_Leaning_Variant", "CheeringSpot_Standing_Variant", "ChestContextLabel", "ClothingConfig", "DeadBody_Horse_Variant", "DeadBody_Human_Hanged_Variant", "DeadBody_Human_Interactable_Variant", "DeadBody_Human_Variant", "DeadBody_WolfDog_Variant", "DefaultBehavior", "DialogueCameraOverrideType", "FireplaceCauldronType", "GIMode", "Hand", "HostageSituation_Variant", "HubType", "LeaningRail_Variant", "LightAnimType", "LockInside", "LockOutside", "LockTypes", "LyingHarmedPose", "LyingHarmed_Healing_Variant", "LyingHarmed_Wounded_Variant", "MovementSpeed", "Party_Duo_Sitting_Variant", "Party_Duo_Standing_Variant", "Party_Lying_Variant", "Party_Sitting_Variant", "Party_Standing_Variant", "SpecialSittingActivity_Variant", "StashPhaseChangeEvent", "WaitingSpot_Variant", "action_maps", "input_actions"], rows: &["ActionType/entry", "BirdsTakeoffPreset/entry", "BirdsTakeoffType/entry", "CheeringSpot_Leaning_Variant/entry", "CheeringSpot_Standing_Variant/entry", "ChestContextLabel/entry", "ClothingConfig/entry", "DeadBody_Horse_Variant/entry", "DeadBody_Human_Hanged_Variant/entry", "DeadBody_Human_Interactable_Variant/entry", "DeadBody_Human_Variant/entry", "DeadBody_WolfDog_Variant/entry", "DefaultBehavior/entry", "DialogueCameraOverrideType/entry", "FireplaceCauldronType/entry", "GIMode/entry", "Hand/entry", "HostageSituation_Variant/entry", "HubType/entry", "LeaningRail_Variant/entry", "LightAnimType/entry", "LockInside/entry", "LockOutside/entry", "LockTypes/entry", "LyingHarmedPose/entry", "LyingHarmed_Healing_Variant/entry", "LyingHarmed_Wounded_Variant/entry", "MovementSpeed/entry", "Party_Duo_Sitting_Variant/entry", "Party_Duo_Standing_Variant/entry", "Party_Lying_Variant/entry", "Party_Sitting_Variant/entry", "Party_Standing_Variant/entry", "SpecialSittingActivity_Variant/entry", "StashPhaseChangeEvent/entry", "WaitingSpot_Variant/entry", "action_maps/entry", "input_actions/entry"], children_open: true, rows_open: true },
    GameXmlShape { root: "Graph", children: &["Edges", "GraphTokens", "ModuleInputsOutputs", "Nodes"], rows: &["Edges/Edge", "ModuleInputsOutputs/Port", "Nodes/Node"], children_open: false, rows_open: false },
    GameXmlShape { root: "GroupCombinationInfoFile", children: &["Combination"], rows: &["Combination/apolena_inhabitedcampsenviro", "Combination/artefakt_tombburied", "Combination/dlc2_vlasskatransmise_openclockwork", "Combination/finale_finalphase", "Combination/finale_samuelpreparedforburial_correct", "Combination/finale_samuelpreparedforburial_gallows", "Combination/finale_samuelpreparedforburial_incorrect", "Combination/klaster_enviro_levelstart", "Combination/klaster_enviro_nakazaalbiksmessyroom", "Combination/klaster_enviro_nakazaclosedcryptwall", "Combination/klaster_enviro_nakazaopeneddoortocrypt", "Combination/klaster_enviro_nakazastart", "Combination/klaster_enviro_nalezenidelnicistart", "Combination/klaster_enviro_puvodnemocideadbodyonwagon", "Combination/konskezavody_archery_segment1", "Combination/konskezavody_archery_segment2", "Combination/konskezavody_archery_segment3", "Combination/konskezavody_archery_segment4", "Combination/konskezavody_archery_segment5", "Combination/konskezavody_archery_segment6", "Combination/konskezavody_archery_segment7", "Combination/konskezavody_archery_segment8", "Combination/kralovskestribro_battleexclusionareas", "Combination/kralovskestribro_battlephase", "Combination/kutnahora_synagoguedefault", "Combination/legacyoftheforge_house_arcade_door_ugly", "Combination/legacyoftheforge_room_doors_basic", "Combination/legacyoftheforge_yard_cellar_rubble", "Combination/nebakovfortress_gateclosedbarricade", "Combination/nebakovfortress_gatecloseddamaged", "Combination/nebakovfortress_gateopenedbroken", "Combination/nebakovfortress_navmesh_default", "Combination/nebakovobrana_navmesh_after", "Combination/nebakovobrana_navmesh_battle", "Combination/nebakovobrana_navmesh_podvecer", "Combination/nebakovobrana_navpaths", "Combination/pogrom_barexclusionarea", "Combination/pogrom_dicezidovska3", "Combination/pogrom_gatesbarricaded", "Combination/pogrom_gatesopen", "Combination/pogrom_synagoguegates", "Combination/pogrom_zidovska7_backdoorclosed", "Combination/pogrom_zidovska7_backdooropenable", "Combination/prepadenivlasskehodvora_council_over", "Combination/prepadenivlasskehodvora_council_progress", "Combination/setkanivratbori1_kuttenberg_normal_town_hall", "Combination/sigismundcamp_state2_ammodooropen_cannonpresent", "Combination/socky_coachman", "Combination/socky_npc_barrier", "Combination/suchdol_paths_armycampdefeated", "Combination/suchdol_paths_armycampdefeatedoraftershared", "Combination/suchdol_paths_armycampnonbeforeshared", "Combination/suchdol_paths_armycampnonpresentshared", "Combination/suchdol_paths_armycamppresentordefeatedshared", "Combination/suchdol_paths_nonstealthmisezajindru", "Combination/troskovicetavern_smallgateclosed", "Combination/troskovicetavern_smallgateopen", "Combination/trosky_fullyopened", "Combination/trosky_gates_closed", "Combination/trosky_noarmycamp", "Combination/trosky_panna_closed", "Combination/trosky_panna_default", "Combination/trosky_panna_duringvezninatroskach", "Combination/trosky_paths_inside_inner", "Combination/trosky_paths_inside_outer", "Combination/ttkc_pillory_default", "Combination/ttkc_pillory_socky", "Combination/ttkc_tailorhouseforbohuta", "Combination/ttkc_tailorhouseopenworld", "Combination/uchazec_doorsclosed", "Combination/uchazec_doorsopen", "Combination/uchazec_entranceblock", "Combination/uchazec_innerdoorsclosed", "Combination/uchazec_innerdoorsopened", "Combination/utoknanebakov_valley_afterbattle", "Combination/utoknanebakov_valley_default", "Combination/utoknanebakov_valley_sharednonbattle", "Combination/vlasskydvor_eastgate_inner_closed", "Combination/vlasskydvor_eastgate_inner_opened", "Combination/vlasskydvor_eastgate_outer_closed", "Combination/vlasskydvor_eastgate_outer_opened", "Combination/vlasskydvor_eastgate_wallladder_interactable", "Combination/vlasskydvor_eastgate_wallladder_noninteractable", "Combination/zachrana_bandages_bloody", "Combination/zachrana_chair_cutscene", "Combination/zachrana_chair_default", "Combination/zbranepanasemina_tabor", "Combination/zikmunduvtabor_hqbarrier", "Combination/zikmunduvtabor_hqbarrier_opened"], children_open: false, rows_open: true },
    GameXmlShape { root: "HLod", children: &["HLod"], rows: &["HLod/HLod"], children_open: false, rows_open: false },
    GameXmlShape { root: "Head", children: &["Poses"], rows: &["Poses/Pose"], children_open: false, rows_open: false },
    GameXmlShape { root: "History", children: &["Item"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Layers", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "LensFlareLibrary", children: &["FlareItem"], rows: &["FlareItem/FlareItem", "FlareItem/Params"], children_open: false, rows_open: false },
    GameXmlShape { root: "LensFlareList", children: &["LensFlare"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "LevelDataAction", children: &["Missions"], rows: &["Missions/Mission"], children_open: false, rows_open: false },
    GameXmlShape { root: "LevelInfo", children: &["ExportInfo", "Missions", "TerrainInfo"], rows: &["Missions/Mission"], children_open: false, rows_open: false },
    GameXmlShape { root: "LinkTagDefinitions", children: &["LinkTag"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Links", children: &["Link"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "MacroTextureLayers", children: &["Layers"], rows: &["Layers/Layer"], children_open: false, rows_open: false },
    GameXmlShape { root: "MannequinPreview", children: &["History", "auxiliaryFragments", "contexts", "controllerDef"], rows: &["contexts/contextData"], children_open: false, rows_open: false },
    GameXmlShape { root: "MasterMaterialsObjectFile", children: &["MaterialObjects"], rows: &["MaterialObjects/MaterialObject"], children_open: false, rows_open: false },
    GameXmlShape { root: "MasterVegetationObjectFile", children: &["GlobalSettings", "VegetationObjects"], rows: &["VegetationObjects/VegetationObject"], children_open: false, rows_open: false },
    GameXmlShape { root: "MaterialFallbackTable", children: &["TerrainMaterials"], rows: &["TerrainMaterials/TerrainMaterial"], children_open: false, rows_open: false },
    GameXmlShape { root: "MessageTypes", children: &["MessageType"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Mission", children: &["Environment", "MiniMap", "TimeOfDay"], rows: &["Environment/CloudShadows", "Environment/DynTexSource", "Environment/EnvState", "Environment/Fog", "Environment/HierarchicalLods", "Environment/Lighting", "Environment/Moon", "Environment/Ocean", "Environment/OceanAnimation", "Environment/ParticleLighting", "Environment/SkyBox", "Environment/Terrain", "Environment/Total_Illumination_v2", "Environment/VolFogShadows", "Environment/VolumetricCloud", "TimeOfDay/Profile", "TimeOfDay/Variable"], children_open: false, rows_open: true },
    GameXmlShape { root: "Mode", children: &["DamageHandling", "Spawning", "StatsRecording"], rows: &["DamageHandling/MercyTimeFilters"], children_open: false, rows_open: false },
    GameXmlShape { root: "MovementTransitions", children: &["General", "Transitions"], rows: &["Transitions/DirectionChange", "Transitions/Start", "Transitions/Stop"], children_open: false, rows_open: false },
    GameXmlShape { root: "MovieData", children: &["Mission"], rows: &["Mission/SequenceData"], children_open: false, rows_open: false },
    GameXmlShape { root: "Navigation", children: &["AgentTypes"], rows: &["AgentTypes/AgentType"], children_open: false, rows_open: false },
    GameXmlShape { root: "Objects", children: &["Entity", "Object"], rows: &["Entity/Area", "Entity/BBoxProxy", "Entity/CameraProxy", "Entity/ClipVolume", "Entity/EntityLinks", "Entity/FlowGraph", "Entity/Properties", "Entity/Rope", "Entity/Sequence"], children_open: false, rows_open: false },
    GameXmlShape { root: "OnlineAttributes", children: &["Attr"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Palette", children: &["Color"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Params", children: &["AnimationList", "BBoxIncludeList", "BoneIDList", "FeetLock_Definition", "IK_Definition", "Lod", "LookIK_Definition", "Settings"], rows: &["AnimationList/Animation", "AnimationList/Comment", "BBoxIncludeList/Joint", "BoneIDList/BoneID", "FeetLock_Definition/LBIKHandle", "FeetLock_Definition/LIKHandle", "FeetLock_Definition/RBIKHandle", "FeetLock_Definition/RIKHandle", "IK_Definition/AimIK_Definition", "IK_Definition/Animation_Driven_IK_Targets", "IK_Definition/FeetLock_Definition", "IK_Definition/IKTarget_CharacterSetup", "IK_Definition/LimbIK_Definition", "IK_Definition/LookIK_Definition", "IK_Definition/Settings", "Lod/JointList", "LookIK_Definition/DefaultLookPose", "LookIK_Definition/DirectionalBlends", "LookIK_Definition/FOV", "LookIK_Definition/LEyeAttachment", "LookIK_Definition/PositionList", "LookIK_Definition/REyeAttachment", "LookIK_Definition/RotationList", "Settings/GroundAlignBack", "Settings/GroundAlignFront", "Settings/GroundAlignIKBack", "Settings/GroundAlignIKFront", "Settings/Pelvis"], children_open: false, rows_open: true },
    GameXmlShape { root: "ParticleLibrary", children: &["Particles"], rows: &["Particles/Childs", "Particles/Params"], children_open: false, rows_open: false },
    GameXmlShape { root: "Preload", children: &["Common", "Levels", "NoLevel"], rows: &["Common/Preload", "Levels/Common"], children_open: false, rows_open: false },
    GameXmlShape { root: "Profile", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "ReplayConfig", children: &["Behaviors", "SkipNodeStatus"], rows: &["SkipNodeStatus/Node"], children_open: false, rows_open: false },
    GameXmlShape { root: "ReservedEntityIDsFromLayers", children: &["ReservedEntityID"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "RichPresence", children: &["Element"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Root", children: &["AI", "ConceptManager", "GameProfileManager", "LedgeManager", "RPGLocationManager", "SoulList"], rows: &["AI/LevelPath", "AI/SmartAreaManager", "ConceptManager/ConceptModules", "ConceptManager/ConceptPaths", "ConceptManager/IncludeModGraphs", "GameProfileManager/GameProfileGroups", "GameProfileManager/GameProfiles", "LedgeManager/Ledges", "LedgeManager/Markers", "RPGLocationManager/MarkIdMap", "RPGLocationManager/SmartAreas", "SoulList/Souls"], children_open: false, rows_open: false },
    GameXmlShape { root: "Scheduler", children: &["Group"], rows: &["Group/Pulse"], children_open: false, rows_open: false },
    GameXmlShape { root: "Script", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "SimpleScript", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "SkeletonList", children: &["Skeleton"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "SmartObjectAnimationCollections", children: &["Collection"], rows: &["Collection/SmartObjectHelperSetAnimationCollection"], children_open: false, rows_open: false },
    GameXmlShape { root: "SmartObjectsLibrary", children: &["Class", "Helper", "State"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "SoulPoolDefinitions", children: &["pools"], rows: &["pools/pool"], children_open: false, rows_open: false },
    GameXmlShape { root: "SplineDistrLibrary", children: &["SplineDistr"], rows: &["SplineDistr/Objects"], children_open: false, rows_open: false },
    GameXmlShape { root: "StaticLinksInfo", children: &["StreamableTargets", "WaitingLinks"], rows: &["StreamableTargets/StreamableTarget", "WaitingLinks/WaitingLink"], children_open: false, rows_open: false },
    GameXmlShape { root: "StatsConfig", children: &["category", "group"], rows: &["category/value", "group/stat"], children_open: false, rows_open: false },
    GameXmlShape { root: "Substitutions", children: &["Node"], rows: &["Node/InputPort", "Node/OutputPort"], children_open: false, rows_open: false },
    GameXmlShape { root: "SurfaceTypes", children: &["SurfaceType"], rows: &["SurfaceType/AI", "SurfaceType/Barrier", "SurfaceType/Physics"], children_open: false, rows_open: false },
    GameXmlShape { root: "TCPServices", children: &["TCPService"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "TagDefinition", children: &["Imports", "Tags"], rows: &["Imports/Import", "Tags/Group", "Tags/Tag"], children_open: false, rows_open: false },
    GameXmlShape { root: "Templates", children: &["Template"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "Trees", children: &["MaxHeight", "Tree"], rows: &["Tree/AABB", "Tree/Height", "Tree/Position"], children_open: false, rows_open: false },
    GameXmlShape { root: "TypeCategory", children: &["Childs", "IsExpanded", "ItemName"], rows: &["Childs/TypeItem"], children_open: false, rows_open: false },
    GameXmlShape { root: "UIElements", children: &["UIElement"], rows: &["UIElement/GFx", "UIElement/MovieClips", "UIElement/arrays", "UIElement/events", "UIElement/functions", "UIElement/variables"], children_open: false, rows_open: false },
    GameXmlShape { root: "Workbook", children: &["DocumentProperties", "ExcelWorkbook", "OfficeDocumentSettings", "Styles", "Worksheet"], rows: &["DocumentProperties/Author", "DocumentProperties/Company", "DocumentProperties/Created", "DocumentProperties/LastAuthor", "DocumentProperties/LastPrinted", "DocumentProperties/LastSaved", "DocumentProperties/Version", "ExcelWorkbook/WindowHeight", "ExcelWorkbook/WindowTopX", "ExcelWorkbook/WindowWidth", "OfficeDocumentSettings/AllowPNG"], children_open: false, rows_open: true },
    GameXmlShape { root: "action_help", children: &["action_help_set"], rows: &["action_help_set/hint"], children_open: false, rows_open: false },
    GameXmlShape { root: "ammo", children: &["flags", "geometry", "grenade", "params", "physics", "skip", "trail", "whiz"], rows: &["flags/param", "geometry/firstperson", "params/param", "physics/param", "skip/param", "trail/param", "whiz/param"], children_open: false, rows_open: false },
    GameXmlShape { root: "anim_event_list", children: &["animation"], rows: &["animation/animation", "animation/event"], children_open: false, rows_open: false },
    GameXmlShape { root: "config", children: &["language"], rows: &["language/layout"], children_open: false, rows_open: false },
    GameXmlShape { root: "configs", children: &["config"], rows: &["config/map"], children_open: false, rows_open: false },
    GameXmlShape { root: "ctab", children: &["r"], rows: &["r/c", "r/l"], children_open: false, rows_open: false },
    GameXmlShape { root: "database", children: &["AIConceptSignalDatabase", "ActorStanceGroups", "AddressKeywords", "BlacksmithSongs", "BloodMasks", "CarryItemPileDatabase", "CatWaypointss", "CharacterComponents", "ClothingConfigs", "ClothingFeatures", "ClothingHidingGroups", "ClothingMaterials", "ClothingMorphs", "CombatAnimationSteps", "CombatCombos", "ContentFilterSubstitutions", "DecisionLabelDatabase", "DeltaMovementParamsDatabase", "DocumentRarities", "DogPointss", "DoorAnimSetDatabase", "EditorAreas", "Enums", "EventSets", "FactionTree", "FragmentIdleStateDatabase", "InventoryPresets", "ItemClasses", "ItemManipulationTypes", "LookAtOffsets", "MBTDocumentationDatabase", "MusicMatrixDatabase", "NPCStateActionDatabase", "NPCStateAnyElementPresetDatabase", "NPCStateStanceAnimDatabase", "NPCStateUnstanceDatabase", "NPCStateUnstanceTransitionDatabase", "PackageStrings", "PernementlyPhysicalized", "PhotomodeMenus", "PlatformActivities", "PostProcessPresets", "RandomEventOptionSets", "RandomEventOptions", "RandomEventTags", "RuntimePhysicalized", "SchedulerAliases", "Schedulers", "ScriptContextPresets", "ScriptContexts", "ShieldPaintingIngredients", "Signatures", "SkaldAtlRtpcs", "SkaldAtlTriggers", "SkirmishEventTypes", "SmartEntitys", "SmartObjectAnimationss", "TriggerEffects", "Types", "Uberlods", "Variants", "WeatherProfiles", "WorldStateToggles", "actor_action_fragment_id_mappings", "actor_action_standups", "actor_action_transition_to_combats", "actor_action_type_groups", "actor_action_types", "actor_anim_actions", "actor_sides", "actor_states", "ai_bodys", "ai_fragment_excludes", "ai_variable_forms", "ai_variable_syncs", "ammo_classs", "anim_fragment_do_not_interrupts", "anim_fragment_eventss", "anim_fragments", "body_layer_types", "body_layers", "body_material2subparts", "body_subparts", "brain2mailboxs", "brain2subbrains", "brain_variables", "brains", "combat_action_attacks", "combat_action_block_movements", "combat_action_blocks", "combat_action_dodges", "combat_action_failed_attacks", "combat_action_fragment_id_mappings", "combat_action_guard_movements", "combat_action_guard_sync_movements", "combat_action_hit_movements", "combat_action_hits", "combat_action_perfect_blocks", "combat_action_pose_modifiers", "combat_action_sync_attacks", "combat_action_sync_hits", "combat_action_sync_perfect_block_hits", "combat_action_sync_transitions", "combat_action_triggers", "combat_action_type_groups", "combat_action_type_mappings", "combat_action_types", "combat_action_variations", "combat_attack_configs", "combat_attack_hit_statisticss", "combat_attack_type_tags", "combat_attack_types", "combat_damage_type_mappings", "combat_death_action_type_mappings", "combat_fragment_metas", "combat_guard_stances", "combat_guard_types", "combat_hit_origins", "combat_hit_types", "combat_input_classs", "combat_native_guard_zones", "combat_riposte_chain_steps", "combat_riposte_chains", "combat_shout_types", "combat_sides", "combat_tags", "combat_weapon_combinations", "combat_weapon_group_to_classs", "combat_weapon_groups", "combat_zone_configs", "combat_zone_distances", "combat_zone_mappings", "combat_zone_tags", "combat_zones", "companion_types", "credit_layouts", "credit_peoples", "credit_role2language_excls", "credit_roles", "cvaroverrides", "dialogue_animations", "dialogue_attachments", "dialogue_camera_modes", "dialogue_functionss", "dialogue_hearings", "dialogue_sequence_type_rewards", "dlcs", "document_required_skills", "document_requirements", "document_reward_perks", "document_rewards", "dog_actions", "editor_object_bindings", "editor_objects", "faction_labels", "game_modes", "hit_reaction_types", "hit_reactions", "horse_irritations", "hunting_roles", "jumps", "ladders", "mailbox_action_types", "mailbox_filters", "mailbox_group2mailboxs", "mailbox_groups", "mailboxs", "metaroles", "nervousness_flags", "perk_codexs", "perk_companions", "pickings", "positioning_shapes", "positioning_vertexs", "prefab_phase_categorys", "prefab_phases", "renown_flags", "reputation_changes", "reputation_notifications", "response_volumes", "se_condition_types", "sequence2objective_action_types", "sequence_line_types", "situation_frequencys", "situation_global_conditions", "situation_role_behaviors", "situation_role_conditions", "situation_roles", "situation_variants", "situations", "skald_character2professions", "skald_character2roles", "skald_locations", "skald_production_statuss", "skald_professions", "souls", "stances", "string_packages", "subbrain_behaviour_trees", "subbrain_dialogs", "subbrain_situations", "subbrain_smart_areas", "subbrain_smart_objects", "subbrain_switchings", "subbrain_types", "subbrains", "topic_prioritys", "translators", "video_language2audio_tracks", "voice_categorys", "voice_group2voice_categorys", "voice_groups", "voices", "weapon_presets"], rows: &["AIConceptSignalDatabase/AIConceptSignal", "ActorStanceGroups/ActorStanceGroupData", "AddressKeywords/AddressKeyword", "BlacksmithSongs/BlacksmithSong", "BloodMasks/BloodMask", "CarryItemPileDatabase/CarryItemPile", "CatWaypointss/S_CatWaypointRecord", "CharacterComponents/Component", "ClothingConfigs/ClothingConfig", "ClothingFeatures/Feature", "ClothingHidingGroups/HidingGroup", "ClothingMaterials/Material", "ClothingMorphs/Morph", "CombatAnimationSteps/CombatAnimationStep", "CombatCombos/CombatCombo", "ContentFilterSubstitutions/ContentFilterSubstitution", "DecisionLabelDatabase/DecisionLabel", "DeltaMovementParamsDatabase/DeltaMovementParamsEntityClassNode", "DocumentRarities/DocumentRarity", "DogPointss/S_DogPointVector", "DoorAnimSetDatabase/DoorAnimSet", "EditorAreas/EditorAreaDescriptor", "Enums/Enum", "EventSets/TreeEventSet", "FactionTree/Faction", "FragmentIdleStateDatabase/FragmentIdleStateData", "ItemManipulationTypes/ItemManipulationData", "LookAtOffsets/LookAtOffset", "MBTDocumentationDatabase/MBTDocumentation", "MusicMatrixDatabase/MusicMatrixRow", "NPCStateActionDatabase/ChangeCrouchAction", "NPCStateActionDatabase/ChangeStanceAction", "NPCStateActionDatabase/ChangeStanceToCombatAction", "NPCStateActionDatabase/DropAction", "NPCStateActionDatabase/PickUpAction", "NPCStateActionDatabase/PlaceAction", "NPCStateActionDatabase/PutItemInHandAction", "NPCStateActionDatabase/PutItemInInventoryAction", "NPCStateAnyElementPresetDatabase/AnyElementPreset", "NPCStateStanceAnimDatabase/StanceAnimData", "NPCStateUnstanceDatabase/UnstanceData", "NPCStateUnstanceTransitionDatabase/UnstanceTransitionData", "PackageStrings/PackageString", "PernementlyPhysicalized/brush", "PhotomodeMenus/PhotomodeSettingChoice", "PhotomodeMenus/PhotomodeSettingHeading", "PhotomodeMenus/PhotomodeSettingHiddenFloat", "PhotomodeMenus/PhotomodeSettingHiddenInt", "PhotomodeMenus/PhotomodeSettingValue", "PlatformActivities/PlatformActivity", "PostProcessPresets/PostProcessPreset", "RandomEventOptionSets/RandomEventOptionSet", "RandomEventOptions/RandomEventOption", "RandomEventTags/RandomEventTag", "RuntimePhysicalized/brush", "SchedulerAliases/Alias", "Schedulers/C_SmartHub", "ScriptContextPresets/ScriptContextPresetDatabaseNode", "ScriptContexts/ScriptContextDatabaseNode", "ShieldPaintingIngredients/ShieldPaintingIngredientColor", "ShieldPaintingIngredients/ShieldPaintingIngredientPattern", "ShieldPaintingIngredients/ShieldPaintingIngredientSymbol", "ShieldPaintingIngredients/ShieldPaintingIngredientSymbolCategory", "Signatures/TreeSignature", "SkaldAtlRtpcs/SkaldAtlRtpc", "SkaldAtlTriggers/SkaldAtlTrigger", "SkirmishEventTypes/SkirmishEventTypeData", "SmartEntitys/SmartEntityTemplate", "SmartObjectAnimationss/SmartObjectAnimations", "TriggerEffects/TriggerEffect", "Types/Type", "Uberlods/Uberlod", "WeatherProfiles/WeatherProfile", "WorldStateToggles/WorldStateToggle", "actor_action_fragment_id_mappings/actor_action_fragment_id_mapping", "actor_action_standups/actor_action_standup", "actor_action_transition_to_combats/actor_action_transition_to_combat", "actor_action_type_groups/actor_action_type_group", "actor_action_types/actor_action_type", "actor_anim_actions/actor_anim_action", "actor_sides/actor_side", "actor_states/actor_state", "ai_bodys/ai_body", "ai_fragment_excludes/ai_fragment_exclude", "ai_variable_forms/ai_variable_form", "ai_variable_syncs/ai_variable_sync", "ammo_classs/ammo_class", "anim_fragment_do_not_interrupts/anim_fragment_do_not_interrupt", "anim_fragment_eventss/anim_fragment_events", "anim_fragments/anim_fragment", "body_layer_types/body_layer_type", "body_layers/body_layer", "body_material2subparts/body_material2subpart", "body_subparts/body_subpart", "brain2mailboxs/brain2mailbox", "brain2subbrains/brain2subbrain", "brain_variables/brain_variable", "brains/brain", "combat_action_attacks/combat_action_attack", "combat_action_blocks/combat_action_block", "combat_action_dodges/combat_action_dodge", "combat_action_failed_attacks/combat_action_failed_attack", "combat_action_fragment_id_mappings/combat_action_fragment_id_mapping", "combat_action_guard_movements/combat_action_guard_movement", "combat_action_guard_sync_movements/combat_action_guard_sync_movement", "combat_action_hit_movements/combat_action_hit_movement", "combat_action_hits/combat_action_hit", "combat_action_perfect_blocks/combat_action_perfect_block", "combat_action_pose_modifiers/combat_action_pose_modifier", "combat_action_sync_attacks/combat_action_sync_attack", "combat_action_sync_hits/combat_action_sync_hit", "combat_action_sync_perfect_block_hits/combat_action_sync_perfect_block_hit", "combat_action_sync_transitions/combat_action_sync_transition", "combat_action_triggers/combat_action_trigger", "combat_action_type_groups/combat_action_type_group", "combat_action_type_mappings/combat_action_type_mapping", "combat_action_types/combat_action_type", "combat_action_variations/combat_action_variation", "combat_attack_configs/combat_attack_config", "combat_attack_hit_statisticss/combat_attack_hit_statistics", "combat_attack_type_tags/combat_attack_type_tag", "combat_attack_types/combat_attack_type", "combat_damage_type_mappings/combat_damage_type_mapping", "combat_death_action_type_mappings/combat_death_action_type_mapping", "combat_fragment_metas/CombatFragmentMetaData", "combat_guard_stances/combat_guard_stance", "combat_guard_types/combat_guard_type", "combat_hit_origins/combat_hit_origin", "combat_hit_types/combat_hit_type", "combat_input_classs/combat_input_class", "combat_native_guard_zones/combat_native_guard_zone", "combat_riposte_chain_steps/combat_riposte_chain_step", "combat_riposte_chains/combat_riposte_chain", "combat_shout_types/combat_shout_type", "combat_sides/combat_side", "combat_tags/combat_tag", "combat_weapon_combinations/combat_weapon_combination", "combat_weapon_group_to_classs/combat_weapon_group_to_class", "combat_weapon_groups/combat_weapon_group", "combat_zone_configs/combat_zone_config", "combat_zone_distances/combat_zone_distance", "combat_zone_mappings/combat_zone_mapping", "combat_zone_tags/combat_zone_tag", "combat_zones/combat_zone", "companion_types/companion_type", "credit_layouts/credit_layout", "credit_peoples/credit_people", "credit_role2language_excls/credit_role2language_excl", "credit_roles/credit_role", "cvaroverrides/CVarOverride", "dialogue_animations/dialogue_animation", "dialogue_attachments/dialogue_attachment", "dialogue_camera_modes/dialogue_camera_mode", "dialogue_functionss/dialogue_functions", "dialogue_hearings/dialogue_hearing", "dialogue_sequence_type_rewards/dialogue_sequence_type_reward", "dlcs/dlc", "document_required_skills/document_required_skill", "document_requirements/document_requirement", "document_rewards/document_reward", "dog_actions/dog_action", "editor_object_bindings/editor_object_binding", "editor_objects/editor_object", "faction_labels/faction_label", "game_modes/game_mode", "hit_reaction_types/hit_reaction_type", "hit_reactions/hit_reaction", "horse_irritations/horse_irritation", "hunting_roles/hunting_role", "jumps/jump", "ladders/ladder", "mailbox_action_types/mailbox_action_type", "mailbox_filters/mailbox_filter", "mailbox_group2mailboxs/mailbox_group2mailbox", "mailbox_groups/mailbox_group", "mailboxs/mailbox", "metaroles/metarole", "nervousness_flags/nervousness_flag", "perk_codexs/perk_codex", "perk_companions/perk_companion", "pickings/picking", "positioning_shapes/positioning_shape", "positioning_vertexs/positioning_vertex", "prefab_phase_categorys/prefab_phase_category", "prefab_phases/prefab_phase", "renown_flags/renown_flag", "reputation_changes/reputation_change", "reputation_notifications/reputation_notification", "response_volumes/response_volume", "se_condition_types/se_condition_type", "sequence2objective_action_types/sequence2objective_action_type", "sequence_line_types/sequence_line_type", "situation_frequencys/situation_frequency", "situation_global_conditions/situation_global_condition", "situation_role_behaviors/situation_role_behavior", "situation_role_conditions/situation_role_condition", "situation_roles/situation_role", "situation_variants/situation_variant", "situations/situation", "skald_character2professions/skald_character2profession", "skald_character2roles/skald_character2role", "skald_locations/skald_location", "skald_production_statuss/skald_production_status", "skald_professions/skald_profession", "stances/stance", "string_packages/string_package", "subbrain_behaviour_trees/subbrain_behaviour_tree", "subbrain_dialogs/subbrain_dialog", "subbrain_situations/subbrain_situation", "subbrain_smart_areas/subbrain_smart_area", "subbrain_smart_objects/subbrain_smart_object", "subbrain_switchings/subbrain_switching", "subbrain_types/subbrain_type", "subbrains/subbrain", "topic_prioritys/topic_priority", "translators/translator", "video_language2audio_tracks/video_language2audio_track", "voice_categorys/voice_category", "voice_group2voice_categorys/voice_group2voice_category", "voice_groups/voice_group", "voices/voice", "weapon_presets/weapon_preset"], children_open: false, rows_open: true },
    GameXmlShape { root: "downloadmgr_config", children: &["resources"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "extensionsSerializationOrder", children: &["AnimatedCharacter", "Interactor", "Inventory", "Player"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "interaction_filter", children: &["filter", "interactions"], rows: &["filter/allow_interaction", "filter/deny_all", "interactions/alchemy", "interactions/bedSit", "interactions/bedSleep", "interactions/bench", "interactions/bookReading", "interactions/captionRead", "interactions/carryItem", "interactions/chair", "interactions/chatFollow", "interactions/dice", "interactions/doorClose", "interactions/doorLockpick", "interactions/doorOpen", "interactions/doorUnlock", "interactions/herbGathering", "interactions/holeDigging", "interactions/horseBond", "interactions/horseInspect", "interactions/horseLoot", "interactions/horseMount", "interactions/indulgence", "interactions/knockOut", "interactions/ladder", "interactions/lockpickableLockpick", "interactions/lockpickableUnlock", "interactions/loot", "interactions/mercyKill", "interactions/pickableLoot", "interactions/pickablePickup", "interactions/pickableShop", "interactions/pickableSteal", "interactions/pickupCorpse", "interactions/pullDown", "interactions/scriptTrigger", "interactions/sharpening", "interactions/stashClose", "interactions/stashLockpick", "interactions/stashOpen", "interactions/stashShop", "interactions/stashUnlock", "interactions/steal", "interactions/stealthKill", "interactions/stoneThrowing", "interactions/talk", "interactions/transcription", "interactions/use_alch"], children_open: false, rows_open: true },
    GameXmlShape { root: "item", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "itemsList", children: &["items"], rows: &["items/item"], children_open: false, rows_open: false },
    GameXmlShape { root: "keybinds", children: &["conflict", "superaction", "ui_group"], rows: &["conflict/include", "conflict/superaction", "superaction/action", "superaction/control"], children_open: false, rows_open: false },
    GameXmlShape { root: "levelRotation", children: &["level"], rows: &["level/setting"], children_open: false, rows_open: false },
    GameXmlShape { root: "loading_progress", children: &["session"], rows: &["session/section"], children_open: false, rows_open: false },
    GameXmlShape { root: "mannequinConfig", children: &["characters"], rows: &["characters/character"], children_open: false, rows_open: false },
    GameXmlShape { root: "oldschool_haptics", children: &["presets"], rows: &["presets/preset"], children_open: false, rows_open: false },
    GameXmlShape { root: "profile", children: &["actionfilter", "actionmap", "controllerlayouts", "platforms", "priorities"], rows: &["actionfilter/action", "actionmap/action", "actionmap/include", "controllerlayouts/layout", "platforms/PC", "platforms/PS4", "platforms/XboxOne", "priorities/priority"], children_open: false, rows_open: false },
    GameXmlShape { root: "roads", children: &["road"], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "roadsideCorpseConfigurations", children: &["randomElements"], rows: &["randomElements/element"], children_open: false, rows_open: false },
    GameXmlShape { root: "settings", children: &[], rows: &[], children_open: false, rows_open: false },
    GameXmlShape { root: "sound_behavior", children: &["hard_preloads", "performance_culling"], rows: &["performance_culling/whitelist_item"], children_open: false, rows_open: false },
    GameXmlShape { root: "xml", children: &["ATI", "NVIDIA", "all", "other"], rows: &["ATI/Process"], children_open: false, rows_open: false },
    GameXmlShape { root: "xs:schema", children: &["xs:complexType", "xs:element", "xs:group", "xs:import", "xs:include", "xs:simpleType"], rows: &["xs:complexType/xs:attribute", "xs:complexType/xs:choice", "xs:complexType/xs:complexContent", "xs:complexType/xs:sequence", "xs:complexType/xs:simpleContent", "xs:element/xs:complexType", "xs:group/xs:sequence", "xs:simpleType/xs:restriction"], children_open: false, rows_open: false },
];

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
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_str(&crate::xml::decode_bytes(bytes)?)
    }
    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        Self::from_root(&crate::xml::parse_str(text)?, has_declaration(text))
    }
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
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        attr_in(&self.attrs, "Name")
    }
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        let mut children = vec![XmlNode {
            tag: "Skald".to_owned(),
            attrs: self.skald_attrs.clone(),
            children: self.entries.clone(),
            text: String::new(),
        }];
        children.extend(self.extra_children.iter().cloned());
        XmlNode {
            tag: "Database".to_owned(),
            attrs: self.attrs.clone(),
            children,
            text: String::new(),
        }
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

static SKALD_SECTIONS: &[(&str, &[&str])] = &[
    (
        "ActivityCollection",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "Nodes",
            "Ports",
            "Text",
            "Types",
        ],
    ),
    (
        "ActivityType",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "Nodes",
            "Notes",
            "Ports",
            "Text",
            "Types",
        ],
    ),
    (
        "Dialog",
        &[
            "Assets",
            "Comments",
            "Dialogue",
            "Elements",
            "MapVizLocation",
            "Ports",
            "ReviewNotesConcept",
            "ReviewNotesStylistic",
            "Text",
        ],
    ),
    (
        "DialogWrapper",
        &[
            "Assets",
            "Comments",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "MapVizLocation",
            "Nodes",
            "Notes",
            "Ports",
            "ReviewNotesConcept",
            "Types",
        ],
    ),
    (
        "FaderDialog",
        &[
            "Comments",
            "Dialogue",
            "Elements",
            "MapVizLocation",
            "Ports",
            "ReviewNotesConcept",
            "ReviewNotesStylistic",
            "Text",
        ],
    ),
    (
        "ForcedDialog",
        &[
            "Comments",
            "Dialogue",
            "Elements",
            "MapVizLocation",
            "Ports",
            "ReviewNotesConcept",
            "ReviewNotesStylistic",
            "Text",
        ],
    ),
    (
        "Gameplay",
        &[
            "Assets",
            "Comments",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "MapVizLocation",
            "Nodes",
            "Notes",
            "NotesScript",
            "Ports",
            "ReviewNotesConcept",
            "ReviewNotesStylistic",
            "Text",
            "Types",
        ],
    ),
    ("GenericRandomEvent", &["Definitions", "Nodes", "Text"]),
    (
        "GenericRandomEventVariant",
        &[
            "Definitions",
            "EventInitiatedFastTravelData",
            "Nodes",
            "Text",
        ],
    ),
    (
        "Level",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "Nodes",
            "Notes",
            "Ports",
            "Text",
            "Types",
        ],
    ),
    (
        "Library",
        &[
            "Assets",
            "Definitions",
            "Elements",
            "Nodes",
            "Ports",
            "ReviewNotesStylistic",
            "Text",
            "Types",
        ],
    ),
    (
        "ManualRandomEvent",
        &["Definitions", "EdgeVertices", "Nodes", "Ports", "Text"],
    ),
    (
        "Module",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "Nodes",
            "Notes",
            "Ports",
            "Text",
            "Types",
        ],
    ),
    (
        "Project",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "Nodes",
            "Notes",
            "ObjectiveValueTypes",
            "Text",
            "Types",
        ],
    ),
    (
        "Quest",
        &[
            "Assets",
            "Comments",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "MapVizLocation",
            "Nodes",
            "Notes",
            "Objectives",
            "Ports",
            "QuestDescription",
            "QuestName",
            "ReviewNotesConcept",
            "ReviewNotesStylistic",
            "Text",
            "Types",
        ],
    ),
    (
        "RandomEvent",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "Nodes",
            "Notes",
            "Ports",
            "Tags",
            "Text",
            "Types",
            "include",
        ],
    ),
    (
        "RandomEventPlace",
        &[
            "EdgeVertices",
            "EventCache",
            "EventsCache",
            "MapVizLocation",
            "Nodes",
            "Ports",
            "Text",
        ],
    ),
    (
        "RandomEventVariant",
        &[
            "Assets",
            "Comments",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "EventInitiatedFastTravelData",
            "Nodes",
            "Notes",
            "NpcGroups",
            "PlayerInitiatedFastTravelData",
            "Ports",
            "Tags",
            "Text",
            "Types",
        ],
    ),
    (
        "Scene",
        &[
            "Assets",
            "Definitions",
            "EdgeVertices",
            "Elements",
            "MapVizLocation",
            "Nodes",
            "Notes",
            "Ports",
            "ReviewNotesStylistic",
            "Text",
            "Types",
        ],
    ),
    ("SceneWrapper", &["Assets", "Definitions", "Nodes", "Ports"]),
];
