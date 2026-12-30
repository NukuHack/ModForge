//! STORM script model, parser and serializer.
//!
//! Round-trip stage 4: a storm parsed from source bytes
//! carries a [`TypedTrivia`] backing when its typed
//! projection accounts for the document, so an edited
//! serialize patches into the original bytes (comments,
//! layout, declaration/doctype, encoding preserved,
//! unedited byte-identical) and forgiving-loader-only
//! shapes (empty sections the model drops, section-tag
//! casing variants, mixed `<conditions>`+`<selectors>`)
//! fall back to the canonical serializer.

use crate::xml::trivia::TypedTrivia;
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
        crate::xml::attr_in(&self.attrs, key)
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

#[derive(Debug, Clone, Default)]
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
    /// Rules used `<conditions>` (not `<selectors>`) in
    /// the source: the typed projection keeps that tag
    /// so trivia sync does not rename the section.
    conditions_tag: bool,
    /// Boxed: `ItemBody::Storm` rides in every item.
    trivia: Option<Box<TypedTrivia>>,
}

impl PartialEq for Storm {
    fn eq(&self, other: &Self) -> bool {
        self.category == other.category
            && self.common_sources == other.common_sources
            && self.custom_selectors == other.custom_selectors
            && self.custom_operations == other.custom_operations
            && self.tasks == other.tasks
            && self.rules == other.rules
            && self.extra == other.extra
            && self.conditions_tag == other.conditions_tag
    }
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
        let mut storm = parse(bytes).map_or_else(Storm::default, Self::from_root_owned);
        storm.attach_trivia_bytes(bytes);
        storm
    }

    /// Attach the trivia backing for source `bytes` this
    /// model was parsed from (load paths that parsed the
    /// root themselves). No-op when the projection does
    /// not account for the document: canonical fallback.
    pub fn attach_trivia_bytes(&mut self, bytes: &[u8]) {
        if self.trivia.is_none() {
            self.trivia = TypedTrivia::parse_bytes(bytes, self.to_node()).map(Box::new);
        }
    }
    /// [`Self::attach_trivia_bytes`] for text-editor
    /// source text.
    pub fn attach_trivia_str(&mut self, text: &str) {
        if self.trivia.is_none() {
            self.trivia = TypedTrivia::parse_str(text, self.to_node()).map(Box::new);
        }
    }
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }

    /// Typed projection in document shape (sections,
    /// `<source path>` children, conditions/selectors
    /// tag as authored): the baseline diff sync patches.
    #[must_use]
    pub fn to_node(&self) -> XmlNode {
        fn section(tag: &str, children: Vec<XmlNode>) -> XmlNode {
            XmlNode {
                tag: tag.to_owned(),
                attrs: Vec::new(),
                children,
                text: String::new(),
            }
        }
        fn source(path: &str) -> XmlNode {
            let mut node = XmlNode::new("source");
            node.set_attr("path", path);
            node
        }
        let mut root = XmlNode::new("storm");
        if let Some(category) = &self.category {
            root.set_attr("category", category);
        }
        for (name, value) in &self.extra.attrs {
            if name != "category" && root.attr(name).is_none() {
                root.attrs.push((name.clone(), value.clone()));
            }
        }
        if !self.common_sources.is_empty() || !self.extra.common.is_empty() {
            let mut children: Vec<XmlNode> =
                self.common_sources.iter().map(|p| source(p)).collect();
            children.extend(self.extra.common.iter().cloned());
            root.children.push(section("common", children));
        }
        if !self.tasks.is_empty() || !self.extra.tasks.is_empty() {
            let mut children = Vec::new();
            for task in &self.tasks {
                let mut node = XmlNode {
                    tag: if task.tag.is_empty() {
                        "task".to_owned()
                    } else {
                        task.tag.clone()
                    },
                    attrs: task
                        .attrs
                        .iter()
                        .filter(|(name, _)| name != "sources")
                        .cloned()
                        .collect(),
                    children: Vec::new(),
                    text: String::new(),
                };
                if let Some(sources) = task.attr("sources") {
                    node.children.extend(
                        sources
                            .split(',')
                            .map(str::trim)
                            .filter(|p| !p.is_empty())
                            .map(source),
                    );
                }
                node.children.extend(task.children.iter().cloned());
                children.push(node);
            }
            children.extend(self.extra.tasks.iter().cloned());
            root.children.push(section("tasks", children));
        }
        if !self.custom_selectors.is_empty() {
            root.children
                .push(section("customSelectors", self.custom_selectors.clone()));
        }
        if !self.custom_operations.is_empty() {
            root.children
                .push(section("customOperations", self.custom_operations.clone()));
        }
        if !self.rules.is_empty() || !self.extra.rules.is_empty() {
            let mut children = Vec::new();
            for rule in &self.rules {
                let mut node = XmlNode {
                    tag: "rule".to_owned(),
                    attrs: rule.attrs.clone(),
                    children: Vec::new(),
                    text: String::new(),
                };
                if !rule.selectors.is_empty() {
                    node.children.push(section(
                        if self.conditions_tag {
                            "conditions"
                        } else {
                            "selectors"
                        },
                        rule.selectors.clone(),
                    ));
                }
                if !rule.operations.is_empty() {
                    node.children
                        .push(section("operations", rule.operations.clone()));
                }
                node.children.extend(rule.extra.iter().cloned());
                children.push(node);
            }
            children.extend(self.extra.rules.iter().cloned());
            root.children.push(section("rules", children));
        }
        root.children.extend(self.extra.sections.iter().cloned());
        root
    }

    /// The trivia-patched document bytes, when a backing
    /// carries and verifies; `None` = canonical body
    /// (export adds its header). Distinct from
    /// [`Self::preserves_trivia`]: a merged storm can
    /// carry a backing whose render no longer verifies.
    #[must_use]
    pub fn trivia_document_bytes(&self) -> Option<Vec<u8>> {
        self.trivia_render().map(|(_, bytes)| bytes)
    }

    fn trivia_render(&self) -> Option<(String, Vec<u8>)> {
        self.trivia.as_deref()?.render(&self.to_node(), |text| {
            crate::xml::parse_str(text)
                .map(Self::from_root_owned)
                .is_some_and(|again| again == *self)
        })
    }

    /// Text-editor parse: detailed errors (line/column),
    /// wrong-root named, lossy shapes as warnings. Unlike
    /// [`Self::parse_bytes`] malformed text is an error,
    /// never an empty storm.
    pub fn parse_str_detailed(
        text: &str,
    ) -> Result<(Self, Vec<String>), crate::xml::XmlParseError> {
        let (mut storm, mut warnings) =
            crate::xml::parse_typed_detailed_owned(text, "storm", |root| {
                root.tag
                    .eq_ignore_ascii_case("storm")
                    .then(|| Self::from_root_owned(root))
            })?;
        storm.attach_trivia_str(text);
        if storm.preserves_trivia() {
            // Comments/layout/encoding patch back into the
            // original text; only the root-text blind spot
            // is preserved too (diff sync never touches
            // it), so no shape warning remains.
            warnings.clear();
        }
        Ok((storm, warnings))
    }

    /// Build from an already-parsed XML root (clones it;
    /// prefer [`Self::from_root_owned`] when the root is
    /// freshly parsed and disposable).
    #[must_use]
    pub fn from_root(root: &XmlNode) -> Storm {
        Self::from_root_owned(root.clone())
    }

    /// Build consuming an already-parsed XML root:
    /// sections, rules and unknown subtrees move into
    /// the model instead of cloning. Moved subtrees are
    /// cleaned (layout whitespace trimmed): the trivia
    /// projection is the cleaned tree, and canonical
    /// reparse must equal the model.
    #[must_use]
    pub fn from_root_owned(root: XmlNode) -> Storm {
        let mut category = None;
        let mut seen_category = false;
        let mut extra_attrs = Vec::new();
        for (name, value) in root.attrs {
            if name == "category" {
                if !seen_category {
                    seen_category = true;
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        category = Some(trimmed.to_owned());
                    }
                }
            } else {
                extra_attrs.push((name, value));
            }
        }
        let mut storm = Storm {
            category,
            extra: Box::new(StormExtras {
                attrs: extra_attrs,
                ..Default::default()
            }),
            ..Default::default()
        };
        for section in root.children {
            if section.tag.eq_ignore_ascii_case("common") {
                for src in section.children {
                    if src.tag.eq_ignore_ascii_case("source") {
                        let path = src
                            .attrs
                            .into_iter()
                            .find(|(n, _)| n == "path")
                            .map(|(_, v)| v)
                            .unwrap_or_else(|| src.text.trim().to_owned());
                        if !path.is_empty() {
                            storm.common_sources.push(path);
                        }
                    } else {
                        storm.extra.common.push(crate::xml::clean_node_owned(src));
                    }
                }
            } else if section.tag.eq_ignore_ascii_case("tasks") {
                for task in section.children {
                    if !task.tag.eq_ignore_ascii_case("task") {
                        storm.extra.tasks.push(crate::xml::clean_node_owned(task));
                        continue;
                    }
                    let XmlNode {
                        tag,
                        attrs,
                        children,
                        text: _,
                    } = task;
                    let mut node = XmlNode {
                        tag,
                        attrs,
                        // Non-source children ride along verbatim;
                        // render_task re-emits them after the sources.
                        children: Vec::new(),
                        text: String::new(),
                    };
                    // Single-pass join: no Vec<String>
                    // of cloned paths. A present-but-
                    // empty `path` still counts as a
                    // source (leading/doubled commas
                    // preserved), hence the first flag
                    // rather than an is_empty check.
                    let mut sources = String::new();
                    let mut first = true;
                    for c in children {
                        if !c.tag.eq_ignore_ascii_case("source") {
                            node.children.push(crate::xml::clean_node_owned(c));
                            continue;
                        }
                        let path = c.attr("path").map(str::to_owned).or_else(|| {
                            let t = c.text.trim();
                            (!t.is_empty()).then(|| t.to_owned())
                        });
                        if let Some(path) = path {
                            if !first {
                                sources.push(',');
                            }
                            first = false;
                            sources.push_str(&path);
                        }
                    }
                    if !first {
                        node.set_attr("sources", &sources);
                    }
                    storm.tasks.push(node);
                }
            } else if section.tag.eq_ignore_ascii_case("customselectors") {
                // Full subtrees, not shallow: nested children/text of a custom
                // selector/operation definition must survive export.
                storm.custom_selectors.extend(
                    section
                        .children
                        .into_iter()
                        .map(crate::xml::clean_node_owned),
                );
            } else if section.tag.eq_ignore_ascii_case("customoperations") {
                storm.custom_operations.extend(
                    section
                        .children
                        .into_iter()
                        .map(crate::xml::clean_node_owned),
                );
            } else if section.tag.eq_ignore_ascii_case("rules") {
                for rule in section.children {
                    if !rule.tag.eq_ignore_ascii_case("rule") {
                        storm.extra.rules.push(crate::xml::clean_node_owned(rule));
                        continue;
                    }
                    let mut r = StormRule {
                        attrs: rule.attrs,
                        ..Default::default()
                    };
                    for part in rule.children {
                        if part.tag.eq_ignore_ascii_case("selectors")
                            || part.tag.eq_ignore_ascii_case("conditions")
                        {
                            if part.tag.eq_ignore_ascii_case("conditions") {
                                storm.conditions_tag = true;
                            }
                            r.selectors.extend(
                                part.children.into_iter().map(crate::xml::clean_node_owned),
                            );
                        } else if part.tag.eq_ignore_ascii_case("operations") {
                            r.operations.extend(
                                part.children.into_iter().map(crate::xml::clean_node_owned),
                            );
                        } else {
                            r.extra.push(crate::xml::clean_node_owned(part));
                        }
                    }
                    storm.rules.push(r);
                }
            } else {
                storm
                    .extra
                    .sections
                    .push(crate::xml::clean_node_owned(section));
            }
        }
        storm
    }

    /// Rough serialized size for the output reserve.
    fn serialize_estimate(&self) -> usize {
        fn nodes(nodes: &[XmlNode]) -> usize {
            nodes
                .iter()
                .map(crate::xml::render_estimate)
                .fold(0usize, usize::saturating_add)
        }
        let mut size = 256usize
            .saturating_add(self.category.as_ref().map_or(0, String::len))
            .saturating_add(crate::xml::attrs_estimate(&self.extra.attrs))
            .saturating_add(nodes(&self.tasks))
            .saturating_add(nodes(&self.custom_selectors))
            .saturating_add(nodes(&self.custom_operations))
            .saturating_add(nodes(&self.extra.sections))
            .saturating_add(nodes(&self.extra.common))
            .saturating_add(nodes(&self.extra.tasks))
            .saturating_add(nodes(&self.extra.rules));
        for path in &self.common_sources {
            size = size.saturating_add(path.len()).saturating_add(24);
        }
        for rule in &self.rules {
            size = size
                .saturating_add(96)
                .saturating_add(crate::xml::attrs_estimate(&rule.attrs))
                .saturating_add(nodes(&rule.selectors))
                .saturating_add(nodes(&rule.operations))
                .saturating_add(nodes(&rule.extra));
        }
        size
    }

    /// Document body without XML header/DOCTYPE (export
    /// adds those) — or, with a trivia backing, the
    /// original document patched in place, header and
    /// all exactly as authored.
    #[must_use]
    pub fn serialize(&self) -> String {
        if let Some((text, _)) = self.trivia_render() {
            return text;
        }
        self.serialize_canonical()
    }

    /// [`Self::serialize`] as bytes in the original
    /// encoding when trivia carries.
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        if let Some((_, bytes)) = self.trivia_render() {
            return bytes;
        }
        self.serialize_canonical().into_bytes()
    }

    fn serialize_canonical(&self) -> String {
        // Render directly, no intermediate XML tree deep-cloning
        // every rule; sections emit only when they have modelled
        // or preserved children, extras after the modelled ones.
        let mut out = String::with_capacity(self.serialize_estimate());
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
/// `<source path>` children first, then preserved children.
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

#[cfg(test)]
mod tests;
