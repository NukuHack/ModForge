//! STORM script model, parser and serializer (`StormService.java`).

use crate::xml::{parse, XmlNode};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StormRule {
    pub attrs: Vec<(String, String)>,
    pub selectors: Vec<XmlNode>,
    pub operations: Vec<XmlNode>,
}

impl StormRule {
    #[must_use]
    pub fn attr(&self, key: &str) -> &str {
        self.attrs
            .iter()
            .find(|(n, _)| n == key)
            .map_or("", |(_, v)| v.as_str())
    }
    #[must_use]
    pub fn name(&self) -> &str {
        self.attr("name")
    }
    #[must_use]
    pub fn mode(&self) -> &str {
        self.attr("mode")
    }
    #[must_use]
    pub fn comment(&self) -> &str {
        self.attr("comment")
    }
    pub fn set_attr(&mut self, key: &str, value: &str) {
        if let Some(slot) = self.attrs.iter_mut().find(|(n, _)| n == key) {
            slot.1 = value.to_owned();
        } else {
            self.attrs.push((key.to_owned(), value.to_owned()));
        }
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
}

impl Storm {
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        !self.rules.is_empty()
            || !self.tasks.is_empty()
            || !self.custom_selectors.is_empty()
            || !self.custom_operations.is_empty()
            || !self.common_sources.is_empty()
    }

    /// Malformed input -> empty Storm (never an error, like Java).
    #[must_use]
    pub fn parse_bytes(bytes: &[u8]) -> Storm {
        match parse(bytes) {
            Some(root) => Self::from_root(&root),
            None => Storm::default(),
        }
    }

    pub fn from_root(root: &XmlNode) -> Storm {
        let mut storm = Storm {
            category: root
                .attr("category")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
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
                        }
                    }
                }
                "tasks" => {
                    for task in &section.children {
                        if !task.tag.eq_ignore_ascii_case("task") {
                            continue;
                        }
                        let mut node = XmlNode {
                            tag: task.tag.clone(),
                            attrs: task.attrs.clone(),
                            children: Vec::new(),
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
                "customselectors" => storm
                    .custom_selectors
                    .extend(section.children.iter().map(shallow)),
                "customoperations" => storm
                    .custom_operations
                    .extend(section.children.iter().map(shallow)),
                "rules" => {
                    for rule in &section.children {
                        if !rule.tag.eq_ignore_ascii_case("rule") {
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
                                _ => {}
                            }
                        }
                        storm.rules.push(r);
                    }
                }
                _ => {}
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
        if !self.common_sources.is_empty() {
            let mut common = XmlNode::new("common");
            for src in &self.common_sources {
                let mut n = XmlNode::new("source");
                n.set_attr("path", src.clone());
                common.children.push(n);
            }
            root.children.push(common);
        }
        if !self.tasks.is_empty() {
            let mut tasks = XmlNode::new("tasks");
            for task in &self.tasks {
                tasks.children.push(expand_task(task));
            }
            root.children.push(tasks);
        }
        if !self.custom_selectors.is_empty() {
            let mut s = XmlNode::new("customSelectors");
            s.children = self.custom_selectors.clone();
            root.children.push(s);
        }
        if !self.custom_operations.is_empty() {
            let mut s = XmlNode::new("customOperations");
            s.children = self.custom_operations.clone();
            root.children.push(s);
        }
        if !self.rules.is_empty() {
            let mut rules = XmlNode::new("rules");
            for rule in &self.rules {
                let mut node = XmlNode {
                    tag: "rule".to_owned(),
                    attrs: rule.attrs.clone(),
                    children: Vec::new(),
                    text: String::new(),
                };
                let mut selectors = XmlNode::new("selectors");
                selectors.children = rule.selectors.clone();
                let mut operations = XmlNode::new("operations");
                operations.children = rule.operations.clone();
                node.children.push(selectors);
                node.children.push(operations);
                rules.children.push(node);
            }
            root.children.push(rules);
        }
        root
    }

    /// Document body without XML header/DOCTYPE (export adds those).
    #[must_use]
    pub fn serialize(&self) -> String {
        self.to_node().render(0)
    }
}

fn shallow(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: node.tag.clone(),
        attrs: node.attrs.clone(),
        children: node
            .children
            .iter()
            .map(|c| XmlNode {
                tag: c.tag.clone(),
                attrs: c.attrs.clone(),
                children: Vec::new(),
                text: String::new(),
            })
            .collect(),
        text: String::new(),
    }
}

fn expand_task(task: &XmlNode) -> XmlNode {
    let mut node = XmlNode {
        tag: if task.tag.is_empty() {
            "task".into()
        } else {
            task.tag.clone()
        },
        attrs: Vec::new(),
        children: Vec::new(),
        text: String::new(),
    };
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
        assert_eq!(storm.rules[0].name(), "r1");
        assert_eq!(storm.rules[0].selectors[0].tag, "hasName");
        let out = storm.serialize();
        assert!(out.contains("<selectors>"), "{out}");
        assert!(out.contains("<source path=\"x\" />"), "{out}");
        let again = Storm::parse_bytes(out.as_bytes());
        assert_eq!(again.rules.len(), 1);
        assert_eq!(again.tasks[0].attr("sources"), Some("x,y"));
        assert_eq!(Storm::parse_bytes(b"garbage"), Storm::default());
    }
}
