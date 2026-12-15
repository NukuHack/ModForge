//! Minimal ordered XML DOM: attribute order preserved, external entities
//! never resolved, BOM sniffing like the Java loaders (UTF-8/16LE/16BE).

use crate::util::escape_xml;
use std::fmt::Write as _;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct XmlNode {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
    pub text: String,
}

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
        if let Some(slot) = self.attrs.iter_mut().find(|(n, _)| n == name) {
            slot.1 = value.into();
        } else {
            self.attrs.push((name.to_owned(), value.into()));
        }
    }
    #[must_use]
    pub fn child(&self, tag: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.tag == tag)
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

    /// Human-readable one-line summary of a parsed child element, e.g.
    /// `soldier_bergov_5_02`, `armor_cuman_combat_level_2 (CombatLevel=0.5)`
    /// or `longswordTraining (Amount=1)`. The `Name`/`Id` attribute is the
    /// referenced thing itself, so it leads bare; the rest follow as
    /// `key=value`. Nested children are summarised recursively.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut lead: Option<&str> = None;
        for (n, v) in &self.attrs {
            if n.starts_with('_') {
                continue;
            }
            if lead.is_none() && matches!(n.as_str(), "Name" | "Id" | "id" | "name") {
                lead = Some(v);
            } else {
                parts.push(format!("{n}={v}"));
            }
        }
        let mut out = lead.map_or_else(|| self.tag.clone(), str::to_owned);
        if !parts.is_empty() {
            let _ = write!(out, " ({})", parts.join(", "));
        }
        let text = self.text.trim();
        if !text.is_empty() {
            let _ = write!(out, ": {text}");
        }
        for child in &self.children {
            let _ = write!(out, " [{}: {}]", child.tag, child.summary());
        }
        out
    }

    /// Indented rendering, 2 spaces, leaf `<tag attrs />`.
    /// Attribute values and text are escaped (Java's `XmlNode` did not escape
    /// attributes; that produced broken XML, fixed here).
    #[must_use]
    pub fn render(&self, depth: usize) -> String {
        let indent = "  ".repeat(depth);
        let mut attrs = String::new();
        for (n, v) in &self.attrs {
            if n.starts_with('_') {
                continue;
            }
            let _ = write!(attrs, " {n}=\"{}\"", escape_xml(v));
        }
        let text = self.text.trim();
        if self.children.is_empty() && text.is_empty() {
            return format!("{indent}<{}{attrs} />", self.tag);
        }
        if self.children.is_empty() {
            return format!(
                "{indent}<{}{attrs}>{}</{}>",
                self.tag,
                escape_xml(text),
                self.tag
            );
        }
        let mut out = format!("{indent}<{}{attrs}>\n", self.tag);
        if !text.is_empty() {
            let _ = writeln!(out, "{}  {}", indent, escape_xml(text));
        }
        for c in &self.children {
            out.push_str(&c.render(depth + 1));
            out.push('\n');
        }
        let _ = write!(out, "{indent}</{}>", self.tag);
        out
    }
}

#[must_use]
pub fn decode_bytes(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec()).ok();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    String::from_utf8(bytes.to_vec()).ok()
}

/// Parse one document; `None` on malformed input (callers skip the file,
/// exactly like the Java loaders). DOCTYPE is tolerated but never fetched;
/// entity declarations are not expanded beyond the five XML entities and
/// numeric character references.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<XmlNode> {
    let text = decode_bytes(bytes)?;
    parse_str(&text)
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
                if stack.len() > 256 {
                    return None; // render/clone/drop are recursive
                }
                stack.push(node_from(&e)?);
            }
            Ok(Event::Empty(e)) => {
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
                    match name {
                        "lt" => top.text.push('<'),
                        "gt" => top.text.push('>'),
                        "amp" => top.text.push('&'),
                        "quot" => top.text.push('"'),
                        "apos" => top.text.push('\''),
                        "nbsp" => top.text.push(' '),
                        _ => match e.resolve_char_ref() {
                            Ok(Some(ch)) => top.text.push(ch),
                            _ => {
                                let _ = write!(top.text, "&{name};");
                            }
                        },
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
    if stack.is_empty() {
        root
    } else {
        None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_render() {
        let doc = parse_str("<?xml version=\"1.0\"?><!DOCTYPE storm SYSTEM \"storm.dtd\"><a x=\"1&amp;2\"><b>hi &lt;there&gt;</b><c/></a>").unwrap();
        assert_eq!(doc.attr("x"), Some("1&2"));
        assert_eq!(doc.child("b").unwrap().text, "hi <there>");
        let out = doc.render(0);
        assert!(out.contains("<c />"), "{out}");
        assert!(parse_str("<a><b></a>").is_none());
        assert!(parse_str("not xml").is_none());
    }

    #[test]
    fn bom_utf16() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "<a/>".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse(&bytes).unwrap().tag, "a");
    }
}
