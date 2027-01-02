//! Minimal ordered XML DOM: attribute order preserved, external entities
//! never resolved, BOM sniffing like the Java loaders (UTF-8/16LE/16BE).

pub mod trivia;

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
        let mut out = String::with_capacity(render_estimate(self));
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
    parse_str_impl(text, false, None).ok()
}

/// A parse failure with a human message and 1-based
/// line/column, for text editors that must show *where*
/// the XML broke instead of a bare "does not parse".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlParseError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for XmlParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for XmlParseError {}

impl XmlParseError {
    /// Error pointing at the root element's start tag.
    #[must_use]
    pub fn at_root(text: &str, message: String) -> Self {
        let at = text.find('<').unwrap_or(0);
        parse_error(text, at, message)
    }
}

/// Warnings a text editor shows live for shapes the typed
/// model drops/moves on the way back to form (comments,
/// PIs, mixed text, …). BOM/CRLF are excluded: the editor
/// buffer is LF text, pasting CRLF is not a loss to warn
/// about per keystroke.
#[must_use]
pub fn text_edit_warnings(text: &str) -> Vec<String> {
    lossy_shapes(text.as_bytes())
        .into_iter()
        .filter(|shape| !matches!(shape, LossyShape::Bom | LossyShape::Crlf))
        .map(|shape| shape.describe())
        .collect()
}

/// Warning when the root carries direct text the row/file
/// model has no slot for (it would vanish on switch back).
#[must_use]
pub fn root_text_warning(root: &XmlNode) -> Option<String> {
    (!root.text.trim().is_empty()).then(|| {
        format!(
            "text directly inside <{}> is not part of the model and will be dropped",
            root.tag
        )
    })
}

/// Text-editor parse shared by the typed documents: detailed
/// errors, wrong root named (`expected`), lossy shapes and root
/// text as warnings. `from_root` declines (`None`) a wrong root.
pub fn parse_typed_detailed<T>(
    text: &str,
    expected: &str,
    from_root: impl FnOnce(&XmlNode) -> Option<T>,
) -> Result<(T, Vec<String>), XmlParseError> {
    let (root, shapes) = parse_str_detailed_lossy(text)?;
    let value = from_root(&root).ok_or_else(|| {
        XmlParseError::at_root(
            text,
            format!("expected root element <{expected}>, found <{}>", root.tag),
        )
    })?;
    let mut warnings: Vec<String> = shapes
        .iter()
        .filter(|shape| !matches!(shape, LossyShape::Bom | LossyShape::Crlf))
        .map(LossyShape::describe)
        .collect();
    warnings.extend(root_text_warning(&root));
    Ok((value, warnings))
}

/// [`parse_typed_detailed`] for a typed model that
/// consumes the DOM (`from_root_owned`): building the
/// model out of a borrowed root cloned every tag,
/// attribute and unknown subtree the parser had just
/// allocated.
pub fn parse_typed_detailed_owned<T>(
    text: &str,
    expected: &str,
    from_root_owned: impl FnOnce(XmlNode) -> Option<T>,
) -> Result<(T, Vec<String>), XmlParseError> {
    let (root, shapes) = parse_str_detailed_lossy(text)?;
    let root_tag = root.tag.clone();
    let root_warning = root_text_warning(&root);
    let value = from_root_owned(root).ok_or_else(|| {
        XmlParseError::at_root(
            text,
            format!("expected root element <{expected}>, found <{root_tag}>"),
        )
    })?;
    let mut warnings: Vec<String> = shapes
        .iter()
        .filter(|shape| !matches!(shape, LossyShape::Bom | LossyShape::Crlf))
        .map(LossyShape::describe)
        .collect();
    warnings.extend(root_warning);
    Ok((value, warnings))
}

fn line_col(text: &str, byte_pos: usize) -> (usize, usize) {
    let mut end = byte_pos.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(1, |last| last.chars().count() + 1);
    (line, column)
}

fn parse_error(text: &str, byte_pos: usize, message: String) -> XmlParseError {
    let (line, column) = line_col(text, byte_pos);
    XmlParseError {
        message,
        line,
        column,
    }
}

/// Strict variant of [`parse_str`] for hand-edited text:
/// same tree, but failures carry line/column and shapes
/// the forgiving loader tolerates (text outside the root,
/// a second root, mismatched close tags) are errors —
/// in an editor those are the user's typo, not data to
/// silently drop.
pub fn parse_str_detailed(text: &str) -> Result<XmlNode, XmlParseError> {
    parse_str_impl(text, true, None)
}

/// [`parse_str_detailed`] plus the document's lossy
/// shapes, collected in the same event pass: the text
/// editors reparse per keystroke, and a second
/// `lossy_shapes` pass over the whole document was a
/// quarter of that cost. On success the shapes equal
/// `lossy_shapes(text.as_bytes())` exactly (pinned by
/// test); on failure there are no shapes to warn about.
pub fn parse_str_detailed_lossy(text: &str) -> Result<(XmlNode, Vec<LossyShape>), XmlParseError> {
    let mut collector = LossyCollector::default();
    let root = parse_str_impl(text, true, Some(&mut collector))?;
    let mut prefix = Vec::new();
    if text.starts_with('\u{feff}') {
        prefix.push(LossyShape::Bom);
    }
    if text.contains("\r\n") {
        prefix.push(LossyShape::Crlf);
    }
    Ok((root, collector.finish(prefix)))
}

/// Parse an XML fragment: a sequence of sibling elements
/// with no single root (two table rows pasted into the
/// merge editor). A lone element parses as a one-element
/// fragment too. Bare text between elements is an error
/// naming itself, never silently dropped.
pub fn parse_fragment(text: &str) -> Result<Vec<XmlNode>, XmlParseError> {
    const OPEN: &str = "<modforge-fragment>";
    let wrapped = format!("{OPEN}{text}</modforge-fragment>");
    let root = parse_str_detailed(&wrapped).map_err(|mut e| {
        if e.line == 1 {
            e.column = e.column.saturating_sub(OPEN.len()).max(1);
        }
        e
    })?;
    if !root.text.trim().is_empty() {
        return Err(XmlParseError::at_root(
            text,
            format!(
                "text {:?} outside any element: expected sibling elements only",
                root.text.trim()
            ),
        ));
    }
    if root.children.is_empty() {
        return Err(XmlParseError::at_root(
            text,
            "no elements: expected at least one row element".to_owned(),
        ));
    }
    Ok(root.children)
}

fn parse_str_impl(
    text: &str,
    strict: bool,
    mut lossy: Option<&mut LossyCollector>,
) -> Result<XmlNode, XmlParseError> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let pos = |reader: &quick_xml::Reader<&[u8]>| {
        usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX)
    };
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.start(&e);
                }
                if stack.is_empty() && root.is_some() {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        format!(
                            "second root element <{}>: expected exactly one root",
                            e.name().as_ref()
                        ),
                    ));
                }
                if stack.len() > 256 {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        "element nesting deeper than 256 levels".to_owned(),
                    ));
                }
                let node =
                    node_from_detailed(&e).map_err(|m| parse_error(text, pos(&reader), m))?;
                stack.push(node);
            }
            Ok(Event::Empty(e)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.empty(&e);
                }
                if stack.is_empty() && root.is_some() {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        format!(
                            "second root element <{}>: expected exactly one root",
                            e.name().as_ref()
                        ),
                    ));
                }
                let node =
                    node_from_detailed(&e).map_err(|m| parse_error(text, pos(&reader), m))?;
                attach(&mut stack, &mut root, node);
            }
            Ok(Event::End(e)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.end();
                }
                let Some(node) = stack.pop() else {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        format!("closing tag </{}> with no open element", e.name().as_ref()),
                    ));
                };
                if strict && node.tag != e.name().as_ref() {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        format!(
                            "mismatched closing tag </{}>: expected </{}>",
                            e.name().as_ref(),
                            node.tag
                        ),
                    ));
                }
                attach(&mut stack, &mut root, node);
            }
            Ok(Event::Text(e)) => {
                let content = e.xml_content(quick_xml::XmlVersion::Implicit1_0);
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.text(&content);
                }
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&content);
                } else if strict && !content.trim().is_empty() {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        "text outside the root element".to_owned(),
                    ));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                // quick-xml splits &lt; etc. into separate events
                let name: &str = &e;
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.general_ref(name);
                }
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
                if let Some(top) = stack.last_mut() {
                    match ch {
                        Some(ch) => top.text.push(ch),
                        None => {
                            let _ = write!(top.text, "&{name};");
                        }
                    }
                } else if strict {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        "text outside the root element".to_owned(),
                    ));
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.cdata(e.as_ref());
                }
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(e.as_ref());
                } else if strict && !e.as_ref().trim().is_empty() {
                    return Err(parse_error(
                        text,
                        pos(&reader),
                        "text outside the root element".to_owned(),
                    ));
                }
            }
            Ok(Event::Comment(_)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.comments += 1;
                }
            }
            Ok(Event::PI(_)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.pis += 1;
                }
            }
            Ok(Event::DocType(_)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.doctype = true;
                }
            }
            Ok(Event::Decl(e)) => {
                if let Some(collector) = lossy.as_deref_mut() {
                    collector.decl(&e);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                let at = usize::try_from(reader.error_position()).unwrap_or(usize::MAX);
                return Err(parse_error(text, at, e.to_string()));
            }
        }
    }
    if let Some(open) = stack.last() {
        return Err(parse_error(
            text,
            text.len(),
            format!("unclosed element <{}>: missing </{}>", open.tag, open.tag),
        ));
    }
    root.ok_or_else(|| {
        parse_error(
            text,
            0,
            "empty document: expected one root element".to_owned(),
        )
    })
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

/// Lossy-shape counters fed event by event: one home for
/// the standalone scan ([`lossy_shapes`]) and the fused
/// parse pass ([`parse_str_detailed_lossy`]), so the two
/// can never disagree about a shape.
#[derive(Default)]
struct LossyCollector {
    comments: usize,
    pis: usize,
    doctype: bool,
    cdata: usize,
    mixed: usize,
    text_ws: usize,
    attr_ws: usize,
    entities: usize,
    outside_root: bool,
    declaration_encoding: Option<String>,
    // Per open element: child count + whether mixed text
    // was already counted for it.
    stack: Vec<(usize, bool)>,
}

impl LossyCollector {
    fn start(&mut self, e: &quick_xml::events::BytesStart) {
        count_attr_shapes(e, &mut self.attr_ws, &mut self.entities);
        if let Some(top) = self.stack.last_mut() {
            top.0 += 1;
        }
        self.stack.push((0, false));
    }
    fn empty(&mut self, e: &quick_xml::events::BytesStart) {
        count_attr_shapes(e, &mut self.attr_ws, &mut self.entities);
        if let Some(top) = self.stack.last_mut() {
            top.0 += 1;
        }
    }
    fn end(&mut self) {
        self.stack.pop();
    }
    fn text(&mut self, content: &str) {
        if content.trim().is_empty() {
            return; // indentation: not content
        }
        if content != content.trim() {
            self.text_ws += 1;
        }
        match self.stack.last_mut() {
            None => self.outside_root = true,
            Some(top) if top.0 > 0 && !top.1 => {
                top.1 = true;
                self.mixed += 1;
            }
            Some(_) => {}
        }
    }
    fn cdata(&mut self, content: &str) {
        self.cdata += 1;
        self.text(content);
    }
    fn general_ref(&mut self, name: &str) {
        if !matches!(name, "lt" | "gt" | "amp" | "quot" | "apos") {
            self.entities += 1;
        }
        if self.stack.is_empty() {
            self.outside_root = true;
        } else if let Some(top) = self.stack.last_mut()
            && top.0 > 0
            && !top.1
        {
            top.1 = true;
            self.mixed += 1;
        }
    }
    fn decl(&mut self, e: &quick_xml::events::BytesDecl) {
        if let Some(Ok(encoding)) = e.encoding() {
            let encoding = encoding.into_owned();
            if !encoding.eq_ignore_ascii_case("us-ascii") {
                self.declaration_encoding = Some(encoding);
            }
        }
    }
    fn finish(self, mut out: Vec<LossyShape>) -> Vec<LossyShape> {
        if self.comments > 0 {
            out.push(LossyShape::Comments(self.comments));
        }
        if self.pis > 0 {
            out.push(LossyShape::ProcessingInstructions(self.pis));
        }
        if self.doctype {
            out.push(LossyShape::Doctype);
        }
        if self.cdata > 0 {
            out.push(LossyShape::CDataSections(self.cdata));
        }
        if self.mixed > 0 {
            out.push(LossyShape::MixedText(self.mixed));
        }
        if self.text_ws > 0 {
            out.push(LossyShape::TextWhitespace(self.text_ws));
        }
        if self.outside_root {
            out.push(LossyShape::OutsideRootText);
        }
        if self.attr_ws > 0 {
            out.push(LossyShape::AttributeWhitespace(self.attr_ws));
        }
        if self.entities > 0 {
            out.push(LossyShape::EntityReferences(self.entities));
        }
        if let Some(encoding) = self.declaration_encoding {
            out.push(LossyShape::DeclarationEncoding(encoding));
        }
        out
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
    let mut collector = LossyCollector::default();
    let mut reader = quick_xml::Reader::from_str(&text);
    reader.config_mut().trim_text(false);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => collector.start(&e),
            Ok(Event::Empty(e)) => collector.empty(&e),
            Ok(Event::End(_)) => collector.end(),
            Ok(Event::Text(e)) => {
                collector.text(&e.xml_content(quick_xml::XmlVersion::Implicit1_0));
            }
            Ok(Event::CData(e)) => collector.cdata(e.as_ref()),
            Ok(Event::GeneralRef(e)) => collector.general_ref(&e),
            Ok(Event::Comment(_)) => collector.comments += 1,
            Ok(Event::PI(_)) => collector.pis += 1,
            Ok(Event::DocType(_)) => collector.doctype = true,
            Ok(Event::Decl(e)) => collector.decl(&e),
            Ok(Event::Eof) | Err(_) => break,
        }
    }
    collector.finish(out)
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
pub fn clean_node(node: &XmlNode) -> XmlNode {
    XmlNode {
        tag: node.tag.clone(),
        attrs: node.attrs.clone(),
        children: node.children.iter().map(clean_node).collect(),
        text: node.text.trim().to_owned(),
    }
}

/// [`clean_node`] consuming the tree: unknown subtrees
/// move into the typed model instead of cloning.
pub fn clean_node_owned(mut node: XmlNode) -> XmlNode {
    node.text = node.text.trim().to_owned();
    node.children = node.children.into_iter().map(clean_node_owned).collect();
    node
}

/// Whether the text carries an `<?xml …?>` declaration
/// (BOM/leading whitespace tolerated): typed serializers
/// re-emit the declaration iff the source had one.
pub(crate) fn has_declaration(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("<?xml")
}

/// Rough rendered size of a node tree, for reserving the
/// serialize buffer once instead of regrowing it (escape
/// expansion and indentation make this an estimate, not
/// exact; saturating so a huge tree cannot overflow).
pub(crate) fn render_estimate(node: &XmlNode) -> usize {
    let mut size = 32usize
        .saturating_add(node.tag.len().saturating_mul(2))
        .saturating_add(node.text.len());
    for (name, value) in &node.attrs {
        size = size
            .saturating_add(name.len())
            .saturating_add(value.len())
            .saturating_add(4);
    }
    for child in &node.children {
        size = size.saturating_add(render_estimate(child));
    }
    size
}

/// Rough rendered size of an attribute list.
pub(crate) fn attrs_estimate(attrs: &[(String, String)]) -> usize {
    attrs
        .iter()
        .map(|(n, v)| n.len().saturating_add(v.len()).saturating_add(4))
        .fold(0usize, usize::saturating_add)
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

fn node_from_detailed(e: &quick_xml::events::BytesStart) -> Result<XmlNode, String> {
    let mut node = XmlNode::new(e.name().as_ref().to_owned());
    // Rough attribute count from the raw tag (`=` per attribute,
    // plus any inside values): avoids Vec regrowth on wide rows.
    node.attrs
        .reserve(e.bytes().filter(|b| *b == b'=').count().min(64));
    for attr in e.attributes().with_checks(false) {
        let attr = attr.map_err(|err| {
            let err = err
                .to_string()
                .replace("duplicated attribute", "duplicate attribute");
            format!("bad attribute on <{}>: {err}", node.tag)
        })?;
        let name = attr.key.as_ref().to_owned();
        if node.attrs.iter().any(|(n, _)| *n == name) {
            return Err(format!("duplicate attribute `{name}` on <{}>", node.tag));
        }
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|err| format!("bad value for attribute `{name}`: {err}"))?
            .into_owned();
        node.attrs.push((name, value));
    }
    Ok(node)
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
mod tests;
