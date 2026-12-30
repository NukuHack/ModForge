//! Raw-token JSON tree (round-trip stage 5): ordered
//! keys, trailing commas, number/string spelling and
//! layout preserved; an edited model diff-syncs into a
//! clone of the original and verifies by reparse, like
//! the XML trivia tree. Duplicate object keys refuse
//! the backing (the serde model keeps only the last, so
//! the raw tree would account for more than the model):
//! canonical serialization is the named fallback.

use crate::xml::trivia::TriviaEncoding;
use serde_json::Value;
use std::collections::HashSet;

const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 256;
const MAX_JSON_NODES: usize = 4_000_000;

#[derive(Debug, Clone)]
enum RawValue {
    Scalar(String),
    Array {
        elements: Vec<RawElement>,
        trailing_ws: String,
        trailing_comma: bool,
    },
    Object {
        members: Vec<RawMember>,
        trailing_ws: String,
        trailing_comma: bool,
    },
}

#[derive(Debug, Clone)]
struct RawElement {
    before: String,
    value: RawValue,
    after: String,
}

#[derive(Debug, Clone)]
struct RawMember {
    before: String,
    key_raw: String,
    key: String,
    before_colon: String,
    after_colon: String,
    value: RawValue,
    after: String,
}

#[derive(Debug, Clone)]
struct RawDoc {
    leading: String,
    root: RawValue,
    trailing: String,
    encoding: TriviaEncoding,
    bom: bool,
}

impl RawDoc {
    fn render(&self) -> String {
        let mut out = String::new();
        if self.bom && self.encoding == TriviaEncoding::Utf8 {
            out.push('\u{feff}');
        }
        out.push_str(&self.leading);
        render_value(&self.root, &mut out);
        out.push_str(&self.trailing);
        out
    }
    fn encode(&self, text: &str) -> Vec<u8> {
        match self.encoding {
            TriviaEncoding::Utf8 => text.as_bytes().to_vec(),
            TriviaEncoding::Utf16Le | TriviaEncoding::Utf16Be => {
                let mut out = Vec::with_capacity(text.len() * 2 + 2);
                if self.bom {
                    out.extend_from_slice(match self.encoding {
                        TriviaEncoding::Utf16Le => &[0xFF, 0xFE],
                        _ => &[0xFE, 0xFF],
                    });
                }
                for unit in text.encode_utf16() {
                    out.extend_from_slice(&match self.encoding {
                        TriviaEncoding::Utf16Le => unit.to_le_bytes(),
                        _ => unit.to_be_bytes(),
                    });
                }
                out
            }
        }
    }
}

fn render_value(value: &RawValue, out: &mut String) {
    match value {
        RawValue::Scalar(raw) => out.push_str(raw),
        RawValue::Array {
            elements,
            trailing_ws,
            trailing_comma,
        } => {
            out.push('[');
            for (i, element) in elements.iter().enumerate() {
                out.push_str(&element.before);
                render_value(&element.value, out);
                out.push_str(&element.after);
                if i + 1 < elements.len() || *trailing_comma {
                    out.push(',');
                }
            }
            out.push_str(trailing_ws);
            out.push(']');
        }
        RawValue::Object {
            members,
            trailing_ws,
            trailing_comma,
        } => {
            out.push('{');
            for (i, member) in members.iter().enumerate() {
                out.push_str(&member.before);
                out.push_str(&member.key_raw);
                out.push_str(&member.before_colon);
                out.push(':');
                out.push_str(&member.after_colon);
                render_value(&member.value, out);
                out.push_str(&member.after);
                if i + 1 < members.len() || *trailing_comma {
                    out.push(',');
                }
            }
            out.push_str(trailing_ws);
            out.push('}');
        }
    }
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
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }
    fn ws(&mut self) -> String {
        let start = self.pos;
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
        self.text[start..self.pos].to_owned()
    }
    fn expect(&mut self, want: char) -> Option<()> {
        (self.bump() == Some(want)).then_some(())
    }
    fn node(&mut self) -> Option<()> {
        self.nodes += 1;
        (self.nodes <= MAX_JSON_NODES).then_some(())
    }
    fn value(&mut self, depth: usize) -> Option<RawValue> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        self.node()?;
        match self.peek()? {
            '{' => self.object(depth),
            '[' => self.array(depth),
            '"' => Some(RawValue::Scalar(self.string()?)),
            't' => self.literal("true"),
            'f' => self.literal("false"),
            'n' => self.literal("null"),
            '-' | '0'..='9' => self.number(),
            _ => None,
        }
    }
    fn literal(&mut self, word: &str) -> Option<RawValue> {
        self.rest().starts_with(word).then(|| {
            self.pos += word.len();
            RawValue::Scalar(word.to_owned())
        })
    }
    fn number(&mut self) -> Option<RawValue> {
        // Strict JSON number grammar; spelling preserved.
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        match self.peek()? {
            '0' => self.pos += 1,
            '1'..='9' => {
                while matches!(self.peek(), Some('0'..='9')) {
                    self.pos += 1;
                }
            }
            _ => return None,
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            if !matches!(self.peek(), Some('0'..='9')) {
                return None;
            }
            while matches!(self.peek(), Some('0'..='9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some('0'..='9')) {
                return None;
            }
            while matches!(self.peek(), Some('0'..='9')) {
                self.pos += 1;
            }
        }
        Some(RawValue::Scalar(self.text[start..self.pos].to_owned()))
    }
    /// Raw string token including quotes; escapes
    /// validated by serde on the token itself.
    fn string(&mut self) -> Option<String> {
        let start = self.pos;
        self.expect('"')?;
        loop {
            match self.bump()? {
                '"' => break,
                '\\' => {
                    self.bump()?;
                }
                c if (c as u32) < 0x20 => return None,
                _ => {}
            }
        }
        let raw = &self.text[start..self.pos];
        serde_json::from_str::<String>(raw).ok()?;
        Some(raw.to_owned())
    }
    fn array(&mut self, depth: usize) -> Option<RawValue> {
        self.expect('[')?;
        let mut elements = Vec::new();
        let mut trailing_comma = false;
        loop {
            let before = self.ws();
            if self.peek() == Some(']') {
                self.pos += 1;
                return Some(RawValue::Array {
                    elements,
                    trailing_ws: before,
                    trailing_comma,
                });
            }
            if trailing_comma {
                return None;
            }
            let value = self.value(depth + 1)?;
            let after = self.ws();
            elements.push(RawElement {
                before,
                value,
                after,
            });
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                    let save = self.pos;
                    let _ = self.ws();
                    trailing_comma = self.peek() == Some(']');
                    // Rewind: the loop's ws captures the
                    // layout after the comma either way.
                    self.pos = save;
                }
                Some(']') => {}
                _ => return None,
            }
        }
    }
    fn object(&mut self, depth: usize) -> Option<RawValue> {
        self.expect('{')?;
        let mut members = Vec::new();
        let mut keys: HashSet<String> = HashSet::new();
        let mut trailing_comma = false;
        loop {
            let before = self.ws();
            if self.peek() == Some('}') {
                self.pos += 1;
                return Some(RawValue::Object {
                    members,
                    trailing_ws: before,
                    trailing_comma,
                });
            }
            if trailing_comma {
                return None;
            }
            let key_raw = self.string()?;
            let key: String = serde_json::from_str(&key_raw).ok()?;
            if !keys.insert(key.clone()) {
                return None; // duplicate key: no backing
            }
            let before_colon = self.ws();
            self.expect(':')?;
            let after_colon = self.ws();
            let value = self.value(depth + 1)?;
            let after = self.ws();
            members.push(RawMember {
                before,
                key_raw,
                key,
                before_colon,
                after_colon,
                value,
                after,
            });
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                    let save = self.pos;
                    let _ = self.ws();
                    trailing_comma = self.peek() == Some('}');
                    self.pos = save;
                }
                Some('}') => {}
                _ => return None,
            }
        }
    }
}

fn decode_input(bytes: &[u8]) -> Option<(String, TriviaEncoding, bool)> {
    if bytes.len() > MAX_JSON_BYTES {
        return None;
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some((
            String::from_utf8(rest.to_vec()).ok()?,
            TriviaEncoding::Utf8,
            true,
        ));
    }
    for (bom, encoding, from) in [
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
        if let Some(rest) = bytes.strip_prefix(&bom) {
            if rest.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| from([c[0], c[1]]))
                .collect();
            return Some((String::from_utf16(&units).ok()?, encoding, true));
        }
    }
    Some((
        String::from_utf8(bytes.to_vec()).ok()?,
        TriviaEncoding::Utf8,
        false,
    ))
}

fn parse_doc(text: &str, encoding: TriviaEncoding, bom: bool) -> Option<RawDoc> {
    let mut parser = Parser {
        text,
        pos: 0,
        nodes: 0,
    };
    let leading = parser.ws();
    let root = parser.value(0)?;
    let trailing = parser.ws();
    if parser.pos != text.len() {
        return None;
    }
    Some(RawDoc {
        leading,
        root,
        trailing,
        encoding,
        bom,
    })
}

/// Canonical raw tree for an inserted/replaced value:
/// compact separators, standard string escaping.
fn build_raw(value: &Value) -> RawValue {
    match value {
        Value::Array(items) => RawValue::Array {
            elements: items
                .iter()
                .enumerate()
                .map(|(i, item)| RawElement {
                    before: if i == 0 {
                        String::new()
                    } else {
                        " ".to_owned()
                    },
                    value: build_raw(item),
                    after: String::new(),
                })
                .collect(),
            trailing_ws: String::new(),
            trailing_comma: false,
        },
        Value::Object(map) => RawValue::Object {
            members: map
                .iter()
                .enumerate()
                .map(|(i, (key, item))| RawMember {
                    before: if i == 0 {
                        String::new()
                    } else {
                        " ".to_owned()
                    },
                    key_raw: serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()),
                    key: key.clone(),
                    before_colon: String::new(),
                    after_colon: " ".to_owned(),
                    value: build_raw(item),
                    after: String::new(),
                })
                .collect(),
            trailing_ws: String::new(),
            trailing_comma: false,
        },
        scalar => {
            RawValue::Scalar(serde_json::to_string(scalar).unwrap_or_else(|_| "null".to_owned()))
        }
    }
}

fn sync(raw: &mut RawValue, baseline: &Value, current: &Value) {
    if baseline == current {
        return;
    }
    match (raw, baseline, current) {
        (RawValue::Object { members, .. }, Value::Object(base_map), Value::Object(cur_map)) => {
            members.retain_mut(|member| match cur_map.get(&member.key) {
                Some(cur_value) => {
                    if let Some(base_value) = base_map.get(&member.key) {
                        sync(&mut member.value, base_value, cur_value);
                    }
                    true
                }
                None => false,
            });
            for (key, cur_value) in cur_map {
                if !base_map.contains_key(key) {
                    let (before, after_colon) = match members.last() {
                        Some(last) => (last.before.clone(), last.after_colon.clone()),
                        None => (String::new(), " ".to_owned()),
                    };
                    members.push(RawMember {
                        before,
                        key_raw: serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()),
                        key: key.clone(),
                        before_colon: String::new(),
                        after_colon,
                        value: build_raw(cur_value),
                        after: String::new(),
                    });
                }
            }
        }
        (RawValue::Array { elements, .. }, Value::Array(base_items), Value::Array(cur_items))
            if elements.len() == base_items.len() =>
        {
            let mut prefix = 0;
            while prefix < base_items.len()
                && prefix < cur_items.len()
                && base_items[prefix] == cur_items[prefix]
            {
                prefix += 1;
            }
            let mut suffix = 0;
            while suffix < base_items.len() - prefix
                && suffix < cur_items.len() - prefix
                && base_items[base_items.len() - 1 - suffix]
                    == cur_items[cur_items.len() - 1 - suffix]
            {
                suffix += 1;
            }
            let base_mid = &base_items[prefix..base_items.len() - suffix];
            let cur_mid = &cur_items[prefix..cur_items.len() - suffix];
            let mut raw_mid: Vec<Option<RawElement>> = elements
                .drain(prefix..elements.len() - suffix)
                .map(Some)
                .collect();
            // Exact matches move with their raw spelling,
            // collected in current order.
            let mut placed: Vec<RawElement> = Vec::with_capacity(cur_mid.len());
            let mut paired = vec![false; cur_mid.len()];
            for (cur_index, cur_item) in cur_mid.iter().enumerate() {
                if let Some(base_index) = base_mid
                    .iter()
                    .enumerate()
                    .find(|(i, base_item)| raw_mid[*i].is_some() && *base_item == cur_item)
                    .map(|(i, _)| i)
                    && let Some(element) = raw_mid[base_index].take()
                {
                    placed.push(element);
                    paired[cur_index] = true;
                }
            }
            // Remaining current items pair with remaining
            // baseline items in order (edits), then insert.
            let mut remaining = raw_mid
                .into_iter()
                .enumerate()
                .filter_map(|(i, element)| element.map(|e| (i, e)));
            let style_before = elements
                .last()
                .map(|e| e.before.clone())
                .unwrap_or_else(|| " ".to_owned());
            let first_before = elements
                .first()
                .map(|e| e.before.clone())
                .unwrap_or_default();
            let mut middle: Vec<RawElement> = Vec::with_capacity(cur_mid.len());
            let mut placed_iter = placed.into_iter();
            for (cur_index, cur_item) in cur_mid.iter().enumerate() {
                if paired[cur_index] {
                    if let Some(element) = placed_iter.next() {
                        middle.push(element);
                    }
                } else if let Some((base_index, mut element)) = remaining.next() {
                    sync(&mut element.value, &base_mid[base_index], cur_item);
                    middle.push(element);
                } else {
                    middle.push(RawElement {
                        before: if prefix + cur_index == 0 {
                            first_before.clone()
                        } else {
                            style_before.clone()
                        },
                        value: build_raw(cur_item),
                        after: String::new(),
                    });
                }
            }
            let suffix_elements: Vec<RawElement> = elements.drain(prefix..).collect();
            elements.extend(middle);
            elements.extend(suffix_elements);
        }
        (raw, _, current) => {
            *raw = build_raw(current);
        }
    }
}

/// The backing an animation-JSON model carries: original
/// raw-token document + baseline value. Edited renders
/// diff-sync and verify by reparse; `None` = canonical.
type Rendered = Option<(String, Vec<u8>)>;

#[derive(Debug)]
pub struct JsonTrivia {
    doc: RawDoc,
    baseline: Value,
    cache: std::sync::Mutex<Option<(Value, Rendered)>>,
    unedited: std::sync::Mutex<Rendered>,
}

impl Clone for JsonTrivia {
    fn clone(&self) -> Self {
        JsonTrivia {
            doc: self.doc.clone(),
            baseline: self.baseline.clone(),
            cache: std::sync::Mutex::new(None),
            unedited: std::sync::Mutex::new(None),
        }
    }
}

impl JsonTrivia {
    /// Backing from source bytes when the raw tree
    /// accepts them (standard JSON + trailing commas, no
    /// duplicate keys) and decodes to `baseline`.
    #[must_use]
    pub fn parse_bytes(bytes: &[u8], baseline: Value) -> Option<Self> {
        let (text, encoding, bom) = decode_input(bytes)?;
        Self::from_text(&text, encoding, bom, baseline)
    }
    #[must_use]
    pub fn parse_str(text: &str, baseline: Value) -> Option<Self> {
        let (bom, body) = match text.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        if body.len() > MAX_JSON_BYTES {
            return None;
        }
        Self::from_text(body, TriviaEncoding::Utf8, bom, baseline)
    }
    fn from_text(text: &str, encoding: TriviaEncoding, bom: bool, baseline: Value) -> Option<Self> {
        let doc = parse_doc(text, encoding, bom)?;
        // The raw tree must account for the model exactly.
        let rendered = doc.render();
        if crate::formats::parse_json_lenient(rendered.as_bytes()).ok()? != baseline {
            return None;
        }
        Some(JsonTrivia {
            doc,
            baseline,
            cache: std::sync::Mutex::new(None),
            unedited: std::sync::Mutex::new(None),
        })
    }
    fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Render `current`: unedited is the original bytes;
    /// edited diff-syncs (only edited values/members
    /// change spelling) and verifies by reparse.
    pub fn render(
        &self,
        current: &Value,
        verify: impl FnOnce(&str) -> bool,
    ) -> Option<(String, Vec<u8>)> {
        if *current == self.baseline {
            let mut unedited = Self::lock(&self.unedited);
            return Some(
                unedited
                    .get_or_insert_with(|| {
                        let text = self.doc.render();
                        let bytes = self.doc.encode(&text);
                        (text, bytes)
                    })
                    .clone(),
            );
        }
        if let Some((cached_current, rendered)) = Self::lock(&self.cache).as_ref()
            && cached_current == current
        {
            return rendered.clone();
        }
        let mut doc = self.doc.clone();
        sync(&mut doc.root, &self.baseline, current);
        let text = doc.render();
        let rendered = verify(&text).then(|| {
            let bytes = doc.encode(&text);
            (text, bytes)
        });
        *Self::lock(&self.cache) = Some((current.clone(), rendered.clone()));
        rendered
    }
}
