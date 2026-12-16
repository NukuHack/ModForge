//! Typed parsers for smaller game formats found by the
//! accepted-but-unused audit: blend spaces (`.bspace`/`.comb`),
//! prefabs, CommandExecutor command lists, and the animation
//! JSON tables. Same contract as `.adb`/`.mtl`: lossless
//! round-trip, unknown shapes preserved and reported by
//! `novel_shapes()` instead of failing the parse.

use crate::xml::XmlNode;

fn clean_node(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: node.tag.clone(),
        attrs: node.attrs.clone(),
        children: node.children.iter().map(clean_node).collect(),
        text: node.text.trim().to_owned(),
    }
}

fn attr_in<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// One element with verbatim attributes and preserved children.
#[derive(Debug, Clone, Default, PartialEq)]
#[allow(
    clippy::derive_partial_eq_without_eq,
    reason = "XmlNode is PartialEq-only by design"
)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
    pub text: String,
}

impl Element {
    fn from_node(node: &XmlNode) -> Self {
        Element {
            tag: node.tag.clone(),
            attrs: node.attrs.clone(),
            children: node.children.iter().map(clean_node).collect(),
            text: node.text.trim().to_owned(),
        }
    }
    fn to_node(&self) -> XmlNode {
        XmlNode {
            tag: self.tag.clone(),
            attrs: self.attrs.clone(),
            children: self.children.clone(),
            text: self.text.clone(),
        }
    }
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        attr_in(&self.attrs, name)
    }
}

fn render(node: &XmlNode, depth: usize, out: &mut String) {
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
        for child in &node.children {
            render(child, depth + 1, out);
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

fn serialize_root(root: &XmlNode, declaration: bool) -> String {
    let mut out = String::new();
    if declaration {
        out.push_str("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n");
    }
    render(root, 0, &mut out);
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
            sections: root.children.iter().map(Element::from_node).collect(),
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
            children: self.sections.iter().map(Element::to_node).collect(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_root(&self.to_xml_node(), self.has_declaration)
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for (name, _) in &self.extra_attrs {
            out.insert(format!("blend space root attribute @{name}"));
        }
        for section in &self.sections {
            let known_entries: &[&str] = match section.tag.as_str() {
                "Dimensions" | "AdditionalExtraction" => &["Param"],
                "ExampleList" => &["Example"],
                "Blendable" => &["Face"],
                "BlendSpaces" => &["BlendSpace"],
                "VEGPARAMS" => &[],
                other => {
                    out.insert(format!("unknown blend space section <{other}>"));
                    continue;
                }
            };
            for child in &section.children {
                if !known_entries.contains(&child.tag.as_str()) {
                    out.insert(format!(
                        "unknown element <{}> in {}",
                        child.tag, section.tag
                    ));
                }
                for (name, _) in &child.attrs {
                    let known = match child.tag.as_str() {
                        "Param" => [
                            "Name",
                            "name",
                            "Min",
                            "min",
                            "Max",
                            "max",
                            "Cells",
                            "cells",
                            "Scale",
                            "ParaScale",
                            "locked",
                            "deltaextraction",
                        ]
                        .contains(&name.as_str()),
                        "Example" => {
                            name == "AName"
                                || name == "PlaybackScale"
                                || name.starts_with("SetPara")
                        }
                        "Face" => ["p0", "p1", "p2", "p3"].contains(&name.as_str()),
                        "BlendSpace" => name == "AName",
                        _ => true,
                    };
                    if !known {
                        out.insert(format!("{} attribute @{name}", child.tag));
                    }
                }
            }
        }
        out.into_iter().collect()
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
            sections: root.children.iter().map(Element::from_node).collect(),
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
            children: self.sections.iter().map(Element::to_node).collect(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_root(&self.to_xml_node(), self.has_declaration)
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for (name, _) in &self.attrs {
            if !["Id", "GenerateHLod"].contains(&name.as_str()) {
                out.insert(format!("Prefab attribute @{name}"));
            }
        }
        for section in &self.sections {
            let known_entries: &[&str] = match section.tag.as_str() {
                "Objects" => &["Object"],
                "Tags" => &["Tag"],
                "NestedLinks" => &["Link"],
                other => {
                    out.insert(format!("unknown Prefab section <{other}>"));
                    continue;
                }
            };
            for child in &section.children {
                if !known_entries.contains(&child.tag.as_str()) {
                    out.insert(format!(
                        "unknown element <{}> in {}",
                        child.tag, section.tag
                    ));
                }
                if child.tag == "Object" {
                    for grandchild in &child.children {
                        if !["Properties", "EntityLinks", "BBoxProxy", "Area"]
                            .contains(&grandchild.tag.as_str())
                        {
                            out.insert(format!("unknown element <{}> in Object", grandchild.tag));
                        }
                    }
                }
            }
        }
        out.into_iter().collect()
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
        // Rootless fragment: wrap and retry.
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
            commands: root.children.iter().map(Element::from_node).collect(),
        })
    }
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        XmlNode {
            tag: "Commands".to_owned(),
            attrs: self.extra_attrs.clone(),
            children: self.commands.iter().map(Element::to_node).collect(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        if self.rootless {
            let mut out = String::new();
            for command in &self.commands {
                render(&command.to_node(), 0, &mut out);
                out.push('\n');
            }
            return out;
        }
        serialize_root(&self.to_xml_node(), self.has_declaration)
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for command in &self.commands {
            if !KNOWN_COMMANDS.contains(&command.tag.as_str()) {
                out.insert(format!("command <{}>", command.tag));
            }
            for (name, _) in &command.attrs {
                let known = match command.tag.as_str() {
                    "Console" | "Shell" => name == "command",
                    "Wait" => ["seconds", "secondary"].contains(&name.as_str()),
                    "WaitUntil" => [
                        "cvar",
                        "value",
                        "worldTimeHour",
                        "quest",
                        "objectiveName",
                        "state",
                        "init",
                    ]
                    .contains(&name.as_str()),
                    _ => true,
                };
                if !known {
                    out.insert(format!("{} attribute @{name}", command.tag));
                }
            }
        }
        out.into_iter().collect()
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
    pub extra_keys: Vec<String>,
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
            extra_keys: object.keys().filter(|k| *k != "entries").cloned().collect(),
        })
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for key in &self.extra_keys {
            out.insert(format!("top-level key {key:?}"));
        }
        for entry in &self.entries {
            let Some(object) = entry.as_object() else {
                out.insert("entry is not an object".to_owned());
                continue;
            };
            for key in object.keys() {
                if !["name", "path", "condition", "settings"].contains(&key.as_str()) {
                    out.insert(format!("entry key {key:?}"));
                }
            }
            if let Some(condition) = object.get("condition") {
                novel_condition(condition, &mut out);
            }
        }
        out.into_iter().collect()
    }
}

fn novel_condition(value: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
    let Some(object) = value.as_object() else {
        out.insert("condition is not an object".to_owned());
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
                out.insert(format!("condition operator {other:?}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            sections: root.children.iter().map(Element::from_node).collect(),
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
            children: self.sections.iter().map(Element::to_node).collect(),
            text: String::new(),
        }
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        serialize_root(&self.to_xml_node(), self.has_declaration)
    }
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for section in &self.sections {
            match section.tag.as_str() {
                "Model" | "AttachmentList" => {
                    for child in &section.children {
                        if section.tag == "AttachmentList" && child.tag != "Attachment" {
                            out.insert(format!(
                                "unknown element <{}> in AttachmentList",
                                child.tag
                            ));
                        }
                    }
                }
                other => {
                    out.insert(format!("unknown CharacterDefinition section <{other}>"));
                }
            }
        }
        out.into_iter().collect()
    }
}
