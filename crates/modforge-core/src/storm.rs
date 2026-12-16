//! STORM script model, parser and serializer (`StormService.java`).

use crate::xml::{parse, XmlNode};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StormRule {
    pub attrs: Vec<(String, String)>,
    pub selectors: Vec<XmlNode>,
    pub operations: Vec<XmlNode>,
    /// Rule children that are neither selectors/conditions nor operations,
    /// kept verbatim so a load/edit/export round trip cannot drop them.
    pub extra: Vec<XmlNode>,
}

impl StormRule {
    /// `None` when the attribute is absent (distinct from present
    /// but empty, which the file can also say).
    #[must_use]
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == key)
            .map(|(_, v)| v.as_str())
    }
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.attr("name")
    }
    #[must_use]
    pub fn comment(&self) -> Option<&str> {
        self.attr("comment")
    }
    pub fn set_attr(&mut self, key: &str, value: &str) {
        crate::xml::set_attr_in(&mut self.attrs, key, value.to_owned());
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Storm {
    pub category: Option<String>,
    pub common_sources: Vec<String>,
    pub custom_selectors: Vec<XmlNode>,
    pub custom_operations: Vec<XmlNode>,
    pub tasks: Vec<XmlNode>,
    pub rules: Vec<StormRule>,
    /// Everything the model does not understand, kept verbatim so export
    /// cannot silently drop it. Boxed: most documents have none of it, and
    /// `ItemBody::Storm` should not carry five empty Vecs per item.
    pub extra: Box<StormExtras>,
}

/// Unmodelled STORM content preserved across a load/edit/export round trip.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StormExtras {
    /// Root attributes other than `category`.
    pub attrs: Vec<(String, String)>,
    /// Unknown root sections (emitted after the known sections).
    pub sections: Vec<XmlNode>,
    /// Unknown children of the known sections, kept inside them.
    pub common: Vec<XmlNode>,
    pub tasks: Vec<XmlNode>,
    pub rules: Vec<XmlNode>,
}

impl Storm {
    /// Malformed input -> empty Storm (never an error, like Java).
    #[must_use]
    pub fn parse_bytes(bytes: &[u8]) -> Storm {
        parse(bytes).map_or_else(Storm::default, |root| Self::from_root(&root))
    }

    pub fn from_root(root: &XmlNode) -> Storm {
        let mut storm = Storm {
            category: root
                .attr("category")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            extra: Box::new(StormExtras {
                attrs: root
                    .attrs
                    .iter()
                    .filter(|(n, _)| n != "category")
                    .cloned()
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        for section in &root.children {
            match section.tag.to_lowercase().as_str() {
                "common" => {
                    for src in &section.children {
                        if src.tag.eq_ignore_ascii_case("source") {
                            let path = src
                                .attr("path")
                                .map_or_else(|| src.text.trim().to_owned(), str::to_owned);
                            if !path.is_empty() {
                                storm.common_sources.push(path);
                            }
                        } else {
                            storm.extra.common.push(src.clone());
                        }
                    }
                }
                "tasks" => {
                    for task in &section.children {
                        if !task.tag.eq_ignore_ascii_case("task") {
                            storm.extra.tasks.push(task.clone());
                            continue;
                        }
                        let mut node = XmlNode {
                            tag: task.tag.clone(),
                            attrs: task.attrs.clone(),
                            // Non-source children ride along verbatim;
                            // expand_task re-emits them after the sources.
                            children: task
                                .children
                                .iter()
                                .filter(|c| !c.tag.eq_ignore_ascii_case("source"))
                                .cloned()
                                .collect(),
                            text: String::new(),
                        };
                        let sources: Vec<String> = task
                            .children
                            .iter()
                            .filter(|c| c.tag.eq_ignore_ascii_case("source"))
                            .filter_map(|c| {
                                c.attr("path").map(str::to_owned).or_else(|| {
                                    let t = c.text.trim();
                                    (!t.is_empty()).then(|| t.to_owned())
                                })
                            })
                            .collect();
                        if !sources.is_empty() {
                            node.set_attr("sources", sources.join(","));
                        }
                        storm.tasks.push(node);
                    }
                }
                // Full clones, not shallow: nested children/text of a custom
                // selector/operation definition must survive export.
                "customselectors" => storm
                    .custom_selectors
                    .extend(section.children.iter().cloned()),
                "customoperations" => storm
                    .custom_operations
                    .extend(section.children.iter().cloned()),
                "rules" => {
                    for rule in &section.children {
                        if !rule.tag.eq_ignore_ascii_case("rule") {
                            storm.extra.rules.push(rule.clone());
                            continue;
                        }
                        let mut r = StormRule {
                            attrs: rule.attrs.clone(),
                            ..Default::default()
                        };
                        for part in &rule.children {
                            match part.tag.to_lowercase().as_str() {
                                "selectors" | "conditions" => {
                                    r.selectors.extend(part.children.iter().cloned());
                                }
                                "operations" => r.operations.extend(part.children.iter().cloned()),
                                _ => r.extra.push(part.clone()),
                            }
                        }
                        storm.rules.push(r);
                    }
                }
                _ => storm.extra.sections.push(section.clone()),
            }
        }
        storm
    }

    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        let mut root = XmlNode::new("storm");
        if let Some(cat) = &self.category {
            root.set_attr("category", cat.clone());
        }
        for (name, value) in &self.extra.attrs {
            if name != "category" {
                root.set_attr(name, value.clone());
            }
        }
        // A section is emitted when it has modelled or preserved
        // children; preserved extras ride after the modelled ones.
        let mut push_section = |tag: &str, children: Vec<XmlNode>, extra: &[XmlNode]| {
            if !children.is_empty() || !extra.is_empty() {
                let mut section = XmlNode::new(tag);
                section.children = children;
                section.children.extend(extra.iter().cloned());
                root.children.push(section);
            }
        };
        push_section(
            "common",
            self.common_sources
                .iter()
                .map(|src| {
                    let mut n = XmlNode::new("source");
                    n.set_attr("path", src.clone());
                    n
                })
                .collect(),
            &self.extra.common,
        );
        push_section(
            "tasks",
            self.tasks.iter().map(expand_task).collect(),
            &self.extra.tasks,
        );
        push_section("customSelectors", self.custom_selectors.clone(), &[]);
        push_section("customOperations", self.custom_operations.clone(), &[]);
        push_section(
            "rules",
            self.rules
                .iter()
                .map(|rule| {
                    let mut selectors = XmlNode::new("selectors");
                    selectors.children = rule.selectors.clone();
                    let mut operations = XmlNode::new("operations");
                    operations.children = rule.operations.clone();
                    let mut children = Vec::with_capacity(2 + rule.extra.len());
                    children.push(selectors);
                    children.push(operations);
                    children.extend(rule.extra.iter().cloned());
                    XmlNode {
                        tag: "rule".to_owned(),
                        attrs: rule.attrs.clone(),
                        children,
                        text: String::new(),
                    }
                })
                .collect(),
            &self.extra.rules,
        );
        root.children.extend(self.extra.sections.iter().cloned());
        root
    }

    /// Document body without XML header/DOCTYPE (export adds those).
    #[must_use]
    pub fn serialize(&self) -> String {
        self.to_node().render(0)
    }
}

fn expand_task(task: &XmlNode) -> XmlNode {
    let mut node = XmlNode::new(if task.tag.is_empty() {
        "task".to_owned()
    } else {
        task.tag.clone()
    });
    for (name, value) in &task.attrs {
        if name == "sources" {
            for src in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let mut n = XmlNode::new("source");
                n.set_attr("path", src.to_owned());
                node.children.push(n);
            }
        } else if !name.starts_with('_') {
            node.attrs.push((name.clone(), value.clone()));
        }
    }
    // Preserved non-source children (see from_root).
    node.children.extend(task.children.iter().cloned());
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let xml = r#"<storm category="clothes"><common><source path="a.xml"/></common>
        <tasks><task name="t" class="C"><source path="x"/><source path="y"/></task></tasks>
        <rules><rule name="r1" mode="m" comment="c"><conditions><hasName name="n"/></conditions>
        <operations><setUnderwear name="u"/></operations></rule></rules></storm>"#;
        let storm = Storm::parse_bytes(xml.as_bytes());
        assert_eq!(storm.category.as_deref(), Some("clothes"));
        assert_eq!(storm.common_sources, vec!["a.xml"]);
        assert_eq!(storm.tasks[0].attr("sources"), Some("x,y"));
        assert_eq!(storm.rules[0].name(), Some("r1"));
        assert_eq!(storm.rules[0].selectors[0].tag, "hasName");
        let out = storm.serialize();
        assert!(out.contains("<selectors>"), "{out}");
        assert!(out.contains("<source path=\"x\" />"), "{out}");
        let again = Storm::parse_bytes(out.as_bytes());
        assert_eq!(again.rules.len(), 1);
        assert_eq!(again.tasks[0].attr("sources"), Some("x,y"));
        assert_eq!(Storm::parse_bytes(b"garbage"), Storm::default());
    }

    #[test]
    fn unknown_nodes_survive_round_trip() {
        // Everything ModForge does not model must come back out verbatim:
        // root attrs, unknown sections, unknown children of known
        // sections/rules/tasks, and nested custom-selector content.
        let xml = r#"<storm category="c" version="9"><common><source path="a.xml"/><include path="b.xml"/></common>
        <tasks><task name="t"><source path="x"/><note text="keep"/></task><group name="g"/></tasks>
        <customSelectors><mine><nested deep="1">text</nested></mine></customSelectors>
        <rules><rule name="r"><selectors><isMan/></selectors><operations/><future flag="1"/></rule><comment/></rules>
        <brandNewSection><child/></brandNewSection></storm>"#;
        let storm = Storm::parse_bytes(xml.as_bytes());
        let out = storm.serialize();
        for kept in [
            "version=\"9\"",
            "<include path=\"b.xml\" />",
            "<note text=\"keep\" />",
            "<group name=\"g\" />",
            "<nested deep=\"1\">text</nested>",
            "<future flag=\"1\" />",
            "<comment />",
            "<brandNewSection>",
        ] {
            assert!(out.contains(kept), "lost {kept} in:\n{out}");
        }
        // Stable: re-parsing the output serializes identically.
        let again = Storm::parse_bytes(out.as_bytes());
        assert_eq!(again.serialize(), out);
    }
}
