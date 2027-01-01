//! Scoped single-row raw editing: one table row (or one
//! localization entry) out of its containing file, without
//! the hundreds of sibling rows the whole-file Raw section
//! shows.
//!
//! [`extract_scoped`] cuts the row out of the containing
//! document's trivia tree together with its wrapper
//! context — declaration, ancestor open tags
//! (`<database><perk_companions>`), the row verbatim, and
//! the matching close tags — so the editor shows exactly
//! where the row lives. The wrapper is context, preserved
//! as authored: editing it in the scoped text is a named
//! error pointing at the whole-file Raw section, never a
//! silent drop on save.
//!
//! Edited text is validated like the merge manual editor
//! (fragment rules: the full wrapper, the group alone, or
//! the bare row; root/id checks; line/column parse errors)
//! plus the single-row rule: exactly one row, no siblings,
//! no comments/text outside the row (those belong to the
//! whole file). [`splice_item`]/[`splice_lang`] then
//! replace exactly that row node — the occurrence the
//! caller named, duplicate ids included — in the original
//! trivia document and render it back, so every sibling,
//! comment and layout byte outside the row is identical
//! to the file as read. A containing document the strict
//! trivia tree refuses (shapes only the forgiving loader
//! tolerates) is a named refusal here; the whole-file Raw
//! section remains its editor, with its lossy warnings.

use crate::model::ModItem;
use crate::row_anchor::RowAnchor;
use crate::xml::trivia::{TriviaDoc, TriviaElement, TriviaNode};
use crate::xml::XmlNode;

/// Which match of the anchor to open when several rows
/// share the identity (duplicate ids / duplicate
/// localization keys in one file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occurrence {
    /// The n-th match in document order (0-based): the
    /// item pool keeps duplicate rows in file order, so
    /// the selected duplicate's pool position is this.
    Nth(usize),
    /// The last match: the localization pool dedupes by
    /// key with the last row in the file winning, so the
    /// value on screen is this occurrence's.
    Last,
}

/// One row cut out of its containing file with wrapper
/// context. `header + row + footer` is the scoped
/// document the Text mode edits; the Form mode shows the
/// same header/footer as read-only context.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedRaw {
    /// Declaration / doctype / top-level comments before
    /// the root, then each ancestor open tag, verbatim,
    /// one per line.
    pub header: String,
    /// The row element verbatim, indented to its depth.
    pub row: String,
    /// Ancestor close tags (innermost first), then any
    /// top-level comments after the root, verbatim.
    pub footer: String,
    /// Ancestor tags, root first, parent last (empty when
    /// the row is the document root).
    pub wrapper: Vec<String>,
    /// Decoded attributes of each wrapper level, parallel
    /// to `wrapper`: edited scoped text must keep them
    /// (wrapper is preserved context, not editable here).
    pub wrapper_attrs: Vec<Vec<(String, String)>>,
    /// Non-whitespace top-level nodes outside the root
    /// (declaration, doctype, comments, PIs), verbatim, in
    /// document order: wrapper-form edited text must keep
    /// them exactly.
    pub context_nodes: Vec<String>,
    /// Semantic projection of the row as extracted: the
    /// Form mode's baseline for trivia-diff sync.
    pub row_projection: XmlNode,
    /// How many rows in the file share this identity.
    pub matches: usize,
    /// Which of them this is (0-based, document order).
    pub occurrence: usize,
}

impl ScopedRaw {
    /// The scoped document: header, row and footer.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.header.len() + self.row.len() + self.footer.len());
        out.push_str(&self.header);
        out.push_str(&self.row);
        out.push_str(&self.footer);
        out
    }
}

/// Why a scoped extraction/validation/splice refused.
/// Display-ready; parse failures carry line/column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedError(pub String);

impl std::fmt::Display for ScopedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScopedError {}

fn err(message: impl Into<String>) -> ScopedError {
    ScopedError(message.into())
}

/// Cut one row out of its containing document.
pub fn extract_scoped(
    bytes: &[u8],
    anchor: &RowAnchor,
    occurrence: Occurrence,
) -> Result<ScopedRaw, ScopedError> {
    let doc = TriviaDoc::parse_bytes(bytes).map_err(|e| {
        err(format!(
            "containing file is not trivia-preserving XML ({e}); \
             use the whole-file Raw section for this file"
        ))
    })?;
    let root = doc
        .root()
        .ok_or_else(|| err("containing file has no root element"))?;
    let paths = anchor.find_all_trivia(root);
    if paths.is_empty() {
        return Err(err(format!(
            "row {} is not in this document — it changed since the row was loaded; \
             reload the source",
            anchor.label()
        )));
    }
    let occurrence_index = match occurrence {
        Occurrence::Nth(n) if n < paths.len() => n,
        Occurrence::Nth(n) => {
            return Err(err(format!(
                "row {} occurrence {} does not exist ({} in this document); reload the source",
                anchor.label(),
                n + 1,
                paths.len()
            )));
        }
        Occurrence::Last => paths.len() - 1,
    };
    let path = &paths[occurrence_index];
    // Ancestor chain root..parent, then the row itself.
    let mut ancestors: Vec<&TriviaElement> = Vec::new();
    let mut node = root;
    for &index in path {
        ancestors.push(node);
        node = node
            .children()
            .get(index)
            .and_then(TriviaNode::as_element)
            .ok_or_else(|| err("row path does not resolve in this document"))?;
    }
    let row_element = node;
    let mut header = String::new();
    let mut footer = String::new();
    let mut context_nodes = Vec::new();
    let mut seen_root = false;
    for top in doc.nodes() {
        if top.as_element().is_some() {
            seen_root = true;
            continue;
        }
        if top.is_whitespace_text() {
            continue;
        }
        context_nodes.push(top.render());
        if seen_root {
            footer.push_str(&top.render());
            footer.push('\n');
        } else {
            header.push_str(&top.render());
            header.push('\n');
        }
    }
    // The footer built above holds only post-root context;
    // ancestor closes go before it.
    let mut closes = String::new();
    for (depth, ancestor) in ancestors.iter().enumerate() {
        header.push_str(&"  ".repeat(depth));
        header.push_str(&ancestor.open_tag());
        header.push('\n');
    }
    for (depth, ancestor) in ancestors.iter().enumerate().rev() {
        closes.push_str(&"  ".repeat(depth));
        closes.push_str(&ancestor.close_tag());
        closes.push('\n');
    }
    footer.insert_str(0, &closes);
    let mut row = "  ".repeat(ancestors.len());
    row.push_str(&row_element.render());
    row.push('\n');
    Ok(ScopedRaw {
        header,
        row,
        footer,
        wrapper: ancestors.iter().map(|a| a.tag().to_owned()).collect(),
        wrapper_attrs: ancestors
            .iter()
            .map(|a| {
                a.attrs()
                    .iter()
                    .map(|attr| (attr.name().to_owned(), attr.value()))
                    .collect()
            })
            .collect(),
        context_nodes,
        row_projection: row_element.to_xml_node(),
        matches: paths.len(),
        occurrence: occurrence_index,
    })
}

/// Warnings the scoped editor still owes: shapes the Form
/// model moves/trims. Comments, CDATA, doctype and the
/// declaration are preserved by the splice, so the
/// whole-file "dropped" warnings would be false here.
fn scoped_warnings(text: &str) -> Vec<String> {
    use crate::xml::LossyShape;
    crate::xml::lossy_shapes(text.as_bytes())
        .into_iter()
        .filter(|shape| {
            matches!(
                shape,
                LossyShape::MixedText(_)
                    | LossyShape::TextWhitespace(_)
                    | LossyShape::AttributeWhitespace(_)
                    | LossyShape::EntityReferences(_)
            )
        })
        .map(|shape| shape.describe())
        .collect()
}

/// The row element inside edited scoped text, located
/// structurally: full wrapper chain, a suffix of it
/// (group alone), or the bare row — the merge manual
/// editor's fragment shapes, narrowed to exactly one row.
/// Wrapper tags/attributes and top-level context must
/// match the extracted originals (preserved context);
/// siblings, comments or text outside the row are named
/// errors, never silently dropped by the splice.
fn edited_row_element(
    text: &str,
    scoped: &ScopedRaw,
    row_tag: &str,
    row_tag_ci: bool,
) -> Result<TriviaElement, ScopedError> {
    let tag_eq = |a: &str, b: &str| {
        if row_tag_ci {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b || (b.eq_ignore_ascii_case("database") && a.eq_ignore_ascii_case(b))
        }
    };
    // Fragment form first when it is not one document:
    // sibling rows / a bare row with comments around it.
    let doc = match TriviaDoc::parse_str(text) {
        Ok(doc) => doc,
        Err(single) => {
            let fragment = TriviaDoc::parse_fragment_str(text)
                .map_err(|_| err(format!("not a <{row_tag}> row or its wrapper: {single}")))?;
            return fragment_row(&fragment, row_tag, &tag_eq);
        }
    };
    let mut context: Vec<String> = Vec::new();
    let mut root: Option<&TriviaElement> = None;
    for top in doc.nodes() {
        match top.as_element() {
            Some(el) => root = Some(el),
            None if top.is_whitespace_text() => {}
            None => context.push(top.render()),
        }
    }
    let Some(root) = root else {
        return Err(err(format!("no <{row_tag}> row in the scoped text")));
    };
    if tag_eq(root.tag(), row_tag) {
        // Bare row: a declaration may ride along only if
        // it is the file's own (preserved context).
        check_context(&context, scoped, true)?;
        return Ok(root.clone());
    }
    // Wrapper form: root must start a suffix of the
    // extracted wrapper chain.
    let Some(start) = (0..scoped.wrapper.len()).find(|&i| tag_eq(root.tag(), &scoped.wrapper[i]))
    else {
        return Err(err(format!(
            "expected <{row_tag}> row{} , found <{}>",
            if scoped.wrapper.is_empty() {
                String::new()
            } else {
                format!(" inside <{}>", scoped.wrapper.join("><"))
            },
            root.tag()
        )));
    };
    // Full wrapper form shows the context, so it must
    // still be the file's own; a suffix (group alone) is
    // a fragment shape like the bare row.
    check_context(&context, scoped, start != 0)?;
    let mut node = root;
    for level in start..scoped.wrapper.len() {
        check_wrapper_attrs(node, scoped, level)?;
        node = single_element_child(node, row_tag)?;
        let expected = if level + 1 < scoped.wrapper.len() {
            &scoped.wrapper[level + 1]
        } else {
            row_tag
        };
        if !tag_eq(node.tag(), expected) {
            return Err(err(format!(
                "expected <{expected}> inside <{}>, found <{}>",
                scoped.wrapper[level],
                node.tag()
            )));
        }
    }
    Ok(node.clone())
}

fn check_context(
    context: &[String],
    scoped: &ScopedRaw,
    bare_row: bool,
) -> Result<(), ScopedError> {
    // Bare-row/fragment text carries no wrapper, so the
    // file's context is preserved from the original
    // either way; only context the user actually typed
    // must not contradict it. Wrapper-form text shows the
    // context, so it must still be the file's own.
    let ok = if bare_row {
        context
            .iter()
            .all(|node| scoped.context_nodes.contains(node))
    } else {
        context == scoped.context_nodes
    };
    if ok {
        Ok(())
    } else {
        Err(err(
            "declaration/comments outside the row are preserved context in \
             single-row raw and cannot be edited here; use the whole-file \
             Raw section for them",
        ))
    }
}

fn check_wrapper_attrs(
    node: &TriviaElement,
    scoped: &ScopedRaw,
    level: usize,
) -> Result<(), ScopedError> {
    let attrs: Vec<(String, String)> = node
        .attrs()
        .iter()
        .map(|attr| (attr.name().to_owned(), attr.value()))
        .collect();
    if attrs == scoped.wrapper_attrs[level] {
        Ok(())
    } else {
        Err(err(format!(
            "<{}> wrapper attributes are preserved context in single-row raw \
             and cannot be edited here; use the whole-file Raw section for them",
            scoped.wrapper[level]
        )))
    }
}

/// The one element child of a wrapper level; siblings,
/// comments/PIs and non-whitespace text beside the row
/// are named errors (the splice would otherwise drop
/// them silently).
fn single_element_child<'a>(
    node: &'a TriviaElement,
    row_tag: &str,
) -> Result<&'a TriviaElement, ScopedError> {
    let mut found: Option<&TriviaElement> = None;
    for child in node.children() {
        match child {
            TriviaNode::Element(el) => {
                if found.is_some() {
                    return Err(err(format!(
                        "scoped text holds more than one row/element inside <{}>; \
                         single-row raw edits exactly one <{row_tag}> — use the \
                         whole-file Raw section for siblings",
                        node.tag()
                    )));
                }
                found = Some(el);
            }
            TriviaNode::Text(raw) if raw.trim().is_empty() => {}
            TriviaNode::Text(_) => {
                return Err(err(format!(
                    "text beside the row inside <{}> would be dropped; \
                     single-row raw edits only the <{row_tag}> row",
                    node.tag()
                )));
            }
            _ => {
                return Err(err(format!(
                    "comments/processing instructions beside the row inside <{}> \
                     belong to the whole file; single-row raw edits only the \
                     <{row_tag}> row (comments inside the row are kept)",
                    node.tag()
                )));
            }
        }
    }
    found.ok_or_else(|| {
        err(format!(
            "no <{row_tag}> row inside <{}> in the scoped text",
            node.tag()
        ))
    })
}

fn fragment_row(
    fragment: &TriviaDoc,
    row_tag: &str,
    tag_eq: &dyn Fn(&str, &str) -> bool,
) -> Result<TriviaElement, ScopedError> {
    let mut found: Option<&TriviaElement> = None;
    for top in fragment.nodes() {
        match top {
            TriviaNode::Element(el) => {
                if found.is_some() {
                    return Err(err(format!(
                        "scoped text holds more than one row; single-row raw \
                         edits exactly one <{row_tag}> — use the whole-file \
                         Raw section for siblings"
                    )));
                }
                found = Some(el);
            }
            TriviaNode::Text(raw) if raw.trim().is_empty() => {}
            _ => {
                return Err(err(
                    "comments/text outside the row belong to the whole file; \
                     single-row raw edits only the row (comments inside the \
                     row are kept)",
                ));
            }
        }
    }
    let row = found.ok_or_else(|| err(format!("no <{row_tag}> row in the scoped text")))?;
    if tag_eq(row.tag(), row_tag) {
        Ok(row.clone())
    } else {
        Err(err(format!(
            "expected <{row_tag}> row, found <{}>",
            row.tag()
        )))
    }
}

/// A validated scoped item edit: the parsed row (merge
/// manual-editor rules), its exact projection (Form
/// baseline) and the warnings that still apply.
#[derive(Debug)]
pub struct ValidatedItem {
    pub item: ModItem,
    pub row: XmlNode,
    pub warnings: Vec<String>,
}

/// Validate edited scoped item text against the extracted
/// wrapper. The semantic pass is the merge manual
/// editor's (`items_from_xml_text` via
/// `item_from_xml_text`: fragment shapes, root tag, id
/// attribute(s) present and non-empty, line/column parse
/// errors, exactly one row); the structural pass then
/// pins the wrapper/context to the file's own.
pub fn validate_item_text(
    text: &str,
    template: &ModItem,
    scoped: &ScopedRaw,
) -> Result<ValidatedItem, ScopedError> {
    let parsed = crate::services::item_from_xml_text(text, template).map_err(|e| err(e.0))?;
    let row_element = edited_row_element(text, scoped, template.entry.xml_obj_name, false)?;
    Ok(ValidatedItem {
        item: parsed.item,
        row: row_element.to_xml_node(),
        warnings: scoped_warnings(text),
    })
}

/// A validated scoped localization edit.
#[derive(Debug)]
pub struct ValidatedLang {
    pub key: String,
    pub value: String,
    pub row: XmlNode,
    pub warnings: Vec<String>,
}

/// Validate edited scoped localization text: `<Table>`
/// wrapper, bare `<Row>`, or a one-row fragment; the row
/// needs its key/value cells (three, or the legacy two),
/// a non-empty key, and no non-Cell children — the same
/// shape `parse_table_entries_detailed` enforces, plus
/// the wrapper/context pinning.
pub fn validate_lang_text(text: &str, scoped: &ScopedRaw) -> Result<ValidatedLang, ScopedError> {
    // Semantic pass first for line/column parse errors:
    // a Table document goes through the detailed table
    // parser; a bare Row/fragment is wrapped for it.
    let semantic = crate::xml::parse_str_detailed(text)
        .map(|root| {
            if root.tag.eq_ignore_ascii_case("Table") {
                text.to_owned()
            } else if root.tag.eq_ignore_ascii_case("Row") {
                format!("<Table>{text}</Table>")
            } else {
                text.to_owned()
            }
        })
        .unwrap_or_else(|_| format!("<Table>{text}</Table>"));
    let (entries, _) = crate::localization::parse_table_entries_detailed(&semantic)
        .map_err(|e| err(e.to_string()))?;
    if entries.len() != 1 {
        return Err(err(format!(
            "expected one localization entry, found {}",
            entries.len()
        )));
    }
    let row_element = edited_row_element(text, scoped, "Row", true)?;
    let (key, value) = entries.into_iter().next().expect("one entry checked");
    Ok(ValidatedLang {
        key,
        value,
        row: row_element.to_xml_node(),
        warnings: scoped_warnings(text),
    })
}

/// Replace the anchored occurrence in the original
/// document with `row` and render the whole file back:
/// everything outside that row node is byte-identical.
fn splice_row(
    bytes: &[u8],
    anchor: &RowAnchor,
    occurrence: Occurrence,
    row: TriviaElement,
) -> Result<Vec<u8>, ScopedError> {
    let mut doc = TriviaDoc::parse_bytes(bytes).map_err(|e| {
        err(format!(
            "containing file is not trivia-preserving XML ({e}); \
             use the whole-file Raw section for this file"
        ))
    })?;
    let paths = {
        let root = doc
            .root()
            .ok_or_else(|| err("containing file has no root element"))?;
        anchor.find_all_trivia(root)
    };
    if paths.is_empty() {
        return Err(err(format!(
            "row {} is no longer in this document — it changed since the row \
             was opened; reload the source",
            anchor.label()
        )));
    }
    let index = match occurrence {
        Occurrence::Nth(n) if n < paths.len() => n,
        Occurrence::Nth(n) => {
            return Err(err(format!(
                "row {} occurrence {} no longer exists ({} in this document); \
                 reload the source",
                anchor.label(),
                n + 1,
                paths.len()
            )));
        }
        Occurrence::Last => paths.len() - 1,
    };
    let path = paths[index].clone();
    if path.is_empty() {
        // The row is the root: replace it in place among
        // the top-level context nodes.
        for top in doc.nodes_mut() {
            if top.as_element().is_some() {
                *top = TriviaNode::Element(row);
                break;
            }
        }
        return Ok(doc.render_bytes());
    }
    let root = doc
        .root_mut()
        .ok_or_else(|| err("containing file has no root element"))?;
    let mut parent = root;
    for &step in &path[..path.len() - 1] {
        parent = parent
            .children_mut()
            .get_mut(step)
            .and_then(TriviaNode::as_element_mut)
            .ok_or_else(|| err("row path does not resolve in this document"))?;
    }
    let slot = parent
        .children_mut()
        .get_mut(path[path.len() - 1])
        .ok_or_else(|| err("row path does not resolve in this document"))?;
    *slot = TriviaNode::Element(row);
    Ok(doc.render_bytes())
}

/// Validate edited scoped item text and splice it into
/// the containing document, returning the whole file's
/// new bytes (siblings byte-identical).
pub fn splice_item(
    bytes: &[u8],
    anchor: &RowAnchor,
    occurrence: Occurrence,
    edited_text: &str,
    template: &ModItem,
    scoped: &ScopedRaw,
) -> Result<Vec<u8>, ScopedError> {
    validate_item_text(edited_text, template, scoped)?;
    let row = edited_row_element(edited_text, scoped, template.entry.xml_obj_name, false)?;
    splice_row(bytes, anchor, occurrence, row)
}

/// Validate edited scoped localization text and splice
/// it into the containing document.
pub fn splice_lang(
    bytes: &[u8],
    anchor: &RowAnchor,
    occurrence: Occurrence,
    edited_text: &str,
    scoped: &ScopedRaw,
) -> Result<Vec<u8>, ScopedError> {
    validate_lang_text(edited_text, scoped)?;
    let row = edited_row_element(edited_text, scoped, "Row", true)?;
    splice_row(bytes, anchor, occurrence, row)
}

/// The localization row projection with `key`/`value`
/// applied to a baseline row (Form mode): first Cell is
/// the key, last Cell the value, a middle Cell that held
/// the old key follows the rename; every other cell,
/// attribute and child keeps its place.
#[must_use]
pub fn lang_row_with(baseline: &XmlNode, key: &str, value: &str) -> XmlNode {
    let mut row = baseline.clone();
    let cells: Vec<usize> = row
        .children
        .iter()
        .enumerate()
        .filter(|(_, c)| c.tag.eq_ignore_ascii_case("Cell"))
        .map(|(i, _)| i)
        .collect();
    if let Some(&first) = cells.first() {
        let old_key = row.children[first].text.trim().to_owned();
        key.clone_into(&mut row.children[first].text);
        if cells.len() == 3 {
            let middle = cells[1];
            if row.children[middle].text.trim() == old_key {
                key.clone_into(&mut row.children[middle].text);
            }
        }
    }
    if let Some(&last) = cells.last() {
        value.clone_into(&mut row.children[last].text);
    }
    row
}

/// Scoped text after a Form edit: the current scoped
/// text canonicalized to wrapper form, then diff-synced
/// from the baseline row projection to the edited one on
/// the trivia tree — a form edit rewrites only the
/// fields it touched, comments/layout inside the row
/// survive. Falls back to a canonical row render between
/// the extracted header/footer when the current text
/// cannot be located structurally (it validated, so this
/// is defensive only).
#[must_use]
pub fn scoped_text_with_form_row(
    scoped: &ScopedRaw,
    current_text: &str,
    row_tag: &str,
    row_tag_ci: bool,
    baseline_row: &XmlNode,
    edited_row: &XmlNode,
) -> String {
    let canonical = edited_row_element(current_text, scoped, row_tag, row_tag_ci)
        .map(|row| {
            let mut out = scoped.header.clone();
            out.push_str(&"  ".repeat(scoped.wrapper.len()));
            out.push_str(&row.render());
            out.push('\n');
            out.push_str(&scoped.footer);
            out
        })
        .unwrap_or_else(|_| scoped.text());
    let Ok(mut doc) = TriviaDoc::parse_str(&canonical) else {
        return canonical;
    };
    let Some(root) = doc.root() else {
        return canonical;
    };
    let baseline = root.to_xml_node();
    let mut current = baseline.clone();
    // Descend the wrapper chain in the projection: each
    // level's single element child, ending at the row.
    let mut node = &mut current;
    for _ in &scoped.wrapper {
        if node.children.len() != 1 {
            return canonical;
        }
        node = &mut node.children[0];
    }
    if node.tag != baseline_row.tag && !row_tag_ci {
        return canonical;
    }
    *node = edited_row.clone();
    if doc.sync_from_projection(&baseline, &current) {
        doc.render()
    } else {
        canonical
    }
}

#[cfg(test)]
mod tests;
