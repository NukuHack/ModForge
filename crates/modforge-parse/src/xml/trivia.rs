//! Trivia-preserving XML tree (perfect round-trip stage 2).
//!
//! Unlike [`super::XmlNode`] — the semantic projection every
//! typed model uses — this tree owns *every byte* of the
//! document: ordered element/text/CDATA/comment/PI/doctype/
//! declaration nodes, attribute order, quoting and spacing,
//! whitespace, BOM, CRLF and the declared encoding spelling.
//! The parser partitions the input exactly (each byte lands
//! in exactly one node's raw spelling), so rendering an
//! unedited document is byte-identical by construction, and
//! an edit normalizes only the touched node: setting an
//! attribute rewrites that attribute's value spelling,
//! setting text replaces that element's text nodes, and
//! inserting/removing/moving a child leaves its siblings'
//! bytes alone.
//!
//! Comment attachment rules (used by the `*_attached` child
//! APIs and by [`TriviaDoc::sync_from_projection`]):
//!
//! - A comment/PI block directly before an element,
//!   separated from it and from each other only by
//!   whitespace text, is attached to that element.
//! - A comment/PI after an element on the same line
//!   (separated only by whitespace without a newline) is
//!   attached to that element as a trailing comment.
//! - Plain `remove_child`/`move_child` operate on exact
//!   node indices and never carry attached comments;
//!   `remove_child_attached`/`move_child_attached` carry
//!   the whole attached range.
//! - Projection sync (a form editor deleting a row) keeps
//!   the deleted element's attached comments in place:
//!   preservation beats tidiness, nothing vanishes silently.
//!   A move carries the attached range with the element.
//!
//! Defensive limits are named errors, never panics:
//! [`MAX_TRIVIA_DEPTH`], [`MAX_TRIVIA_NODES`] and
//! [`MAX_TRIVIA_BYTES`]. Shapes XML forbids but the forgiving
//! loader tolerates (`--` inside a comment, `]]>` in text,
//! `<` in an attribute value, conditional-like `<![…]>`
//! outside CDATA) are named errors here; consumers that must
//! keep opening such files fall back to the semantic model
//! with its lossy-shape warnings (see `GenericXml`).

use super::XmlNode;
use crate::util::escape_xml_into;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;

/// Deepest element nesting accepted (matches the semantic
/// parser's cap).
pub const MAX_TRIVIA_DEPTH: usize = 256;
/// Most nodes (elements, text, comments, …) accepted.
pub const MAX_TRIVIA_NODES: usize = 4_000_000;
/// Largest input accepted, in bytes.
pub const MAX_TRIVIA_BYTES: usize = 64 * 1024 * 1024;

/// Byte encoding a document was read as; rendering bytes
/// re-encodes in the same encoding (with BOM iff the input
/// had one). The declaration's own `encoding="…"` spelling
/// is separate raw text and is preserved verbatim either
/// way — game files routinely declare `us-ascii` over UTF-8
/// content, and this tree does not "fix" that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriviaEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// A named trivia parse/edit failure. `position` is a byte
/// offset into the decoded text (0 for edit-time failures).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriviaError {
    pub kind: TriviaErrorKind,
    pub position: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriviaErrorKind {
    TooLarge,
    TooDeep,
    TooManyNodes,
    InvalidUtf8,
    InvalidUtf16,
    NoRoot,
    SecondRoot,
    TextOutsideRoot,
    CDataOutsideRoot,
    DoctypeAfterRoot,
    /// `<!…>` that is not a comment, CDATA or DOCTYPE —
    /// including conditional-like `<![INCLUDE[…]]>`.
    UnsupportedMarkup,
    /// `--` inside a comment, or a comment ending in `-`.
    InvalidComment,
    ReservedPiTarget,
    MismatchedClose {
        expected: String,
        found: String,
    },
    UnclosedElement {
        tag: String,
    },
    StrayClose {
        tag: String,
    },
    DuplicateAttribute {
        name: String,
    },
    InvalidName,
    InvalidEntity,
    Unterminated {
        what: &'static str,
    },
    UnexpectedChar {
        what: &'static str,
    },
    IndexOutOfBounds,
}

impl std::fmt::Display for TriviaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use TriviaErrorKind as K;
        let msg = match &self.kind {
            K::TooLarge => "document larger than the trivia size cap".to_owned(),
            K::TooDeep => "element nesting deeper than the trivia depth cap".to_owned(),
            K::TooManyNodes => "more nodes than the trivia node cap".to_owned(),
            K::InvalidUtf8 => "not valid UTF-8".to_owned(),
            K::InvalidUtf16 => "not valid UTF-16".to_owned(),
            K::NoRoot => "empty document: expected one root element".to_owned(),
            K::SecondRoot => "second root element: expected exactly one root".to_owned(),
            K::TextOutsideRoot => "text outside the root element".to_owned(),
            K::CDataOutsideRoot => "CDATA section outside the root element".to_owned(),
            K::DoctypeAfterRoot => "DOCTYPE after the root element".to_owned(),
            K::UnsupportedMarkup => "unsupported <!…> markup (conditional-like?)".to_owned(),
            K::InvalidComment => "comment contains `--` or ends in `-`".to_owned(),
            K::ReservedPiTarget => "processing-instruction target `xml` is reserved".to_owned(),
            K::MismatchedClose { expected, found } => {
                format!("mismatched closing tag </{found}>: expected </{expected}>")
            }
            K::UnclosedElement { tag } => format!("unclosed element <{tag}>: missing </{tag}>"),
            K::StrayClose { tag } => format!("closing tag </{tag}> with no open element"),
            K::DuplicateAttribute { name } => format!("duplicate attribute `{name}`"),
            K::InvalidName => "invalid XML name".to_owned(),
            K::InvalidEntity => "invalid entity or character reference".to_owned(),
            K::Unterminated { what } => format!("unterminated {what}"),
            K::UnexpectedChar { what } => format!("unexpected character in {what}"),
            K::IndexOutOfBounds => "child index out of bounds".to_owned(),
        };
        write!(f, "byte {}: {msg}", self.position)
    }
}

impl std::error::Error for TriviaError {}

type Result<T> = std::result::Result<T, TriviaError>;

const fn err(kind: TriviaErrorKind, position: usize) -> TriviaError {
    TriviaError { kind, position }
}

/// One attribute with its raw spelling: the whitespace
/// before it, the spacing around `=`, the quote character
/// and the verbatim value between the quotes (entity
/// spelling preserved until the value is set).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriviaAttr {
    prefix: String,
    name: String,
    eq: String,
    quote: char,
    raw_value: String,
}

impl TriviaAttr {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Decoded value: entities resolved, literal tab/newline
    /// normalized to spaces (XML attribute normalization;
    /// character references are not normalized).
    #[must_use]
    pub fn value(&self) -> String {
        decode_entities(&self.raw_value, true)
    }
    #[must_use]
    pub fn raw_value(&self) -> &str {
        &self.raw_value
    }
    #[must_use]
    pub const fn quote(&self) -> char {
        self.quote
    }
    fn render_into(&self, out: &mut String) {
        out.push_str(&self.prefix);
        out.push_str(&self.name);
        out.push_str(&self.eq);
        out.push(self.quote);
        out.push_str(&self.raw_value);
        out.push(self.quote);
    }
}

/// One ordered node. Non-element variants hold their full
/// raw spelling (`<!--…-->`, `<?…?>`, `<![CDATA[…]]>`,
/// `<!DOCTYPE…>`, the `<?xml…?>` declaration); text holds
/// its verbatim run (entity spelling preserved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriviaNode {
    Declaration(String),
    Doctype(String),
    Comment(String),
    Pi(String),
    Text(String),
    CData(String),
    Element(TriviaElement),
}

impl TriviaNode {
    /// A new element node (self-closing until it gains
    /// children or text).
    pub fn element(tag: &str) -> Result<Self> {
        Ok(TriviaNode::Element(TriviaElement::new(tag)?))
    }
    /// A comment node from its content (without markers).
    pub fn comment(content: &str) -> Result<Self> {
        if content.contains("--") || content.ends_with('-') {
            return Err(err(TriviaErrorKind::InvalidComment, 0));
        }
        Ok(TriviaNode::Comment(format!("<!--{content}-->")))
    }
    /// A text node from a decoded value (escaped here).
    #[must_use]
    pub fn text(value: &str) -> Self {
        let mut raw = String::with_capacity(value.len());
        escape_text_into(&mut raw, value);
        TriviaNode::Text(raw)
    }
    /// A CDATA node from its content (without markers).
    pub fn cdata(content: &str) -> Result<Self> {
        if content.contains("]]>") {
            return Err(err(TriviaErrorKind::UnexpectedChar { what: "CDATA" }, 0));
        }
        Ok(TriviaNode::CData(format!("<![CDATA[{content}]]>")))
    }
    /// A processing instruction from target and data.
    pub fn pi(target: &str, data: &str) -> Result<Self> {
        if !is_valid_name(target) {
            return Err(err(TriviaErrorKind::InvalidName, 0));
        }
        if target.eq_ignore_ascii_case("xml") {
            return Err(err(TriviaErrorKind::ReservedPiTarget, 0));
        }
        if data.contains("?>") {
            return Err(err(TriviaErrorKind::UnexpectedChar { what: "PI" }, 0));
        }
        if data.is_empty() {
            Ok(TriviaNode::Pi(format!("<?{target}?>")))
        } else {
            Ok(TriviaNode::Pi(format!("<?{target} {data}?>")))
        }
    }
    #[must_use]
    pub const fn as_element(&self) -> Option<&TriviaElement> {
        match self {
            TriviaNode::Element(el) => Some(el),
            _ => None,
        }
    }
    pub const fn as_element_mut(&mut self) -> Option<&mut TriviaElement> {
        match self {
            TriviaNode::Element(el) => Some(el),
            _ => None,
        }
    }
    /// Whitespace-only text (indentation between nodes).
    #[must_use]
    pub fn is_whitespace_text(&self) -> bool {
        matches!(self, TriviaNode::Text(raw) if raw.trim().is_empty())
    }
    fn render_into(&self, out: &mut String) {
        match self {
            TriviaNode::Declaration(raw)
            | TriviaNode::Doctype(raw)
            | TriviaNode::Comment(raw)
            | TriviaNode::Pi(raw)
            | TriviaNode::Text(raw)
            | TriviaNode::CData(raw) => out.push_str(raw),
            TriviaNode::Element(el) => el.render_into(out),
        }
    }
    fn rendered_len(&self) -> usize {
        match self {
            TriviaNode::Declaration(raw)
            | TriviaNode::Doctype(raw)
            | TriviaNode::Comment(raw)
            | TriviaNode::Pi(raw)
            | TriviaNode::Text(raw)
            | TriviaNode::CData(raw) => raw.len(),
            TriviaNode::Element(el) => el.rendered_len(),
        }
    }
}

/// An element: tag, ordered attributes with raw spelling,
/// ordered children of every kind, the whitespace before
/// `>`/`/>`, and whether it was paired (`Some(ws)` = the
/// whitespace before the close tag's `>`) or self-closing
/// (`None`). Gaining a first child turns a self-closing
/// element paired; losing the last child keeps the paired
/// form it had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriviaElement {
    tag: String,
    attrs: Vec<TriviaAttr>,
    children: Vec<TriviaNode>,
    open_tail: String,
    close_tail: Option<String>,
}

impl TriviaElement {
    pub fn new(tag: &str) -> Result<Self> {
        if !is_valid_name(tag) {
            return Err(err(TriviaErrorKind::InvalidName, 0));
        }
        Ok(TriviaElement {
            tag: tag.to_owned(),
            attrs: Vec::new(),
            children: Vec::new(),
            open_tail: " ".to_owned(),
            close_tail: None,
        })
    }

    /// Build from the semantic projection (inserted nodes,
    /// stage-3 typed models): canonical spelling, text as
    /// the first child. Everything already in a trivia tree
    /// keeps its own spelling; only this new subtree is
    /// normalized.
    #[must_use]
    pub fn from_xml_node(node: &XmlNode) -> Self {
        let mut el = TriviaElement {
            tag: node.tag.clone(),
            attrs: node
                .attrs
                .iter()
                .map(|(name, value)| {
                    let mut raw_value = String::with_capacity(value.len());
                    escape_xml_into(&mut raw_value, value);
                    TriviaAttr {
                        prefix: " ".to_owned(),
                        name: name.clone(),
                        eq: "=".to_owned(),
                        quote: '"',
                        raw_value,
                    }
                })
                .collect(),
            children: Vec::new(),
            open_tail: " ".to_owned(),
            close_tail: None,
        };
        if !node.text.is_empty() {
            el.children.push(TriviaNode::text(&node.text));
        }
        el.children.extend(
            node.children
                .iter()
                .map(|child| TriviaNode::Element(TriviaElement::from_xml_node(child))),
        );
        if !el.children.is_empty() {
            el.open_tail.clear();
            el.close_tail = Some(String::new());
        }
        el
    }

    /// Semantic projection, matching `clean_node` semantics:
    /// decoded attributes in order, element children only,
    /// direct text/CDATA concatenated in document order and
    /// trimmed.
    #[must_use]
    pub fn to_xml_node(&self) -> XmlNode {
        let mut text = String::new();
        let mut children = Vec::new();
        for child in &self.children {
            match child {
                TriviaNode::Text(raw) => text.push_str(&decode_entities(raw, false)),
                TriviaNode::CData(raw) => text.push_str(cdata_content(raw)),
                TriviaNode::Element(el) => children.push(el.to_xml_node()),
                _ => {}
            }
        }
        XmlNode {
            tag: self.tag.clone(),
            attrs: self
                .attrs
                .iter()
                .map(|attr| (attr.name.clone(), attr.value()))
                .collect(),
            children,
            text: text.trim().to_owned(),
        }
    }

    /// Whether the semantic projection equals `node`,
    /// without building it (the GenericXml load check on
    /// large documents: building the projection was a
    /// third full tree allocation).
    #[must_use]
    pub fn projection_eq(&self, node: &XmlNode) -> bool {
        if self.tag != node.tag || self.attrs.len() != node.attrs.len() {
            return false;
        }
        for (attr, (name, value)) in self.attrs.iter().zip(&node.attrs) {
            if attr.name != *name {
                return false;
            }
            let raw = &attr.raw_value;
            let matches = if raw.contains('&') || raw.contains(['\t', '\n', '\r']) {
                attr.value() == *value
            } else {
                raw == value
            };
            if !matches {
                return false;
            }
        }
        // Direct text, trimmed, equals the model's text.
        let mut text = String::new();
        let mut element_children = 0usize;
        for child in &self.children {
            match child {
                TriviaNode::Text(raw) => text.push_str(&decode_entities(raw, false)),
                TriviaNode::CData(raw) => text.push_str(cdata_content(raw)),
                TriviaNode::Element(_) => element_children += 1,
                _ => {}
            }
        }
        if text.trim() != node.text || element_children != node.children.len() {
            return false;
        }
        self.element_children()
            .zip(&node.children)
            .all(|(child, node_child)| child.projection_eq(node_child))
    }

    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }
    pub fn set_tag(&mut self, tag: &str) -> Result<()> {
        if !is_valid_name(tag) {
            return Err(err(TriviaErrorKind::InvalidName, 0));
        }
        tag.clone_into(&mut self.tag);
        Ok(())
    }
    #[must_use]
    pub fn attrs(&self) -> &[TriviaAttr] {
        &self.attrs
    }
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<String> {
        self.attrs
            .iter()
            .find(|attr| attr.name == name)
            .map(TriviaAttr::value)
    }
    /// Set an attribute's decoded value. An existing
    /// attribute keeps its position, spacing and quote —
    /// only the value spelling is rewritten (escaped). A
    /// new attribute is appended with canonical spelling.
    pub fn set_attr(&mut self, name: &str, value: &str) -> Result<()> {
        if !is_valid_name(name) {
            return Err(err(TriviaErrorKind::InvalidName, 0));
        }
        let mut raw_value = String::with_capacity(value.len());
        escape_xml_into(&mut raw_value, value);
        match self.attrs.iter_mut().find(|attr| attr.name == name) {
            Some(attr) => attr.raw_value = raw_value,
            None => self.attrs.push(TriviaAttr {
                prefix: " ".to_owned(),
                name: name.to_owned(),
                eq: "=".to_owned(),
                quote: '"',
                raw_value,
            }),
        }
        Ok(())
    }
    pub fn remove_attr(&mut self, name: &str) -> bool {
        match self.attrs.iter().position(|attr| attr.name == name) {
            Some(index) => {
                self.attrs.remove(index);
                true
            }
            None => false,
        }
    }

    #[must_use]
    pub fn children(&self) -> &[TriviaNode] {
        &self.children
    }
    pub fn children_mut(&mut self) -> &mut [TriviaNode] {
        &mut self.children
    }
    /// Element children only, in document order.
    pub fn element_children(&self) -> impl Iterator<Item = &TriviaElement> {
        self.children.iter().filter_map(TriviaNode::as_element)
    }

    /// Decoded direct text: text and CDATA children
    /// concatenated in document order, untrimmed.
    #[must_use]
    pub fn text_content(&self) -> String {
        let mut out = String::new();
        for child in &self.children {
            match child {
                TriviaNode::Text(raw) => out.push_str(&decode_entities(raw, false)),
                TriviaNode::CData(raw) => out.push_str(cdata_content(raw)),
                _ => {}
            }
        }
        out
    }

    /// Replace all direct text/CDATA children with one text
    /// node (escaped) at the position of the first removed
    /// text node, or as the first child when there was
    /// none. Comments, PIs and elements keep their places.
    /// An empty value just removes the text nodes.
    pub fn set_text(&mut self, value: &str) {
        let first_text = self
            .children
            .iter()
            .position(|child| matches!(child, TriviaNode::Text(_) | TriviaNode::CData(_)));
        self.children
            .retain(|child| !matches!(child, TriviaNode::Text(_) | TriviaNode::CData(_)));
        if !value.is_empty() {
            self.ensure_paired();
            let at = first_text.unwrap_or(0).min(self.children.len());
            self.children.insert(at, TriviaNode::text(value));
        }
    }

    /// A self-closing element gaining content becomes
    /// paired for good (losing the content later keeps
    /// the paired form); the canonical ` />` tail space
    /// is dropped in the transition.
    fn ensure_paired(&mut self) {
        if self.close_tail.is_none() {
            self.close_tail = Some(String::new());
            if self.open_tail == " " {
                self.open_tail.clear();
            }
        }
    }
    pub fn insert_child(&mut self, index: usize, node: TriviaNode) -> Result<()> {
        if index > self.children.len() {
            return Err(err(TriviaErrorKind::IndexOutOfBounds, 0));
        }
        self.ensure_paired();
        self.children.insert(index, node);
        Ok(())
    }
    pub fn push_child(&mut self, node: TriviaNode) {
        self.ensure_paired();
        self.children.push(node);
    }
    /// Remove the exact node at `index`; attached comments
    /// stay (see the module attachment rules).
    pub fn remove_child(&mut self, index: usize) -> Result<TriviaNode> {
        if index >= self.children.len() {
            return Err(err(TriviaErrorKind::IndexOutOfBounds, 0));
        }
        Ok(self.children.remove(index))
    }
    /// Move the exact node at `from` so it ends up at index
    /// `to` in the resulting list; attached comments stay.
    pub fn move_child(&mut self, from: usize, to: usize) -> Result<()> {
        if from >= self.children.len() || to >= self.children.len() {
            return Err(err(TriviaErrorKind::IndexOutOfBounds, 0));
        }
        let node = self.children.remove(from);
        self.children.insert(to, node);
        Ok(())
    }
    /// The attached range of the child at `index`: itself
    /// plus its attached comment/PI block before and
    /// same-line comments after (module rules).
    #[must_use]
    pub fn attached_range(&self, index: usize) -> Range<usize> {
        attached_range(&self.children, index)
    }
    /// Remove the child at `index` with its attached
    /// comments; returns the removed nodes in order.
    pub fn remove_child_attached(&mut self, index: usize) -> Result<Vec<TriviaNode>> {
        if index >= self.children.len() {
            return Err(err(TriviaErrorKind::IndexOutOfBounds, 0));
        }
        let range = attached_range(&self.children, index);
        Ok(self.children.drain(range).collect())
    }
    /// Move the child at `index` with its attached comments
    /// so the child itself lands at index `to` in the
    /// resulting list (clamped to the last position when
    /// the attached block is wider than the room left).
    pub fn move_child_attached(&mut self, index: usize, to: usize) -> Result<()> {
        if index >= self.children.len() || to >= self.children.len() {
            return Err(err(TriviaErrorKind::IndexOutOfBounds, 0));
        }
        let range = attached_range(&self.children, index);
        let offset = index - range.start;
        let block: Vec<TriviaNode> = self.children.drain(range).collect();
        let insert_at = to.saturating_sub(offset).min(self.children.len());
        for (n, node) in block.into_iter().enumerate() {
            self.children.insert(insert_at + n, node);
        }
        Ok(())
    }

    fn render_into(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.tag);
        for attr in &self.attrs {
            attr.render_into(out);
        }
        out.push_str(&self.open_tail);
        if self.children.is_empty() && self.close_tail.is_none() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for child in &self.children {
            child.render_into(out);
        }
        out.push_str("</");
        out.push_str(&self.tag);
        out.push_str(self.close_tail.as_deref().unwrap_or_default());
        out.push('>');
    }
    fn rendered_len(&self) -> usize {
        let mut len = self.tag.len() * 2 + self.open_tail.len() + 5;
        for attr in &self.attrs {
            len += attr.prefix.len() + attr.name.len() + attr.eq.len() + attr.raw_value.len() + 2;
        }
        for child in &self.children {
            len += child.rendered_len();
        }
        len + self.close_tail.as_ref().map_or(0, String::len)
    }
}

/// A whole document: top-level nodes in order (declaration,
/// doctype, comments/PIs before and after the root, the
/// root element), plus the byte encoding/BOM to render
/// back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriviaDoc {
    nodes: Vec<TriviaNode>,
    encoding: TriviaEncoding,
    bom: bool,
}

impl TriviaDoc {
    /// Parse decoded text. A leading `\u{feff}` is the BOM
    /// and is preserved.
    pub fn parse_str(text: &str) -> Result<Self> {
        if text.len() > MAX_TRIVIA_BYTES {
            return Err(err(TriviaErrorKind::TooLarge, 0));
        }
        let (bom, body) = match text.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        Ok(TriviaDoc {
            nodes: parse_nodes(body)?,
            encoding: TriviaEncoding::Utf8,
            bom,
        })
    }

    /// Parse bytes, sniffing the BOM like the semantic
    /// loaders (UTF-8, UTF-16LE, UTF-16BE). Rendering bytes
    /// reproduces the encoding and BOM exactly.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_TRIVIA_BYTES {
            return Err(err(TriviaErrorKind::TooLarge, 0));
        }
        if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            let text =
                std::str::from_utf8(rest).map_err(|_| err(TriviaErrorKind::InvalidUtf8, 0))?;
            return Ok(TriviaDoc {
                nodes: parse_nodes(text)?,
                encoding: TriviaEncoding::Utf8,
                bom: true,
            });
        }
        for (bom_bytes, encoding, from) in [
            (
                [0xFF, 0xFE],
                TriviaEncoding::Utf16Le,
                u16::from_le_bytes as fn([u8; 2]) -> u16,
            ),
            (
                [0xFE, 0xFF],
                TriviaEncoding::Utf16Be,
                u16::from_be_bytes as fn([u8; 2]) -> u16,
            ),
        ] {
            if let Some(rest) = bytes.strip_prefix(&bom_bytes) {
                if rest.len() % 2 != 0 {
                    return Err(err(TriviaErrorKind::InvalidUtf16, 0));
                }
                let units: Vec<u16> = rest
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|chunk| from([chunk[0], chunk[1]]))
                    .collect();
                let text = String::from_utf16(&units)
                    .map_err(|_| err(TriviaErrorKind::InvalidUtf16, 0))?;
                return Ok(TriviaDoc {
                    nodes: parse_nodes(&text)?,
                    encoding,
                    bom: true,
                });
            }
        }
        let text = std::str::from_utf8(bytes).map_err(|_| err(TriviaErrorKind::InvalidUtf8, 0))?;
        Ok(TriviaDoc {
            nodes: parse_nodes(text)?,
            encoding: TriviaEncoding::Utf8,
            bom: false,
        })
    }

    #[must_use]
    pub fn nodes(&self) -> &[TriviaNode] {
        &self.nodes
    }
    pub fn nodes_mut(&mut self) -> &mut [TriviaNode] {
        &mut self.nodes
    }
    #[must_use]
    pub const fn encoding(&self) -> TriviaEncoding {
        self.encoding
    }
    #[must_use]
    pub const fn has_bom(&self) -> bool {
        self.bom
    }
    #[must_use]
    pub fn has_declaration(&self) -> bool {
        matches!(self.nodes.first(), Some(TriviaNode::Declaration(_)))
    }
    /// The declaration's `encoding="…"` spelling, if any.
    #[must_use]
    pub fn declaration_encoding(&self) -> Option<String> {
        let Some(TriviaNode::Declaration(raw)) = self.nodes.first() else {
            return None;
        };
        let at = raw.find("encoding")? + "encoding".len();
        let rest = raw[at..].trim_start().strip_prefix('=')?.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let value = &rest[quote.len_utf8()..];
        value.find(quote).map(|end| value[..end].to_owned())
    }
    #[must_use]
    pub fn root(&self) -> Option<&TriviaElement> {
        self.nodes.iter().find_map(TriviaNode::as_element)
    }
    pub fn root_mut(&mut self) -> Option<&mut TriviaElement> {
        self.nodes.iter_mut().find_map(TriviaNode::as_element_mut)
    }

    /// Render to text (BOM as `\u{feff}`). Unedited, this
    /// is the exact decoded input.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(self.rendered_len());
        if self.bom {
            out.push('\u{feff}');
        }
        for node in &self.nodes {
            node.render_into(&mut out);
        }
        out
    }
    /// Render to bytes in the original encoding/BOM.
    /// Unedited, byte-identical to the parsed input.
    #[must_use]
    pub fn render_bytes(&self) -> Vec<u8> {
        // The BOM char leads the rendered text; encode it
        // as the byte-order mark it came from.
        self.encode_rendered(&self.render())
    }
    /// Encode an already-rendered string in this
    /// document's encoding (the BOM char leads it).
    pub(crate) fn encode_rendered(&self, text: &str) -> Vec<u8> {
        match self.encoding {
            TriviaEncoding::Utf8 => text.as_bytes().to_vec(),
            TriviaEncoding::Utf16Le | TriviaEncoding::Utf16Be => {
                let mut out = Vec::with_capacity(text.len() * 2);
                for unit in text.encode_utf16() {
                    let bytes = match self.encoding {
                        TriviaEncoding::Utf16Le => unit.to_le_bytes(),
                        _ => unit.to_be_bytes(),
                    };
                    out.extend_from_slice(&bytes);
                }
                out
            }
        }
    }
    fn rendered_len(&self) -> usize {
        self.nodes
            .iter()
            .map(TriviaNode::rendered_len)
            .sum::<usize>()
            + usize::from(self.bom) * 3
    }

    /// Patch this document from a semantic-projection edit:
    /// `baseline` is the projection the document was parsed
    /// to, `current` is the edited projection (a form
    /// editor's model). Only the differences are written
    /// into the trivia tree — changed attributes/text,
    /// inserted/removed/moved children — so comments,
    /// mixed text, interleaved unknown elements and layout
    /// elsewhere survive in position. Removed elements
    /// leave their attached comments behind (module rules);
    /// moved elements carry theirs. Returns false when the
    /// document has no root element to patch.
    ///
    /// The caller must guarantee `baseline` really is this
    /// document's projection (`root().to_xml_node()`); the
    /// result's projection is `current` either way, but a
    /// foreign baseline can misplace comments.
    pub fn sync_from_projection(&mut self, baseline: &XmlNode, current: &XmlNode) -> bool {
        match self.root_mut() {
            Some(root) => {
                sync_element(root, baseline, current);
                true
            }
            None => false,
        }
    }
}

// ── Parsing ─────────────────────────────────────────────────

fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' || c == ':' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == ':'
}
fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }
    const fn bump_node(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > MAX_TRIVIA_NODES {
            return Err(err(TriviaErrorKind::TooManyNodes, self.pos));
        }
        Ok(())
    }
    fn take_while(&mut self, pred: impl Fn(char) -> bool) -> &'a str {
        let start = self.pos;
        for c in self.rest().chars() {
            if !pred(c) {
                break;
            }
            self.pos += c.len_utf8();
        }
        &self.text[start..self.pos]
    }
    fn take_name(&mut self) -> Result<&'a str> {
        let start = self.pos;
        match self.rest().chars().next() {
            Some(c) if is_name_start(c) => self.pos += c.len_utf8(),
            _ => return Err(err(TriviaErrorKind::InvalidName, self.pos)),
        }
        self.take_while(is_name_char);
        Ok(&self.text[start..self.pos])
    }
    /// Consume through `close` (inclusive); returns the raw
    /// slice from `start`.
    fn take_through(&mut self, start: usize, close: &str, what: &'static str) -> Result<&'a str> {
        match self.rest().find(close) {
            Some(at) => {
                self.pos += at + close.len();
                Ok(&self.text[start..self.pos])
            }
            None => Err(err(TriviaErrorKind::Unterminated { what }, start)),
        }
    }
}

fn parse_nodes(text: &str) -> Result<Vec<TriviaNode>> {
    let mut parser = Parser {
        text,
        pos: 0,
        nodes: 0,
    };
    let mut top: Vec<TriviaNode> = Vec::new();
    let mut stack: Vec<TriviaElement> = Vec::new();
    let mut root_seen = false;
    let mut doctype_seen = false;

    // Push a finished node into the open element or the top
    // level, enforcing the one-root rule for elements.
    macro_rules! push_node {
        ($node:expr) => {{
            parser.bump_node()?;
            let node = $node;
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else {
                if node.as_element().is_some() {
                    if root_seen {
                        return Err(err(TriviaErrorKind::SecondRoot, parser.pos));
                    }
                    root_seen = true;
                }
                top.push(node);
            }
        }};
    }

    while parser.pos < text.len() {
        let start = parser.pos;
        let rest = parser.rest();
        if !rest.starts_with('<') {
            // Text run to the next markup.
            let end = rest.find('<').unwrap_or(rest.len());
            let raw = &rest[..end];
            parser.pos += end;
            if raw.contains("]]>") {
                return Err(err(TriviaErrorKind::UnexpectedChar { what: "text" }, start));
            }
            validate_entities(raw, start)?;
            if stack.is_empty() && !raw.trim().is_empty() {
                return Err(err(TriviaErrorKind::TextOutsideRoot, start));
            }
            push_node!(TriviaNode::Text(raw.to_owned()));
            continue;
        }
        if let Some(after) = rest.strip_prefix("<!--") {
            parser.pos += 4;
            let raw = parser.take_through(start, "-->", "comment")?;
            let content = &after[..raw.len() - 7];
            if content.contains("--") || content.ends_with('-') {
                return Err(err(TriviaErrorKind::InvalidComment, start));
            }
            push_node!(TriviaNode::Comment(raw.to_owned()));
        } else if rest.starts_with("<![CDATA[") {
            if stack.is_empty() {
                return Err(err(TriviaErrorKind::CDataOutsideRoot, start));
            }
            parser.pos += 9;
            let raw = parser.take_through(start, "]]>", "CDATA section")?;
            push_node!(TriviaNode::CData(raw.to_owned()));
        } else if rest.starts_with("<!DOCTYPE")
            && rest[9..].starts_with(|c: char| c.is_whitespace())
        {
            if root_seen || doctype_seen {
                return Err(err(TriviaErrorKind::DoctypeAfterRoot, start));
            }
            doctype_seen = true;
            let raw = take_doctype(&mut parser, start)?;
            push_node!(TriviaNode::Doctype(raw.to_owned()));
        } else if rest.starts_with("<!") {
            return Err(err(TriviaErrorKind::UnsupportedMarkup, start));
        } else if rest.starts_with("<?") {
            parser.pos += 2;
            let target = parser.take_name()?;
            let is_decl = target == "xml"
                && start == 0
                && parser
                    .rest()
                    .starts_with(|c: char| c.is_whitespace() || c == '?');
            if target.eq_ignore_ascii_case("xml") && !is_decl {
                return Err(err(TriviaErrorKind::ReservedPiTarget, start));
            }
            let raw = parser.take_through(start, "?>", "processing instruction")?;
            if is_decl {
                push_node!(TriviaNode::Declaration(raw.to_owned()));
            } else {
                push_node!(TriviaNode::Pi(raw.to_owned()));
            }
        } else if rest.starts_with("</") {
            parser.pos += 2;
            let name = parser.take_name()?.to_owned();
            let tail = parser.take_while(|c: char| c.is_whitespace()).to_owned();
            if !parser.rest().starts_with('>') {
                return Err(err(
                    TriviaErrorKind::UnexpectedChar { what: "close tag" },
                    parser.pos,
                ));
            }
            parser.pos += 1;
            let Some(mut element) = stack.pop() else {
                return Err(err(TriviaErrorKind::StrayClose { tag: name }, start));
            };
            if element.tag != name {
                return Err(err(
                    TriviaErrorKind::MismatchedClose {
                        expected: element.tag,
                        found: name,
                    },
                    start,
                ));
            }
            element.close_tail = Some(tail);
            push_node!(TriviaNode::Element(element));
        } else {
            // Start or empty-element tag.
            parser.pos += 1;
            let tag = parser.take_name()?.to_owned();
            let (attrs, open_tail, self_closing) = parse_tag_tail(&mut parser, start)?;
            let element = TriviaElement {
                tag,
                attrs,
                children: Vec::new(),
                open_tail,
                close_tail: None,
            };
            if self_closing {
                push_node!(TriviaNode::Element(element));
            } else {
                if stack.len() >= MAX_TRIVIA_DEPTH {
                    return Err(err(TriviaErrorKind::TooDeep, start));
                }
                parser.bump_node()?;
                stack.push(element);
            }
        }
    }
    if let Some(open) = stack.last() {
        return Err(err(
            TriviaErrorKind::UnclosedElement {
                tag: open.tag.clone(),
            },
            text.len(),
        ));
    }
    if !root_seen {
        return Err(err(TriviaErrorKind::NoRoot, 0));
    }
    Ok(top)
}

/// DOCTYPE raw slice: scan to the `>` at internal-subset
/// bracket depth zero, respecting quotes and comments/PIs
/// inside the subset (a `>` inside either does not close).
fn take_doctype<'a>(parser: &mut Parser<'a>, start: usize) -> Result<&'a str> {
    let bytes = parser.text.as_bytes();
    let mut i = start + 9;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(q) if byte == q => quote = None,
            Some(_) => {}
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'[' => depth += 1,
                b']' => depth = depth.saturating_sub(1),
                b'>' if depth == 0 => {
                    parser.pos = i + 1;
                    return Ok(&parser.text[start..=i]);
                }
                b'<' if parser.text[i..].starts_with("<!--") => {
                    match parser.text[i + 4..].find("-->") {
                        Some(at) => i += 4 + at + 2,
                        None => {
                            return Err(err(TriviaErrorKind::Unterminated { what: "comment" }, i));
                        }
                    }
                }
                b'<' if parser.text[i..].starts_with("<?") => {
                    match parser.text[i + 2..].find("?>") {
                        Some(at) => i += 2 + at + 1,
                        None => {
                            return Err(err(
                                TriviaErrorKind::Unterminated {
                                    what: "processing instruction",
                                },
                                i,
                            ));
                        }
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    Err(err(
        TriviaErrorKind::Unterminated { what: "DOCTYPE" },
        start,
    ))
}

/// Attributes + open tail of a start tag, from just after
/// the tag name through `>` or `/>`.
fn parse_tag_tail(
    parser: &mut Parser<'_>,
    tag_start: usize,
) -> Result<(Vec<TriviaAttr>, String, bool)> {
    let mut attrs: Vec<TriviaAttr> = Vec::new();
    loop {
        let prefix = parser.take_while(|c: char| c.is_whitespace()).to_owned();
        let rest = parser.rest();
        if let Some(after) = rest.strip_prefix("/>") {
            let _ = after;
            parser.pos += 2;
            return Ok((attrs, prefix, true));
        }
        if rest.starts_with('>') {
            parser.pos += 1;
            return Ok((attrs, prefix, false));
        }
        if rest.is_empty() {
            return Err(err(
                TriviaErrorKind::Unterminated { what: "tag" },
                tag_start,
            ));
        }
        if prefix.is_empty() {
            return Err(err(
                TriviaErrorKind::UnexpectedChar { what: "tag" },
                parser.pos,
            ));
        }
        let name = parser.take_name()?.to_owned();
        if attrs.iter().any(|attr| attr.name == name) {
            return Err(err(
                TriviaErrorKind::DuplicateAttribute { name },
                parser.pos,
            ));
        }
        let eq_start = parser.pos;
        parser.take_while(|c: char| c.is_whitespace());
        if !parser.rest().starts_with('=') {
            return Err(err(
                TriviaErrorKind::UnexpectedChar {
                    what: "attribute (expected =)",
                },
                parser.pos,
            ));
        }
        parser.pos += 1;
        parser.take_while(|c: char| c.is_whitespace());
        let eq = parser.text[eq_start..parser.pos].to_owned();
        let Some(quote @ ('"' | '\'')) = parser.rest().chars().next() else {
            return Err(err(
                TriviaErrorKind::UnexpectedChar {
                    what: "attribute value (expected quote)",
                },
                parser.pos,
            ));
        };
        parser.pos += 1;
        let value_start = parser.pos;
        let Some(end) = parser.rest().find(quote) else {
            return Err(err(
                TriviaErrorKind::Unterminated {
                    what: "attribute value",
                },
                value_start,
            ));
        };
        let raw_value = parser.rest()[..end].to_owned();
        if raw_value.contains('<') {
            return Err(err(
                TriviaErrorKind::UnexpectedChar {
                    what: "attribute value",
                },
                value_start,
            ));
        }
        validate_entities(&raw_value, value_start)?;
        parser.pos += end + 1;
        parser.bump_node()?;
        attrs.push(TriviaAttr {
            prefix,
            name,
            eq,
            quote,
            raw_value,
        });
    }
}

/// Every `&` must open a well-formed entity/character
/// reference; unknown named entities are allowed (the
/// semantic model keeps them literal).
fn validate_entities(raw: &str, base: usize) -> Result<()> {
    let mut rest = raw;
    let mut offset = 0usize;
    while let Some(at) = rest.find('&') {
        let after = &rest[at + 1..];
        let Some(end) = after.find(';') else {
            return Err(err(TriviaErrorKind::InvalidEntity, base + offset + at));
        };
        let body = &after[..end];
        let valid = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
            u32::from_str_radix(hex, 16).is_ok_and(is_xml_char)
        } else if let Some(dec) = body.strip_prefix('#') {
            dec.parse::<u32>().is_ok_and(is_xml_char)
        } else {
            is_valid_name(body)
        };
        if !valid {
            return Err(err(TriviaErrorKind::InvalidEntity, base + offset + at));
        }
        offset += at + 1 + end + 1;
        rest = &rest[at + 1 + end + 1..];
    }
    Ok(())
}

const fn is_xml_char(code: u32) -> bool {
    matches!(code, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x1_0000..=0x10_FFFF)
}

/// Decode entities in a raw text/attribute run. Unknown
/// named entities stay literal (semantic-model behavior);
/// `&nbsp;` decodes to a plain space, as the model does.
fn decode_entities(raw: &str, attribute: bool) -> String {
    if !raw.contains('&') && (!attribute || !raw.contains(['\t', '\n', '\r'])) {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        let Some(at) = rest.find('&') else {
            push_literal(&mut out, rest, attribute);
            break;
        };
        push_literal(&mut out, &rest[..at], attribute);
        let after = &rest[at + 1..];
        let Some(end) = after.find(';') else {
            // Unreachable for parsed documents (validated);
            // keep the tail literal rather than dropping it.
            out.push_str(&rest[at..]);
            break;
        };
        let body = &after[..end];
        let decoded = match body {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => body
                .strip_prefix("#x")
                .or_else(|| body.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| {
                    body.strip_prefix('#')
                        .and_then(|dec| dec.parse::<u32>().ok())
                })
                .and_then(char::from_u32),
        };
        if let Some(c) = decoded {
            out.push(c);
        } else {
            out.push('&');
            out.push_str(body);
            out.push(';');
        }
        rest = &after[end + 1..];
    }
    out
}

fn push_literal(out: &mut String, literal: &str, attribute: bool) {
    if !attribute {
        out.push_str(literal);
        return;
    }
    // XML attribute normalization: literal tab/newline/CR
    // (CRLF as one) become spaces.
    let mut chars = literal.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\t' | '\n' => out.push(' '),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
}

fn escape_text_into(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
}

fn cdata_content(raw: &str) -> &str {
    raw.strip_prefix("<![CDATA[")
        .and_then(|rest| rest.strip_suffix("]]>"))
        .unwrap_or(raw)
}

// ── Attachment ──────────────────────────────────────────────

const fn is_comment_like(node: &TriviaNode) -> bool {
    matches!(node, TriviaNode::Comment(_) | TriviaNode::Pi(_))
}

/// Attached range of `children[index]` (module rules).
fn attached_range(children: &[TriviaNode], index: usize) -> Range<usize> {
    if index >= children.len() {
        return index..index;
    }
    // Before: (comment|PI)(whitespace)* blocks. A comment
    // that trails the previous element on its line belongs
    // to that element, not to this one's leading block.
    let mut start = index;
    loop {
        let mut probe = start;
        while probe > 0 && children[probe - 1].is_whitespace_text() {
            probe -= 1;
        }
        if probe == 0 || !is_comment_like(&children[probe - 1]) {
            break;
        }
        let comment = probe - 1;
        let mut before = comment;
        let mut same_line = true;
        while before > 0 {
            match &children[before - 1] {
                TriviaNode::Text(raw) if raw.trim().is_empty() => {
                    if raw.contains('\n') || raw.contains('\r') {
                        same_line = false;
                    }
                    before -= 1;
                }
                _ => break,
            }
        }
        if same_line && before > 0 && children[before - 1].as_element().is_some() {
            break;
        }
        start = comment;
    }
    // After: same-line (whitespace without newline)
    // (comment|PI) blocks.
    let mut end = index + 1;
    loop {
        let mut probe = end;
        while probe < children.len()
            && matches!(&children[probe], TriviaNode::Text(raw)
                if raw.trim().is_empty() && !raw.contains('\n') && !raw.contains('\r'))
        {
            probe += 1;
        }
        if probe < children.len() && is_comment_like(&children[probe]) {
            end = probe + 1;
        } else {
            break;
        }
    }
    start..end
}

// ── Projection sync ─────────────────────────────────────────

const KEY_ATTRS: &[&str] = &["StringName", "Name", "Id", "id", "name"];

fn key_attr(node: &XmlNode) -> Option<(&str, &str)> {
    KEY_ATTRS
        .iter()
        .find_map(|name| node.attr(name).map(|value| (*name, value)))
}

/// Structural hash of a projection subtree, for matching
/// unchanged children across an edit (verified by deep
/// equality before a match is accepted).
fn node_hash(node: &XmlNode, hash: &mut u64) {
    fn mix(hash: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *hash ^= u64::from(*byte);
            *hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        *hash ^= 0xff;
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    mix(hash, node.tag.as_bytes());
    for (name, value) in &node.attrs {
        mix(hash, name.as_bytes());
        mix(hash, value.as_bytes());
    }
    mix(hash, node.text.as_bytes());
    for child in &node.children {
        node_hash(child, hash);
    }
    mix(hash, b"/");
}

fn sync_element(element: &mut TriviaElement, baseline: &XmlNode, current: &XmlNode) {
    // No deep-equality early-out here: callers skip exact
    // matches, and the child trim below handles equality
    // in one walk instead of two.
    if element.tag != current.tag {
        // Projection tags come from a parse or a form field;
        // an invalid one keeps the old tag rather than
        // writing broken XML.
        let _ = element.set_tag(&current.tag);
    }
    // Attributes: drop removed, rewrite changed values in
    // place (spelling of untouched ones survives), append
    // new, then match the projection's order by moving the
    // raw attribute pieces.
    element
        .attrs
        .retain(|attr| current.attrs.iter().any(|(name, _)| name == &attr.name));
    for (name, value) in &current.attrs {
        if element.attr(name).as_deref() != Some(value.as_str()) {
            let _ = element.set_attr(name, value);
        }
    }
    element.attrs.sort_by_key(|attr| {
        current
            .attrs
            .iter()
            .position(|(name, _)| name == &attr.name)
            .unwrap_or(usize::MAX)
    });
    if baseline.text != current.text {
        element.set_text(&current.text);
    }
    if !current.children.is_empty() {
        element.ensure_paired();
    }
    sync_children(element, baseline, current);
}

fn sync_children(element: &mut TriviaElement, baseline: &XmlNode, current: &XmlNode) {
    let base = &baseline.children;
    let cur = &current.children;
    // Trim the unchanged prefix/suffix first: the common
    // edit (one row in a huge table) then matches a
    // one-element middle instead of hashing every sibling.
    let shared = base.len().min(cur.len());
    let mut prefix = 0usize;
    while prefix < shared && base[prefix] == cur[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < shared - prefix && base[base.len() - 1 - suffix] == cur[cur.len() - 1 - suffix] {
        suffix += 1;
    }
    let base_mid = prefix..base.len() - suffix;
    let cur_mid = prefix..cur.len() - suffix;
    if base_mid.is_empty() && cur_mid.is_empty() {
        return;
    }
    // Match current children to baseline children:
    // 1. deep-equal subtrees (unchanged, possibly moved),
    // 2. same tag + same key attribute (edited row),
    // 3. same tag in order.
    let mut pair_for_cur: Vec<Option<usize>> = vec![None; cur.len()];
    let mut exact_for_cur: Vec<bool> = vec![false; cur.len()];
    let mut base_taken = vec![false; base.len()];
    for index in 0..prefix {
        pair_for_cur[index] = Some(index);
        exact_for_cur[index] = true;
        base_taken[index] = true;
    }
    for offset in 0..suffix {
        let base_index = base.len() - 1 - offset;
        let cur_index = cur.len() - 1 - offset;
        pair_for_cur[cur_index] = Some(base_index);
        exact_for_cur[cur_index] = true;
        base_taken[base_index] = true;
    }
    let mut by_hash: HashMap<u64, VecDeque<usize>> = HashMap::new();
    for index in base_mid.clone() {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        node_hash(&base[index], &mut hash);
        by_hash.entry(hash).or_default().push_back(index);
    }
    for cur_index in cur_mid.clone() {
        let child = &cur[cur_index];
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        node_hash(child, &mut hash);
        if let Some(candidates) = by_hash.get_mut(&hash)
            && let Some(at) = candidates
                .iter()
                .position(|&base_index| !base_taken[base_index] && &base[base_index] == child)
        {
            let base_index = candidates.remove(at).expect("position found");
            pair_for_cur[cur_index] = Some(base_index);
            exact_for_cur[cur_index] = true;
            base_taken[base_index] = true;
        }
    }
    for pass in 0..2 {
        for cur_index in cur_mid.clone() {
            if pair_for_cur[cur_index].is_some() {
                continue;
            }
            let child = &cur[cur_index];
            let found = base_mid.clone().find(|&base_index| {
                !base_taken[base_index]
                    && base[base_index].tag == child.tag
                    && (pass == 1
                        || (key_attr(&base[base_index]).is_some()
                            && key_attr(&base[base_index]) == key_attr(child)))
            });
            if let Some(base_index) = found {
                pair_for_cur[cur_index] = Some(base_index);
                base_taken[base_index] = true;
            }
        }
    }

    // Sync matched pairs in place first (trivia element
    // children correspond 1:1, in order, to baseline
    // children — the projection invariant).
    let element_positions: Vec<usize> = element
        .children
        .iter()
        .enumerate()
        .filter(|(_, node)| node.as_element().is_some())
        .map(|(index, _)| index)
        .collect();
    for (cur_index, pair) in pair_for_cur.iter().enumerate() {
        if exact_for_cur[cur_index] {
            continue;
        }
        if let Some(base_index) = pair
            && let Some(&position) = element_positions.get(*base_index)
            && let Some(child_element) = element.children[position].as_element_mut()
        {
            sync_element(child_element, &base[*base_index], &cur[cur_index]);
        }
    }

    let mut previous: Option<usize> = None;
    let moved = pair_for_cur
        .iter()
        .filter_map(|pair| *pair)
        .any(|base_index| {
            let out_of_order = previous.is_some_and(|prev| prev > base_index);
            previous = Some(base_index);
            out_of_order
        });
    if moved {
        rebuild_children(element, base, cur, &pair_for_cur, &base_taken);
        return;
    }
    // In-place: removals leave comments/whitespace behind;
    // insertions replicate the neighbouring indentation.
    let removed: Vec<usize> = (0..base.len()).filter(|i| !base_taken[*i]).collect();
    for base_index in removed.iter().rev() {
        if let Some(&position) = element_positions.get(*base_index) {
            element.children.remove(position);
        }
    }
    // Element ordinals of matched baseline children after
    // removal, for locating insertion points.
    let mut ordinal_of_base: Vec<usize> = vec![usize::MAX; base.len()];
    for (ordinal, base_index) in (0..base.len()).filter(|i| base_taken[*i]).enumerate() {
        ordinal_of_base[base_index] = ordinal;
    }
    let mut inserted_before = 0usize;
    // Ordinal (among current element nodes) of the last
    // placed current sibling, matched or inserted. The
    // trimmed prefix is already placed, in order.
    let mut placed_ordinal: Option<usize> = prefix.checked_sub(1);
    for cur_index in cur_mid {
        let pair = &pair_for_cur[cur_index];
        if let Some(base_index) = pair {
            placed_ordinal = Some(ordinal_of_base[*base_index] + inserted_before);
            continue;
        }
        let node = TriviaNode::Element(TriviaElement::from_xml_node(&cur[cur_index]));
        let positions: Vec<usize> = element
            .children
            .iter()
            .enumerate()
            .filter(|(_, n)| n.as_element().is_some())
            .map(|(index, _)| index)
            .collect();
        if positions.is_empty() {
            // No element siblings: keep a sole whitespace
            // text node as the trailing layout.
            let at = if element.children.len() == 1 && element.children[0].is_whitespace_text() {
                0
            } else {
                element.children.len()
            };
            element.children.insert(at, node);
            placed_ordinal = Some(0);
        } else if let Some(ordinal) = placed_ordinal {
            let anchor = positions[ordinal.min(positions.len() - 1)];
            let at = attached_range(&element.children, anchor).end;
            let indent = indent_pattern(&element.children, anchor);
            match indent {
                Some(ws) => {
                    element.children.insert(at, TriviaNode::Text(ws));
                    element.children.insert(at + 1, node);
                }
                None => element.children.insert(at, node),
            }
            placed_ordinal = Some(ordinal + 1);
        } else {
            // Before the first element, ahead of its attached
            // comments, with the indentation pattern between.
            let anchor = positions[0];
            let at = attached_range(&element.children, anchor).start;
            let indent = indent_pattern(&element.children, anchor);
            element.children.insert(at, node);
            if let Some(ws) = indent {
                element.children.insert(at + 1, TriviaNode::Text(ws));
            }
            placed_ordinal = Some(0);
        }
        inserted_before += 1;
    }
}

/// The whitespace text (containing a newline) that precedes
/// the element at `position`, as an indentation pattern for
/// an inserted sibling.
fn indent_pattern(children: &[TriviaNode], position: usize) -> Option<String> {
    let range = attached_range(children, position);
    children[..range.start]
        .iter()
        .rev()
        .find_map(|node| match node {
            TriviaNode::Text(raw)
                if raw.trim().is_empty() && (raw.contains('\n') || raw.contains('\r')) =>
            {
                Some(raw.clone())
            }
            _ => None,
        })
}

/// Move path: rebuild the child list from per-element
/// segments (each element owns the trivia since the
/// previous element), so attached comments travel with
/// their element. Removed elements' segments keep their
/// comments/PIs/non-whitespace text, parked before the
/// trailing segment; pure indentation of removed segments
/// is dropped with the element.
fn rebuild_children(
    element: &mut TriviaElement,
    base: &[XmlNode],
    cur: &[XmlNode],
    pair_for_cur: &[Option<usize>],
    base_taken: &[bool],
) {
    let old = std::mem::take(&mut element.children);
    // Segment per baseline element + trailing segment.
    let mut segments: Vec<Vec<TriviaNode>> = Vec::with_capacity(base.len());
    let mut elements: Vec<Option<TriviaNode>> = Vec::with_capacity(base.len());
    let mut trailing: Vec<TriviaNode> = Vec::new();
    let mut pending: Vec<TriviaNode> = Vec::new();
    for node in old {
        if node.as_element().is_some() && elements.len() < base.len() {
            segments.push(std::mem::take(&mut pending));
            elements.push(Some(node));
        } else if elements.len() < base.len() {
            pending.push(node);
        } else {
            trailing.push(node);
        }
    }
    while segments.len() < base.len() {
        segments.push(Vec::new());
        elements.push(None);
    }
    trailing.splice(0..0, pending);

    let indent = segments.iter().find_map(|segment| {
        segment.iter().rev().find_map(|node| match node {
            TriviaNode::Text(raw)
                if raw.trim().is_empty() && (raw.contains('\n') || raw.contains('\r')) =>
            {
                Some(raw.clone())
            }
            _ => None,
        })
    });

    let mut out: Vec<TriviaNode> = Vec::new();
    for (cur_index, pair) in pair_for_cur.iter().enumerate() {
        if let Some(base_index) = pair {
            out.append(&mut segments[*base_index]);
            if let Some(node) = elements[*base_index].take() {
                out.push(node);
            }
        } else {
            if let Some(ws) = &indent {
                out.push(TriviaNode::Text(ws.clone()));
            }
            out.push(TriviaNode::Element(TriviaElement::from_xml_node(
                &cur[cur_index],
            )));
        }
    }
    // Removed elements: keep their comments/PIs and any
    // non-whitespace text, in place at the end.
    for (base_index, segment) in segments.iter_mut().enumerate() {
        if !base_taken[base_index] {
            out.extend(segment.drain(..).filter(|node| !node.is_whitespace_text()));
        }
    }
    out.append(&mut trailing);
    element.children = out;
}

#[cfg(test)]
mod tests;
