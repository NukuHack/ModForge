//! STORM script model, parser and serializer.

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
                    selectors.children.clone_from(&rule.selectors);
                    let mut operations = XmlNode::new("operations");
                    operations.children.clone_from(&rule.operations);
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
        // Render directly (no to_xml_node deep clone of every
        // rule); mirrors to_xml_node's section order, empty
        // section skipping and set_attr semantics exactly.
        let mut out = String::new();
        let mut root_attrs: Vec<(&str, &str)> = Vec::new();
        if let Some(category) = &self.category {
            root_attrs.push(("category", category.as_str()));
        }
        for (name, value) in &self.extra.attrs {
            if name == "category" {
                continue;
            }
            // set_attr: replace in place, keep position.
            if let Some(slot) = root_attrs.iter_mut().find(|(n, _)| *n == name.as_str()) {
                slot.1 = value.as_str();
            } else {
                root_attrs.push((name.as_str(), value.as_str()));
            }
        }
        let sections = [
            !self.common_sources.is_empty() || !self.extra.common.is_empty(),
            !self.tasks.is_empty() || !self.extra.tasks.is_empty(),
            !self.custom_selectors.is_empty(),
            !self.custom_operations.is_empty(),
            !self.rules.is_empty() || !self.extra.rules.is_empty(),
            !self.extra.sections.is_empty(),
        ];
        crate::xml::XmlWriter::space(&mut out).element(
            0,
            "storm",
            root_attrs,
            "",
            sections.iter().any(|present| *present),
            |w| {
                if sections[0] {
                    w.element(1, "common", std::iter::empty(), "", true, |w| {
                        for path in &self.common_sources {
                            w.element(2, "source", [("path", path.as_str())], "", false, |_| {});
                            w.newline();
                        }
                        w.nodes(&self.extra.common, 2);
                    });
                    w.newline();
                }
                if sections[1] {
                    w.element(1, "tasks", std::iter::empty(), "", true, |w| {
                        for task in &self.tasks {
                            render_task(w, task, 2);
                            w.newline();
                        }
                        w.nodes(&self.extra.tasks, 2);
                    });
                    w.newline();
                }
                if sections[2] {
                    w.element(1, "customSelectors", std::iter::empty(), "", true, |w| {
                        w.nodes(&self.custom_selectors, 2);
                    });
                    w.newline();
                }
                if sections[3] {
                    w.element(1, "customOperations", std::iter::empty(), "", true, |w| {
                        w.nodes(&self.custom_operations, 2);
                    });
                    w.newline();
                }
                if sections[4] {
                    w.element(1, "rules", std::iter::empty(), "", true, |w| {
                        for rule in &self.rules {
                            w.element(
                                2,
                                "rule",
                                rule.attrs.iter().map(|(n, v)| (n.as_str(), v.as_str())),
                                "",
                                true,
                                |w| {
                                    w.element(
                                        3,
                                        "selectors",
                                        std::iter::empty(),
                                        "",
                                        !rule.selectors.is_empty(),
                                        |w| w.nodes(&rule.selectors, 4),
                                    );
                                    w.newline();
                                    w.element(
                                        3,
                                        "operations",
                                        std::iter::empty(),
                                        "",
                                        !rule.operations.is_empty(),
                                        |w| w.nodes(&rule.operations, 4),
                                    );
                                    w.newline();
                                    w.nodes(&rule.extra, 3);
                                },
                            );
                            w.newline();
                        }
                        w.nodes(&self.extra.rules, 2);
                    });
                    w.newline();
                }
                w.nodes(&self.extra.sections, 1);
            },
        );
        out
    }
}

/// One task with its `sources` attribute expanded into
/// `<source path>` children first (see `expand_task`).
fn render_task(w: &mut crate::xml::XmlWriter<'_>, task: &XmlNode, depth: usize) {
    let sources = task.attr("sources").map(str::to_owned);
    let tag = if task.tag.is_empty() {
        "task"
    } else {
        &task.tag
    };
    w.element(
        depth,
        tag,
        task.attrs
            .iter()
            .filter(|(name, _)| name != "sources")
            .map(|(n, v)| (n.as_str(), v.as_str())),
        "",
        sources
            .as_deref()
            .is_some_and(|s| s.split(',').any(|p| !p.trim().is_empty()))
            || !task.children.is_empty(),
        |w| {
            if let Some(sources) = &sources {
                for path in sources.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    w.element(depth + 1, "source", [("path", path)], "", false, |_| {});
                    w.newline();
                }
            }
            w.nodes(&task.children, depth + 1);
        },
    );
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
