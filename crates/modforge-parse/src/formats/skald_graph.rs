//! Read-only quest/dialog graph extraction from a Skald
//! `<Database><Skald>` document, for the Files-detail
//! graph view. Honest by construction: no real Skald
//! node/edge corpus is available here, so nodes are the
//! entries plus identified elements under the known
//! graph sections (`Nodes`/`Elements`/`Dialogue`), and an
//! edge exists only where a reference-shaped attribute
//! (`from`/`to`/`source`/`target`/`next`/`parent`/…)
//! actually names another node's identity in the same
//! entry. Unknown shapes degrade to entry nodes with no
//! fabricated edges. Nothing here edits the document:
//! nodes carry child-index paths so the GUI's safe field
//! edits land in the same DOM the raw Form/Text section
//! serializes (trivia included).

use crate::xml::XmlNode;

/// Sections whose identified descendants are graph nodes.
const NODE_SECTIONS: &[&str] = &["Nodes", "Elements", "Dialogue"];
/// Sections scanned for edge-carrier elements even when
/// they carry no node identity of their own.
const EDGE_SECTIONS: &[&str] = &["EdgeVertices", "Ports", "Nodes", "Elements", "Dialogue"];
/// Attribute names treated as node references. A value
/// only becomes an edge when it matches a node identity
/// in the same entry — the name alone invents nothing.
const REF_ATTRS: &[&str] = &[
    "from",
    "to",
    "source",
    "target",
    "src",
    "dst",
    "next",
    "parent",
    "child",
    "node",
    "nodeId",
    "targetNode",
    "sourceNode",
    "fromNode",
    "toNode",
];
const IDENTITY_ATTRS: &[&str] = &["id", "Id", "guid", "Guid", "name", "Name"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkaldGraphNode {
    /// Child-index path from the document root.
    pub path: Vec<usize>,
    /// Entry (Quest/Dialog/…) this node belongs to.
    pub entry: usize,
    pub label: String,
    /// Element tag (`Quest`, `Node`, …).
    pub kind: String,
    /// Section the node was found under (entry tag for
    /// the entry node itself).
    pub section: String,
    /// Identity other nodes can reference, when present.
    pub id: Option<String>,
    /// Layout column: entry 0, its graph nodes 1.
    pub layer: usize,
    /// Layout row within the whole graph (stable order).
    pub row: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkaldGraphEdge {
    pub from: usize,
    pub to: usize,
    /// Attribute that spelled the reference.
    pub via: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkaldGraph {
    pub nodes: Vec<SkaldGraphNode>,
    pub edges: Vec<SkaldGraphEdge>,
    /// Nodes in the document before the display cap.
    pub total_nodes: usize,
    pub warnings: Vec<String>,
}

fn identity(node: &XmlNode) -> Option<&str> {
    IDENTITY_ATTRS
        .iter()
        .find_map(|attr| node.attr(attr))
        .filter(|value| !value.trim().is_empty())
}

fn label_of(node: &XmlNode) -> String {
    identity(node).map_or_else(|| node.tag.clone(), str::to_owned)
}

/// Extract the graph from a `<Database>` root holding a
/// `<Skald>` child, keeping at most `limit` nodes (edges
/// only between kept nodes; counts/warnings cover the
/// whole document). `None` for any other root.
#[must_use]
pub fn skald_graph(root: &XmlNode, limit: usize) -> Option<SkaldGraph> {
    if root.tag != "Database" {
        return None;
    }
    let (skald_index, skald) = root
        .children
        .iter()
        .enumerate()
        .find(|(_, child)| child.tag == "Skald")?;
    let mut nodes: Vec<SkaldGraphNode> = Vec::new();
    let mut edges: Vec<SkaldGraphEdge> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut total_nodes = 0;
    let mut row = 0;
    for (entry_index, entry) in skald.children.iter().enumerate() {
        total_nodes += 1;
        let entry_node = nodes.len();
        if nodes.len() < limit {
            nodes.push(SkaldGraphNode {
                path: vec![skald_index, entry_index],
                entry: entry_index,
                label: label_of(entry),
                kind: entry.tag.clone(),
                section: entry.tag.clone(),
                id: identity(entry).map(str::to_owned),
                layer: 0,
                row,
            });
        }
        row += 1;
        // Identified descendants of graph sections, in
        // document order; nested identified elements (a
        // node inside a node) count too, depth-capped so a
        // pathological tree cannot blow the stack here.
        let mut entry_nodes: Vec<usize> = Vec::new();
        for (section_index, section) in entry.children.iter().enumerate() {
            if !NODE_SECTIONS.contains(&section.tag.as_str()) {
                continue;
            }
            collect_nodes(
                section,
                &[skald_index, entry_index, section_index],
                &section.tag,
                entry_index,
                0,
                &mut Collect {
                    nodes: &mut nodes,
                    entry_nodes: &mut entry_nodes,
                    total_nodes: &mut total_nodes,
                    row: &mut row,
                    limit,
                },
            );
        }
        // Identity map for this entry only: ids repeat
        // across quests/dialogs, and a cross-entry match
        // would fabricate an edge the file never spelled.
        let mut by_id: Vec<(&str, usize)> = Vec::new();
        if entry_node < nodes.len()
            && let Some(id) = nodes[entry_node].id.as_deref()
        {
            by_id.push((id, entry_node));
        }
        for &index in &entry_nodes {
            if let Some(id) = nodes[index].id.as_deref() {
                if by_id.iter().any(|(seen, _)| *seen == id) {
                    let warning = format!(
                        "{} {}: duplicate node identity \"{id}\" (edges use the first)",
                        entry.tag,
                        label_of(entry)
                    );
                    if warnings.len() < 20 && !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                } else {
                    by_id.push((id, index));
                }
            }
        }
        // Edges: reference attributes on node elements and
        // on edge-section carriers. The carrier's own node
        // (or the entry, for a carrier with no identity)
        // is the source unless a from-shaped attribute
        // names one.
        let mut carriers: Vec<(Vec<usize>, &XmlNode, Option<usize>)> = Vec::new();
        if entry_node < nodes.len() {
            carriers.push((vec![skald_index, entry_index], entry, Some(entry_node)));
        }
        for (section_index, section) in entry.children.iter().enumerate() {
            if !EDGE_SECTIONS.contains(&section.tag.as_str()) {
                continue;
            }
            collect_carriers(
                section,
                &[skald_index, entry_index, section_index],
                0,
                &nodes,
                &mut carriers,
            );
        }
        for (_, carrier, own) in carriers {
            let mut from = own;
            for attr in ["from", "source", "src", "fromNode", "sourceNode", "parent"] {
                if let Some(value) = carrier.attr(attr)
                    && let Some((_, index)) = by_id.iter().find(|(id, _)| *id == value)
                {
                    from = Some(*index);
                }
            }
            let Some(from) = from else { continue };
            for attr in REF_ATTRS {
                if matches!(
                    *attr,
                    "from" | "source" | "src" | "fromNode" | "sourceNode" | "parent"
                ) {
                    continue;
                }
                if let Some(value) = carrier.attr(attr)
                    && let Some((_, to)) = by_id.iter().find(|(id, _)| *id == value)
                    && *to != from
                    && !edges
                        .iter()
                        .any(|e| e.from == from && e.to == *to && e.via == *attr)
                {
                    edges.push(SkaldGraphEdge {
                        from,
                        to: *to,
                        via: (*attr).to_owned(),
                    });
                }
            }
        }
    }
    if skald.children.is_empty() {
        warnings.push("Skald database has no entries".to_owned());
    }
    Some(SkaldGraph {
        nodes,
        edges,
        total_nodes,
        warnings,
    })
}

struct Collect<'a> {
    nodes: &'a mut Vec<SkaldGraphNode>,
    entry_nodes: &'a mut Vec<usize>,
    total_nodes: &'a mut usize,
    row: &'a mut usize,
    limit: usize,
}

fn collect_nodes(
    section: &XmlNode,
    path: &[usize],
    section_tag: &str,
    entry: usize,
    depth: usize,
    out: &mut Collect<'_>,
) {
    if depth > 16 {
        return;
    }
    for (index, child) in section.children.iter().enumerate() {
        let mut child_path = path.to_vec();
        child_path.push(index);
        if identity(child).is_some() {
            *out.total_nodes += 1;
            if out.nodes.len() < out.limit {
                out.entry_nodes.push(out.nodes.len());
                out.nodes.push(SkaldGraphNode {
                    path: child_path.clone(),
                    entry,
                    label: label_of(child),
                    kind: child.tag.clone(),
                    section: section_tag.to_owned(),
                    id: identity(child).map(str::to_owned),
                    layer: 1,
                    row: *out.row,
                });
            }
            *out.row += 1;
        }
        collect_nodes(child, &child_path, section_tag, entry, depth + 1, out);
    }
}

fn collect_carriers<'a>(
    section: &'a XmlNode,
    path: &[usize],
    depth: usize,
    nodes: &[SkaldGraphNode],
    out: &mut Vec<(Vec<usize>, &'a XmlNode, Option<usize>)>,
) {
    if depth > 16 {
        return;
    }
    for (index, child) in section.children.iter().enumerate() {
        let mut child_path = path.to_vec();
        child_path.push(index);
        let own = nodes.iter().position(|node| node.path == child_path);
        if REF_ATTRS.iter().any(|attr| child.attr(attr).is_some()) {
            out.push((child_path.clone(), child, own));
        }
        collect_carriers(child, &child_path, depth + 1, nodes, out);
    }
}
