//! Minimal ordered XML DOM: attribute order preserved, external entities
//! never resolved, BOM sniffing like the Java loaders (UTF-8/16LE/16BE).

use crate::util::escape_xml_into;
use std::fmt::Write as _;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct XmlNode {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
    pub text: String,
}

const LEAD_ATTRS: &[&str] = &["StringName", "Name", "Id", "id", "name"];

impl XmlNode {
    pub fn new(tag: impl Into<String>) -> Self {
        XmlNode {
            tag: tag.into(),
            ..Default::default()
        }
    }
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn set_attr(&mut self, name: &str, value: impl Into<String>) {
        set_attr_in(&mut self.attrs, name, value.into());
    }
    #[must_use]
    pub fn find_deep(&self, tag: &str) -> Option<&XmlNode> {
        if self.tag == tag {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find_deep(tag))
    }
    pub fn find_all_deep<'a>(&'a self, tag: &str, out: &mut Vec<&'a XmlNode>) {
        if self.tag == tag {
            out.push(self);
        }
        for c in &self.children {
            c.find_all_deep(tag, out);
        }
    }

    #[must_use]
    pub fn descendant_count(&self) -> usize {
        self.children
            .iter()
            .map(|child| 1 + child.descendant_count())
            .sum()
    }

    /// Descendant count, stopping once it exceeds `cap` (the
    /// result is then `cap + 1`): "is this tree big?" checks on
    /// huge ClothingMaterial nodes must not walk the whole tree.
    #[must_use]
    pub fn descendant_count_capped(&self, cap: usize) -> usize {
        let mut count = 0usize;
        let mut stack: Vec<&XmlNode> = self.children.iter().collect();
        while let Some(node) = stack.pop() {
            count += 1;
            if count > cap {
                return count;
            }
            stack.extend(node.children.iter());
        }
        count
    }

    fn lead_name(&self) -> &str {
        self.attrs
            .iter()
            .find(|(name, _)| LEAD_ATTRS.contains(&name.as_str()))
            .map_or(self.tag.as_str(), |(_, value)| value.as_str())
    }

    /// Human-readable, bounded one-line summary of a parsed child
    /// element, e.g. `soldier_bergov_5_02`,
    /// `armor_cuman_combat_level_2 (CombatLevel=0.5)` or
    /// `Fur_short (TextureId=121, …) · 27 children · 312 descendants`.
    ///
    /// The `Name`/`Id` attribute is the referenced thing itself, so it
    /// leads bare; other scalar attributes follow as `key=value`.
    /// Small nested nodes are summarised recursively. Large trees
    /// (ClothingMaterial `Material` nodes can contain hundreds of
    /// nested materials) are deliberately *not* expanded: a preview
    /// that inlines the whole tree is unreadable and expensive to
    /// rebuild every frame. The full tree remains available in the
    /// editor / XML copy.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut out = String::new();
        self.summary_into(&mut out);
        out
    }

    /// [`Self::summary`] appended to `out`: detail panes rebuild
    /// one summary per visible node per frame, so the whole
    /// summary (attrs, text, child summaries) is written into a
    /// single buffer instead of a Vec of part Strings.
    fn summary_into(&self, out: &mut String) {
        const MAX_ATTRS: usize = 6;
        const MAX_VALUE_CHARS: usize = 48;
        const MAX_TEXT_CHARS: usize = 80;
        const MAX_SUMMARY_CHARS: usize = 260;
        fn truncate_into(out: &mut String, text: &str, max: usize) {
            // char_indices().nth(max) is the start of char max+1:
            // present only when the text is actually too long, and
            // finding it never scans past max+1 chars.
            match text.char_indices().nth(max) {
                Some((idx, _)) => {
                    out.push_str(&text[..idx]);
                    out.push('…');
                }
                None => out.push_str(text),
            }
        }

        let start = out.len();
        // Attr parts are written after the lead, so collect
        // which attrs show first (indices only, no Strings).
        let mut lead: Option<&str> = None;
        let mut shown: [usize; MAX_ATTRS] = [0; MAX_ATTRS];
        let mut shown_len = 0usize;
        let mut hidden_attrs = 0usize;
        for (i, (name, value)) in self.attrs.iter().enumerate() {
            if name.starts_with('_') {
                continue;
            }
            if lead.is_none() && LEAD_ATTRS.contains(&name.as_str()) {
                lead = Some(value);
            } else if shown_len < MAX_ATTRS {
                shown[shown_len] = i;
                shown_len += 1;
            } else {
                hidden_attrs += 1;
            }
        }
        out.push_str(lead.unwrap_or(&self.tag));
        if shown_len > 0 || hidden_attrs > 0 {
            out.push_str(" (");
            for (n, &i) in shown[..shown_len].iter().enumerate() {
                if n > 0 {
                    out.push_str(", ");
                }
                let (name, value) = &self.attrs[i];
                out.push_str(name);
                out.push('=');
                truncate_into(out, value, MAX_VALUE_CHARS);
            }
            if hidden_attrs > 0 {
                if shown_len > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "+{hidden_attrs} attrs");
            }
            out.push(')');
        }
        let text = self.text.trim();
        if !text.is_empty() {
            out.push_str(": ");
            truncate_into(out, text, MAX_TEXT_CHARS);
        }
        if !self.children.is_empty() {
            let descendants = self.descendant_count();
            if descendants <= 3 {
                for child in &self.children {
                    out.push_str(" [");
                    child.summary_into(out);
                    out.push(']');
                }
            } else {
                let _ = write!(
                    out,
                    " · {} {} · {descendants} descendants: ",
                    self.children.len(),
                    if self.children.len() == 1 {
                        "child"
                    } else {
                        "children"
                    }
                );
                for (n, child) in self.children.iter().take(3).enumerate() {
                    if n > 0 {
                        out.push_str(", ");
                    }
                    truncate_into(out, child.lead_name(), 40);
                }
                if self.children.len() > 3 {
                    out.push_str(", …");
                }
            }
        }
        // Bound this node's segment (a child summary embedded
        // in a parent is bounded the same way).
        if let Some((idx, _)) = out[start..].char_indices().nth(MAX_SUMMARY_CHARS) {
            out.truncate(start + idx);
            out.push('…');
        }
    }

    /// Indented rendering, 2 spaces, leaf `<tag attrs />`.
    /// Attribute values and text are escaped (Java's `XmlNode` did not escape
    /// attributes; that produced broken XML, fixed here).
    #[must_use]
    pub fn render(&self, depth: usize) -> String {
        let mut out = String::new();
        self.render_into(&mut out, depth);
        out
    }

    fn render_into(&self, out: &mut String, depth: usize) {
        XmlWriter::space(out).node(self, depth);
    }
}

#[must_use]
pub fn decode_bytes(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec()).ok();
    }
    let utf16 = |rest: &[u8], from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| from([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes);
    }
    String::from_utf8(bytes.to_vec()).ok()
}

/// Parse one document; `None` on malformed input (callers skip the file,
/// exactly like the Java loaders). DOCTYPE is tolerated but never fetched;
/// entity declarations are not expanded beyond the five XML entities and
/// numeric character references.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<XmlNode> {
    // UTF-8 (the overwhelmingly common case) parses straight from
    // the borrowed bytes; only UTF-16 needs an owned decode. This
    // saves a full copy of every XML file at load.
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return parse_str(std::str::from_utf8(rest).ok()?);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return parse_str(&decode_bytes(bytes)?);
    }
    parse_str(std::str::from_utf8(bytes).ok()?)
}

#[must_use]
pub fn parse_str(text: &str) -> Option<XmlNode> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if stack.is_empty() && root.is_some() {
                    return None; // second root: not one document
                }
                if stack.len() > 256 {
                    return None; // render/clone/drop are recursive
                }
                stack.push(node_from(&e)?);
            }
            Ok(Event::Empty(e)) => {
                if stack.is_empty() && root.is_some() {
                    return None;
                }
                let node = node_from(&e)?;
                attach(&mut stack, &mut root, node);
            }
            Ok(Event::End(_)) => {
                let node = stack.pop()?;
                attach(&mut stack, &mut root, node);
            }
            Ok(Event::Text(e)) => {
                if let Some(top) = stack.last_mut() {
                    top.text
                        .push_str(&e.xml_content(quick_xml::XmlVersion::Implicit1_0));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(top) = stack.last_mut() {
                    // quick-xml splits &lt; etc. into separate events
                    let name: &str = &e;
                    const ENTITIES: &[(&str, char)] = &[
                        ("lt", '<'),
                        ("gt", '>'),
                        ("amp", '&'),
                        ("quot", '"'),
                        ("apos", '\''),
                        ("nbsp", ' '),
                    ];
                    let ch = ENTITIES
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, ch)| *ch)
                        .or_else(|| e.resolve_char_ref().ok().flatten());
                    match ch {
                        Some(ch) => top.text.push(ch),
                        None => {
                            let _ = write!(top.text, "&{name};");
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    stack.is_empty().then_some(root).flatten()
}

/// One shape of the original document that a parse ->
/// serialize round-trip drops or moves. Stage 1 of perfect
/// round-trip: editors surface these before/at save instead
/// of losing them silently; preserving them in the model is
/// the later stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LossyShape {
    Comments(usize),
    ProcessingInstructions(usize),
    Doctype,
    CDataSections(usize),
    /// Non-whitespace text after a child element: the model
    /// keeps one text slot per element, so it moves before
    /// the children (count = elements affected).
    MixedText(usize),
    /// Text whose leading/trailing whitespace is trimmed.
    TextWhitespace(usize),
    /// Text outside the root element, dropped entirely.
    OutsideRootText,
    /// Attribute values with tab/newline, normalized to
    /// spaces by XML attribute normalization.
    AttributeWhitespace(usize),
    /// `&nbsp;`, character references and unknown entities,
    /// normalized to the character / kept literal.
    EntityReferences(usize),
    /// Declaration encoding other than the `us-ascii` the
    /// serializers write.
    DeclarationEncoding(String),
    Bom,
    Utf16,
    Crlf,
}

impl LossyShape {
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            LossyShape::Comments(n) => format!("{n} XML comment(s) dropped"),
            LossyShape::ProcessingInstructions(n) => {
                format!("{n} processing instruction(s) dropped")
            }
            LossyShape::Doctype => "DOCTYPE dropped".to_owned(),
            LossyShape::CDataSections(n) => {
                format!("{n} CDATA section(s) rewritten as escaped text")
            }
            LossyShape::MixedText(n) => {
                format!("text beside child elements in {n} element(s) moves before them")
            }
            LossyShape::TextWhitespace(n) => {
                format!("leading/trailing text whitespace trimmed in {n} place(s)")
            }
            LossyShape::OutsideRootText => "text outside the root element dropped".to_owned(),
            LossyShape::AttributeWhitespace(n) => {
                format!("tab/newline in {n} attribute value(s) normalized to spaces")
            }
            LossyShape::EntityReferences(n) => {
                format!("{n} entity/character reference(s) normalized")
            }
            LossyShape::DeclarationEncoding(enc) => {
                format!("declaration encoding {enc:?} rewritten as \"us-ascii\"")
            }
            LossyShape::Bom => "byte-order mark dropped".to_owned(),
            LossyShape::Utf16 => "UTF-16 rewritten as UTF-8".to_owned(),
            LossyShape::Crlf => "CRLF line endings rewritten as LF".to_owned(),
        }
    }
}

/// Detect every [`LossyShape`] in a document, in a stable
/// order. Event-based (quick-xml), so comment-like text
/// inside CDATA or attribute values never false-positives.
/// Empty for a document the serializers reproduce
/// semantically intact (layout/indentation still normalize).
#[must_use]
pub fn lossy_shapes(bytes: &[u8]) -> Vec<LossyShape> {
    use quick_xml::events::Event;
    let mut out = Vec::new();
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        out.push(LossyShape::Bom);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        out.push(LossyShape::Bom);
        out.push(LossyShape::Utf16);
    }
    let Some(text) = decode_bytes(bytes) else {
        return out;
    };
    if text.contains("\r\n") {
        out.push(LossyShape::Crlf);
    }
    let (mut comments, mut pis, mut doctype, mut cdata) = (0usize, 0usize, false, 0usize);
    let (mut mixed, mut text_ws, mut attr_ws, mut entities) = (0usize, 0usize, 0usize, 0usize);
    let mut outside_root = false;
    let mut declaration_encoding: Option<String> = None;
    // Per open element: child count + whether mixed text was
    // already counted for it.
    let mut stack: Vec<(usize, bool)> = Vec::new();
    let mut reader = quick_xml::Reader::from_str(&text);
    reader.config_mut().trim_text(false);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                count_attr_shapes(&e, &mut attr_ws, &mut entities);
                if let Some(top) = stack.last_mut() {
                    top.0 += 1;
                }
                stack.push((0, false));
            }
            Ok(Event::Empty(e)) => {
                count_attr_shapes(&e, &mut attr_ws, &mut entities);
                if let Some(top) = stack.last_mut() {
                    top.0 += 1;
                }
            }
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(Event::Text(e)) => {
                let content = e.xml_content(quick_xml::XmlVersion::Implicit1_0);
                count_text_shape(
                    &content,
                    &mut stack,
                    &mut mixed,
                    &mut text_ws,
                    &mut outside_root,
                );
            }
            Ok(Event::CData(e)) => {
                cdata += 1;
                count_text_shape(
                    e.as_ref(),
                    &mut stack,
                    &mut mixed,
                    &mut text_ws,
                    &mut outside_root,
                );
            }
            Ok(Event::GeneralRef(e)) => {
                let name: &str = &e;
                if !matches!(name, "lt" | "gt" | "amp" | "quot" | "apos") {
                    entities += 1;
                }
                if stack.is_empty() {
                    outside_root = true;
                } else if let Some(top) = stack.last_mut()
                    && top.0 > 0
                    && !top.1
                {
                    top.1 = true;
                    mixed += 1;
                }
            }
            Ok(Event::Comment(_)) => comments += 1,
            Ok(Event::PI(_)) => pis += 1,
            Ok(Event::DocType(_)) => doctype = true,
            Ok(Event::Decl(e)) => {
                if let Some(Ok(encoding)) = e.encoding() {
                    let encoding = encoding.into_owned();
                    if !encoding.eq_ignore_ascii_case("us-ascii") {
                        declaration_encoding = Some(encoding);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
        }
    }
    if comments > 0 {
        out.push(LossyShape::Comments(comments));
    }
    if pis > 0 {
        out.push(LossyShape::ProcessingInstructions(pis));
    }
    if doctype {
        out.push(LossyShape::Doctype);
    }
    if cdata > 0 {
        out.push(LossyShape::CDataSections(cdata));
    }
    if mixed > 0 {
        out.push(LossyShape::MixedText(mixed));
    }
    if text_ws > 0 {
        out.push(LossyShape::TextWhitespace(text_ws));
    }
    if outside_root {
        out.push(LossyShape::OutsideRootText);
    }
    if attr_ws > 0 {
        out.push(LossyShape::AttributeWhitespace(attr_ws));
    }
    if entities > 0 {
        out.push(LossyShape::EntityReferences(entities));
    }
    if let Some(encoding) = declaration_encoding {
        out.push(LossyShape::DeclarationEncoding(encoding));
    }
    out
}

fn count_text_shape(
    content: &str,
    stack: &mut [(usize, bool)],
    mixed: &mut usize,
    text_ws: &mut usize,
    outside_root: &mut bool,
) {
    if content.trim().is_empty() {
        return; // indentation: not content
    }
    if content != content.trim() {
        *text_ws += 1;
    }
    match stack.last_mut() {
        None => *outside_root = true,
        Some(top) if top.0 > 0 && !top.1 => {
            top.1 = true;
            *mixed += 1;
        }
        Some(_) => {}
    }
}

fn count_attr_shapes(e: &quick_xml::events::BytesStart, attr_ws: &mut usize, entities: &mut usize) {
    // Duplicate attributes fail the parse outright, so they
    // are not a lossy shape.
    for attr in e.attributes().flatten() {
        if attr.value.contains(['\t', '\n', '\r']) {
            *attr_ws += 1;
        }
        if attr.value.contains("&#") || attr.value.contains("&nbsp;") {
            *entities += 1;
        }
    }
}

/// [`lossy_shapes`] as editor warning strings.
#[must_use]
pub fn lossy_warnings(bytes: &[u8]) -> Vec<String> {
    lossy_shapes(bytes)
        .iter()
        .map(LossyShape::describe)
        .collect()
}

/// Unknown subtrees keep structure/attrs/text; whitespace-only
/// text is indentation, dropping it makes round-trip an identity.
pub(crate) fn clean_node(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: node.tag.clone(),
        attrs: node.attrs.clone(),
        children: node.children.iter().map(clean_node).collect(),
        text: node.text.trim().to_owned(),
    }
}

/// Whether the text carries an `<?xml …?>` declaration
/// (BOM/leading whitespace tolerated): typed serializers
/// re-emit the declaration iff the source had one.
pub(crate) fn has_declaration(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("<?xml")
}

pub(crate) fn attr_in<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

pub(crate) fn set_attr_in(attrs: &mut Vec<(String, String)>, name: &str, value: String) {
    match attrs.iter_mut().find(|(n, _)| n == name) {
        Some(slot) => slot.1 = value,
        None => attrs.push((name.to_owned(), value)),
    }
}

fn attach(stack: &mut [XmlNode], root: &mut Option<XmlNode>, node: XmlNode) {
    if let Some(top) = stack.last_mut() {
        top.children.push(node);
    } else if root.is_none() {
        *root = Some(node);
    }
}

fn node_from(e: &quick_xml::events::BytesStart) -> Option<XmlNode> {
    let mut node = XmlNode::new(e.name().as_ref().to_owned());
    // Rough attribute count from the raw tag (`=` per attribute,
    // plus any inside values): avoids Vec regrowth on wide rows.
    node.attrs
        .reserve(e.bytes().filter(|b| *b == b'=').count().min(64));
    for attr in e.attributes() {
        let attr = attr.ok()?;
        let name = attr.key.as_ref().to_owned();
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()?
            .into_owned();
        node.attrs.push((name, value));
    }
    Some(node)
}

/// Tab-indented rendering matching the vanilla files, shared by
/// the `.mtl`/`.adb` typed serializers and the generic formats
/// (`mixed_text` keeps text beside children; formats' historical
/// renderer drops it, preserved here per caller).
pub(crate) fn render_node_tab(node: &XmlNode, depth: usize, out: &mut String, mixed_text: bool) {
    XmlWriter::tab(out, mixed_text).node(node, depth);
}

/// Streaming XML renderer shared by the tab (`.mtl`/`.adb`/
/// formats) and 2-space (STORM/item) layouts, and by the
/// typed serializers, which render their structs directly
/// through [`Self::element`] instead of deep-cloning a whole
/// `XmlNode` tree first (that cloned every tag/attribute
/// string: ~84% of `AnimDb::serialize` time on a synthetic
/// 6.5k-fragment database).
pub(crate) struct XmlWriter<'a> {
    out: &'a mut String,
    indent: &'static str,
    mixed_text: bool,
    skip_underscore_attrs: bool,
}

impl<'a> XmlWriter<'a> {
    pub(crate) const fn tab(out: &'a mut String, mixed_text: bool) -> Self {
        XmlWriter {
            out,
            indent: "\t",
            mixed_text,
            skip_underscore_attrs: false,
        }
    }

    pub(crate) const fn space(out: &'a mut String) -> Self {
        XmlWriter {
            out,
            indent: "  ",
            // The 2-space renderer always kept text beside
            // children and hid `_`-prefixed internal attrs.
            mixed_text: true,
            skip_underscore_attrs: true,
        }
    }

    pub(crate) fn newline(&mut self) {
        self.out.push('\n');
    }

    pub(crate) fn node(&mut self, node: &XmlNode, depth: usize) {
        self.element(
            depth,
            &node.tag,
            node.attrs.iter().map(|(n, v)| (n.as_str(), v.as_str())),
            &node.text,
            !node.children.is_empty(),
            |w| {
                for child in &node.children {
                    w.node(child, depth + 1);
                    w.newline();
                }
            },
        );
    }

    pub(crate) fn nodes(&mut self, nodes: &[XmlNode], depth: usize) {
        for node in nodes {
            self.node(node, depth);
            self.newline();
        }
    }

    /// One element: attributes borrowed, children rendered by
    /// the closure at `depth + 1` (each followed by
    /// [`Self::newline`], as [`Self::nodes`] does). Leaf
    /// (`has_children == false`, blank text) self-closes.
    pub(crate) fn element<'b>(
        &mut self,
        depth: usize,
        tag: &str,
        attrs: impl IntoIterator<Item = (&'b str, &'b str)>,
        text: &str,
        has_children: bool,
        children: impl FnOnce(&mut Self),
    ) {
        for _ in 0..depth {
            self.out.push_str(self.indent);
        }
        self.out.push('<');
        self.out.push_str(tag);
        for (name, value) in attrs {
            if self.skip_underscore_attrs && name.starts_with('_') {
                continue;
            }
            self.out.push(' ');
            self.out.push_str(name);
            self.out.push_str("=\"");
            escape_xml_into(self.out, value);
            self.out.push('"');
        }
        let text = text.trim();
        if !has_children && text.is_empty() {
            self.out.push_str(" />");
            return;
        }
        self.out.push('>');
        if has_children {
            self.out.push('\n');
            if self.mixed_text && !text.is_empty() {
                for _ in 0..=depth {
                    self.out.push_str(self.indent);
                }
                escape_xml_into(self.out, text);
                self.out.push('\n');
            }
            children(self);
            for _ in 0..depth {
                self.out.push_str(self.indent);
            }
        } else {
            escape_xml_into(self.out, text);
        }
        self.out.push_str("</");
        self.out.push_str(tag);
        self.out.push('>');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_render() {
        let doc = parse_str("<?xml version=\"1.0\"?><!DOCTYPE storm SYSTEM \"storm.dtd\"><a x=\"1&amp;2\"><b>hi &lt;there&gt;</b><c/></a>").unwrap();
        assert_eq!(doc.attr("x"), Some("1&2"));
        assert_eq!(doc.children[0].tag, "b");
        assert_eq!(doc.children[0].text, "hi <there>");
        let out = doc.render(0);
        assert!(out.contains("<c />"), "{out}");
        assert!(parse_str("<a><b></a>").is_none());
        assert!(parse_str("not xml").is_none());
        assert!(
            parse_str("<a/><b/>").is_none(),
            "second root dropped silently"
        );
        assert!(parse_str("<a></a><b></b>").is_none());
    }

    #[test]
    fn lossy_shapes_detects_what_reserialize_drops() {
        // Clean canonical document: nothing lossy.
        assert!(lossy_shapes(
            b"<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<a x=\"1\">\n\t<b>hi</b>\n</a>\n"
        )
        .is_empty());
        // Comment-like text inside CDATA/attributes is not a
        // comment (event-based, no substring false positives),
        // but the CDATA itself is a shape.
        let shapes = lossy_shapes(b"<a x=\"<!--\"><![CDATA[<!-- not a comment -->]]></a>");
        assert_eq!(shapes, [LossyShape::CDataSections(1)]);
        let doc = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!DOCTYPE a>\r\n<!-- c --><?pi x?>\r\n<a x=\"1\tx\">lead<b/>tail &nbsp; &#65;</a>";
        let shapes = lossy_shapes(doc.as_bytes());
        for expected in [
            LossyShape::Crlf,
            LossyShape::Comments(1),
            LossyShape::ProcessingInstructions(1),
            LossyShape::Doctype,
            LossyShape::MixedText(1),
            LossyShape::AttributeWhitespace(1),
            LossyShape::EntityReferences(2),
            LossyShape::DeclarationEncoding("utf-8".to_owned()),
        ] {
            assert!(shapes.contains(&expected), "{expected:?} in {shapes:?}");
        }
        // BOM + UTF-16.
        let mut bytes = vec![0xFF, 0xFE];
        for u in "<a/>".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(lossy_shapes(&bytes), [LossyShape::Bom, LossyShape::Utf16]);
        // Whitespace-trimmed text and outside-root text.
        let shapes = lossy_shapes(b"junk<a> hi </a>");
        assert!(shapes.contains(&LossyShape::OutsideRootText), "{shapes:?}");
        assert!(
            shapes.contains(&LossyShape::TextWhitespace(1)),
            "{shapes:?}"
        );
    }

    #[test]
    fn bom_utf16() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "<a/>".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse(&bytes).unwrap().tag, "a");
    }
    #[test]
    fn summary_is_bounded_for_huge_nested_materials() {
        fn material(name: &str, children: Vec<XmlNode>) -> XmlNode {
            let mut node = XmlNode::new("Material");
            node.set_attr("Name", name);
            node.set_attr("TextureId", "121");
            node.set_attr("Specular", "#8E8E8E");
            node.set_attr("GrimeDiffuse", "#332F2F");
            node.set_attr("GrimeGloss", "0.65");
            node.set_attr("ScratchTextureId", "14");
            node.set_attr("ScratchSaturation", "0");
            node.set_attr("ScratchBrightness", "1.03");
            node.children = children;
            node
        }
        // ClothingMaterial-shaped: one Material with many nested
        // Materials, each with their own nested markings.
        let children: Vec<XmlNode> = (0..27)
            .map(|i| {
                material(
                    &format!("coat_{i}"),
                    (0..4)
                        .map(|j| material(&format!("coat_{i}_marking_{j}"), Vec::new()))
                        .collect(),
                )
            })
            .collect();
        let root = material("Fur_short", children);
        assert_eq!(root.descendant_count(), 27 + 27 * 4);
        let summary = root.summary();
        assert!(summary.chars().count() <= 261, "{summary}");
        assert!(summary.starts_with("Fur_short (TextureId=121"), "{summary}");
        assert!(summary.contains("+1 attrs"), "{summary}");
        assert!(summary.contains("27 children"), "{summary}");
        assert!(summary.contains("135 descendants"), "{summary}");
        assert!(summary.contains("coat_0, coat_1, coat_2, …"), "{summary}");
        assert!(!summary.contains("coat_26"), "{summary}");
        assert!(!summary.contains("marking"), "{summary}");
    }

    #[test]
    fn summary_keeps_small_nodes_readable() {
        let mut leaf = XmlNode::new("PresetItem");
        leaf.set_attr("Name", "longswordTraining");
        leaf.set_attr("Amount", "1");
        assert_eq!(leaf.summary(), "longswordTraining (Amount=1)");

        let mut parent = XmlNode::new("Material");
        parent.set_attr("Name", "Fur_dog_black");
        parent.children = vec![leaf];
        assert_eq!(
            parent.summary(),
            "Fur_dog_black [longswordTraining (Amount=1)]"
        );
    }
}
