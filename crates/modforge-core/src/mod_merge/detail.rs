//! Detailed merge for any XML and for Lua, the `.adb`
//! smart merge generalised: three-way against vanilla
//! where a vanilla copy exists, per-element/attribute
//! (XML) or per-hunk (Lua) picks where mods made distinct
//! changes, additions and removals relative to vanilla as
//! first-class auto-taken changes. Anything unparseable
//! returns `None` and the caller falls back to the
//! whole-file pick with a warning — never a silent drop.
//!
//! XML child identity: `guid`/`*_guid`, then `id`/`*_id`,
//! then `name`/`StringName` attribute values; positional
//! (tag + occurrence) otherwise. Duplicate identities
//! within one mod get occurrence suffixes, so non-unique
//! rows are carried, never collapsed into one another.

use super::{
    AdbChange, AdbEntryDiff, AdbEntryStatus, AdbFileDiff, AdbSide, Candidate, Choice, Conflict,
    ConflictKey, HashMap,
};
use crate::xml::XmlNode;

pub(super) struct DetailMerge {
    pub diff: AdbFileDiff,
    pub merged: Vec<u8>,
}

/// Shared three-way picker recording diff entries and
/// unresolved conflicts exactly like the `.adb` merge.
struct Picker<'a, S: std::hash::BuildHasher> {
    unit_key: &'a str,
    dest_s: &'a str,
    kind: DetailKind,
    choices: &'a HashMap<ConflictKey, Choice, S>,
    entries: Vec<AdbEntryDiff>,
    conflicts: &'a mut Vec<Conflict>,
    agreed: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailKind {
    Xml,
    Lua,
}

impl DetailKind {
    const fn context(self) -> &'static str {
        match self {
            Self::Xml => "detailed XML merge",
            Self::Lua => "detailed Lua merge",
        }
    }
    fn key(self, unit_key: &str, subkey: &str) -> ConflictKey {
        let key = format!("{unit_key}|{subkey}");
        match self {
            Self::Xml => ConflictKey::Xml(key),
            Self::Lua => ConflictKey::Lua(key),
        }
    }
}

impl<S: std::hash::BuildHasher> Picker<'_, S> {
    /// Pick one value three-way. `vanilla` is
    /// `Some((value, summary))` when a vanilla file exists
    /// (value may itself be `None` = absent in vanilla),
    /// `None` when there is no vanilla copy at all.
    /// `mods` lists every shipping mod's value.
    fn pick<T: PartialEq + Clone>(
        &mut self,
        subkey: &str,
        title: &str,
        vanilla: Option<&(Option<T>, String)>,
        mods: &[(usize, Option<T>, String)],
    ) -> Option<T> {
        let key = self.kind.key(self.unit_key, subkey);
        let sides: Vec<AdbSide> = mods
            .iter()
            .map(|(mi, value, summary)| AdbSide {
                mod_index: *mi,
                summary: summary.clone(),
                change: match vanilla {
                    None => AdbChange::Unknown,
                    Some((None, _)) => {
                        if value.is_some() {
                            AdbChange::Added
                        } else {
                            AdbChange::Unchanged
                        }
                    }
                    Some((Some(base), _)) => match value {
                        None => AdbChange::Removed,
                        Some(v) if v == base => AdbChange::Unchanged,
                        Some(_) => AdbChange::Changed,
                    },
                },
            })
            .collect();
        let record = |status: AdbEntryStatus| AdbEntryDiff {
            key: key.clone(),
            title: title.to_owned(),
            status,
            vanilla: vanilla.map(|(_, summary)| summary.clone()),
            sides: sides.clone(),
        };
        // Explicit pick wins, including picking a removal.
        if let Some(Choice::Mod(want)) = self.choices.get(&key)
            && let Some((_, value, _)) = mods.iter().find(|(m, _, _)| m == want)
        {
            self.entries.push(record(AdbEntryStatus::AutoTaken(*want)));
            return value.clone();
        }
        // Distinct values that differ from the base: with
        // vanilla, the base is vanilla's value; without,
        // absence is not a change (an entry only one mod
        // ships is an addition, unioned in).
        let base: Option<&Option<T>> = vanilla.map(|(value, _)| value);
        let mut changed: Vec<&(usize, Option<T>, String)> = Vec::new();
        for entry in mods {
            let is_change = match base {
                Some(base_value) => &entry.1 != base_value,
                None => entry.1.is_some(),
            };
            if is_change && !changed.iter().any(|c| c.1 == entry.1) {
                changed.push(entry);
            }
        }
        match changed.len() {
            0 => {
                self.agreed += 1;
                vanilla.and_then(|(value, _)| value.clone())
            }
            1 => {
                let (winner, value, _) = changed[0];
                // Only list it when it actually differs from
                // vanilla (or there is no vanilla to differ
                // from and several mods ship it).
                self.entries
                    .push(record(AdbEntryStatus::AutoTaken(*winner)));
                value.clone()
            }
            _ => {
                self.entries.push(record(AdbEntryStatus::Conflict));
                self.conflicts.push(Conflict {
                    key,
                    title: title.to_owned(),
                    context: format!("{} ({})", self.dest_s, self.kind.context()),
                    candidates: mods
                        .iter()
                        .map(|(m, _, summary)| Candidate {
                            mod_index: *m,
                            value: summary.clone(),
                        })
                        .collect(),
                    editable: false,
                    variants: Vec::new(),
                });
                // First distinct change stands in until picked.
                changed[0].1.clone()
            }
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let cut: String = text.chars().take(max).collect();
        format!("{cut}…")
    }
}

// ── XML ──────────────────────────────────────────────────────

/// Generic identity attribute ranking, shared with PTF
/// conversion: guid beats id beats name (empty values do
/// not identify a row).
pub fn identity_attr(node: &XmlNode) -> Option<(&str, &str)> {
    let rank = |name: &str| {
        let lower = name.to_ascii_lowercase();
        if lower == "guid" || lower.ends_with("_guid") {
            Some(0)
        } else if lower == "id" || lower.ends_with("_id") {
            Some(1)
        } else if lower == "name" || lower == "stringname" {
            Some(2)
        } else {
            None
        }
    };
    node.attrs
        .iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .filter_map(|(name, value)| rank(name).map(|r| (r, name.as_str(), value.as_str())))
        .min_by_key(|(r, _, _)| *r)
        .map(|(_, name, value)| (name, value))
}

/// Child keys for one parent's children, in order:
/// `tag[attr=value]` by identity, `tag#n` positional, with
/// occurrence suffixes on duplicate identities.
fn child_keys(children: &[XmlNode]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    children
        .iter()
        .map(|child| {
            // Tag/attr-name casing varies between mods for
            // the same row; the value stays verbatim.
            let base = match identity_attr(child) {
                Some((name, value)) => format!(
                    "{}[{}={value}]",
                    child.tag.to_ascii_lowercase(),
                    name.to_ascii_lowercase()
                ),
                None => child.tag.to_ascii_lowercase(),
            };
            let count = seen.entry(base.clone()).or_insert(0);
            *count += 1;
            if identity_attr(child).is_some() && *count == 1 {
                base
            } else {
                format!("{base}#{count}")
            }
        })
        .collect()
}

fn node_summary(node: Option<&XmlNode>) -> String {
    node.map_or_else(
        || "(absent)".to_owned(),
        |node| truncate(&node.summary(), 240),
    )
}

struct XmlMerge<'a, S: std::hash::BuildHasher> {
    picker: Picker<'a, S>,
    vanilla_found: bool,
}

impl<S: std::hash::BuildHasher> XmlMerge<'_, S> {
    fn merge_node(
        &mut self,
        path: &str,
        vanilla: Option<&XmlNode>,
        mods: &[(usize, &XmlNode)],
    ) -> XmlNode {
        let tag = mods.first().map_or_else(
            || vanilla.expect("node exists").tag.clone(),
            |(_, n)| n.tag.clone(),
        );
        let mut out = XmlNode::new(tag);
        // Attributes, union order: vanilla, then each mod.
        let mut attr_names: Vec<String> = Vec::new();
        for node in vanilla.into_iter().chain(mods.iter().map(|(_, n)| *n)) {
            for (name, _) in &node.attrs {
                if !attr_names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    attr_names.push(name.clone());
                }
            }
        }
        for name in &attr_names {
            let value_of = |node: &XmlNode| {
                node.attrs
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone())
            };
            let vanilla_value = self.vanilla_found.then(|| {
                (
                    vanilla.and_then(value_of),
                    vanilla
                        .and_then(value_of)
                        .unwrap_or_else(|| "(absent)".to_owned()),
                )
            });
            let sides: Vec<(usize, Option<String>, String)> = mods
                .iter()
                .map(|(mi, node)| {
                    let value = value_of(node);
                    let summary = value.clone().unwrap_or_else(|| "(absent)".to_owned());
                    (*mi, value, summary)
                })
                .collect();
            if let Some(value) = self.picker.pick(
                &format!("{path}@{name}"),
                &format!("{path} @{name}"),
                vanilla_value.as_ref(),
                &sides,
            ) {
                out.attrs.push((name.clone(), value));
            }
        }
        // Text content (only when some side has any).
        let has_text = vanilla.is_some_and(|n| !n.text.trim().is_empty())
            || mods.iter().any(|(_, n)| !n.text.trim().is_empty());
        if has_text {
            let vanilla_text = self.vanilla_found.then(|| {
                (
                    vanilla.map(|n| n.text.clone()).filter(|t| !t.is_empty()),
                    vanilla.map_or_else(|| "(absent)".to_owned(), |n| truncate(n.text.trim(), 160)),
                )
            });
            let sides: Vec<(usize, Option<String>, String)> = mods
                .iter()
                .map(|(mi, node)| {
                    (
                        *mi,
                        Some(node.text.clone()).filter(|t| !t.is_empty()),
                        truncate(node.text.trim(), 160),
                    )
                })
                .collect();
            out.text = self
                .picker
                .pick(
                    &format!("{path}#text"),
                    &format!("{path} (text)"),
                    vanilla_text.as_ref(),
                    &sides,
                )
                .unwrap_or_default();
        }
        // Children by identity key, union order.
        let vanilla_children: Vec<(String, &XmlNode)> = vanilla.map_or_else(Vec::new, |node| {
            child_keys(&node.children)
                .into_iter()
                .zip(node.children.iter())
                .collect()
        });
        let mod_children: Vec<(usize, Vec<(String, &XmlNode)>)> = mods
            .iter()
            .map(|(mi, node)| {
                (
                    *mi,
                    child_keys(&node.children)
                        .into_iter()
                        .zip(node.children.iter())
                        .collect(),
                )
            })
            .collect();
        let mut keys: Vec<String> = Vec::new();
        for (key, _) in vanilla_children.iter().chain(
            mod_children
                .iter()
                .flat_map(|(_, children)| children.iter()),
        ) {
            if !keys.contains(key) {
                keys.push(key.clone());
            }
        }
        let mut merged_children: Vec<(String, XmlNode)> = Vec::new();
        for key in &keys {
            let vanilla_child = vanilla_children
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, node)| *node);
            let present: Vec<(usize, &XmlNode)> = mod_children
                .iter()
                .filter_map(|(mi, children)| {
                    children
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, node)| (*mi, *node))
                })
                .collect();
            let child_path = format!("{path}/{key}");
            let removed_by_some = present.len() < mods.len();
            // With vanilla, an absent child is a removal
            // change: recursing over only the present mods
            // would silently ignore it when they kept the
            // child vanilla. Whole-element pick instead —
            // removal auto-takes, removal-vs-change conflicts.
            let merged_child = if present.len() >= 2 && !(self.vanilla_found && removed_by_some) {
                // Recurse: granular attr/child picks instead
                // of one whole-element pick.
                Some(self.merge_node(&child_path, vanilla_child, &present))
            } else {
                let vanilla_value = self
                    .vanilla_found
                    .then(|| (vanilla_child.cloned(), node_summary(vanilla_child)));
                let sides: Vec<(usize, Option<XmlNode>, String)> = mods
                    .iter()
                    .map(|(mi, _)| {
                        let node = present.iter().find(|(m, _)| m == mi).map(|(_, node)| *node);
                        (*mi, node.cloned(), node_summary(node))
                    })
                    .collect();
                self.picker
                    .pick(&child_path, &child_path, vanilla_value.as_ref(), &sides)
            };
            if let Some(child) = merged_child {
                merged_children.push((key.clone(), child));
            }
        }
        self.apply_child_order(path, &vanilla_children, &mod_children, &mut merged_children);
        out.children = merged_children
            .into_iter()
            .map(|(_, child)| child)
            .collect();
        out
    }

    /// Child order is content (preset/item order): a mod
    /// that reorders vanilla children relative to each
    /// other auto-takes when it is the only distinct
    /// reorder, conflicts when several mods reorder
    /// differently. Only children present in vanilla and
    /// every mod take part; additions keep union position.
    fn apply_child_order(
        &mut self,
        path: &str,
        vanilla_children: &[(String, &XmlNode)],
        mod_children: &[(usize, Vec<(String, &XmlNode)>)],
        merged: &mut [(String, XmlNode)],
    ) {
        if !self.vanilla_found || mod_children.len() < 2 {
            return;
        }
        let common: Vec<&String> = vanilla_children
            .iter()
            .map(|(key, _)| key)
            .filter(|key| {
                mod_children
                    .iter()
                    .all(|(_, children)| children.iter().any(|(k, _)| k == *key))
            })
            .collect();
        if common.len() < 2 {
            return;
        }
        let vanilla_seq: Vec<String> = common.iter().map(|key| (*key).clone()).collect();
        let sides: Vec<(usize, Option<Vec<String>>, String)> = mod_children
            .iter()
            .map(|(mi, children)| {
                let seq: Vec<String> = children
                    .iter()
                    .map(|(key, _)| key)
                    .filter(|key| common.contains(key))
                    .cloned()
                    .collect();
                let summary = seq.join(", ");
                (*mi, Some(seq), summary)
            })
            .collect();
        if sides
            .iter()
            .all(|(_, seq, _)| seq.as_ref() == Some(&vanilla_seq))
        {
            return;
        }
        let vanilla_value = (Some(vanilla_seq.clone()), vanilla_seq.join(", "));
        let Some(picked) = self.picker.pick(
            &format!("{path}#order"),
            &format!("{path} (child order)"),
            Some(&vanilla_value),
            &sides,
        ) else {
            return;
        };
        // Re-sort only the common children among their
        // own positions; additions keep union position.
        let positions: Vec<usize> = merged
            .iter()
            .enumerate()
            .filter(|(_, (key, _))| common.contains(&key))
            .map(|(index, _)| index)
            .collect();
        let mut common_children: Vec<(String, XmlNode)> =
            positions.iter().map(|&i| merged[i].clone()).collect();
        common_children
            .sort_by_key(|(key, _)| picked.iter().position(|k| k == key).unwrap_or(usize::MAX));
        for (position, child) in positions.into_iter().zip(common_children) {
            merged[position] = child;
        }
    }
}

/// Detailed XML merge; `None` when any variant (or the
/// vanilla copy) is unparseable or root tags differ.
pub(super) fn merge_xml<S: std::hash::BuildHasher>(
    unit_key: &str,
    dest_s: &str,
    variants: &[(usize, Vec<u8>)],
    vanilla: Option<&[u8]>,
    choices: &HashMap<ConflictKey, Choice, S>,
    conflicts: &mut Vec<Conflict>,
) -> Option<DetailMerge> {
    let parsed: Vec<(usize, XmlNode)> = variants
        .iter()
        .map(|(mi, bytes)| crate::xml::parse(bytes).map(|node| (*mi, node)))
        .collect::<Option<Vec<_>>>()?;
    let root_tag = &parsed.first()?.1.tag;
    if parsed.iter().any(|(_, node)| &node.tag != root_tag) {
        return None;
    }
    let vanilla_node = match vanilla {
        Some(bytes) => Some(crate::xml::parse(bytes)?),
        None => None,
    };
    if vanilla_node
        .as_ref()
        .is_some_and(|node| &node.tag != root_tag)
    {
        return None;
    }
    let mut merge = XmlMerge {
        picker: Picker {
            unit_key,
            dest_s,
            kind: DetailKind::Xml,
            choices,
            entries: Vec::new(),
            conflicts,
            agreed: 0,
        },
        vanilla_found: vanilla_node.is_some(),
    };
    let mods: Vec<(usize, &XmlNode)> = parsed.iter().map(|(mi, node)| (*mi, node)).collect();
    let merged = merge.merge_node(root_tag, vanilla_node.as_ref(), &mods);
    // Render through the base document's trivia (vanilla,
    // else the first variant) so its comments/layout
    // survive and fragments inserted from non-base
    // sources carry their attached comments (grafts).
    // Verified by reparse; any failure falls back to the
    // canonical rendering, never a silently wrong file.
    let (text, carried_comments) =
        render_merged_xml(&merged, variants, vanilla).unwrap_or_else(|| {
            (
                crate::util::normalize_xml(&crate::util::to_us_ascii(&merged.render(0))),
                0,
            )
        });
    let identical = vanilla_node.as_ref() == Some(&merged);
    Some(DetailMerge {
        diff: AdbFileDiff {
            dest: dest_s.to_owned(),
            vanilla_found: vanilla_node.is_some(),
            entries: merge.picker.entries,
            deletions: Vec::new(),
            agreed: merge.picker.agreed,
            identical_to_vanilla: identical,
            preview: Some(text.clone()),
            carried_comments,
        },
        merged: text.into_bytes(),
    })
}

/// Trivia render of a detailed XML merge (see
/// `merge_xml`): base document + insertion grafts from
/// the non-base variants, verified by reparse against
/// the merged projection. `None` = canonical fallback.
fn render_merged_xml(
    merged: &XmlNode,
    variants: &[(usize, Vec<u8>)],
    vanilla: Option<&[u8]>,
) -> Option<(String, usize)> {
    use crate::xml::trivia::{collect_insertion_grafts, TriviaDoc};
    let (base_bytes, source_bytes): (&[u8], Vec<&[u8]>) = if let Some(bytes) = vanilla {
        (bytes, variants.iter().map(|(_, b)| b.as_slice()).collect())
    } else {
        let (first, rest) = variants.split_first()?;
        (
            first.1.as_slice(),
            rest.iter().map(|(_, b)| b.as_slice()).collect(),
        )
    };
    let mut doc = TriviaDoc::parse_bytes(base_bytes).ok()?;
    let baseline = doc.root()?.to_xml_node();
    if baseline.tag != merged.tag {
        return None;
    }
    let source_docs: Vec<(TriviaDoc, XmlNode)> = source_bytes
        .iter()
        .filter_map(|bytes| {
            let doc = TriviaDoc::parse_bytes(bytes).ok()?;
            let projection = doc.root()?.to_xml_node();
            Some((doc, projection))
        })
        .collect();
    let sources: Vec<(&TriviaDoc, &XmlNode)> = source_docs
        .iter()
        .map(|(doc, projection)| (doc, projection))
        .collect();
    let grafts = collect_insertion_grafts(&baseline, merged, &sources);
    let carried = grafts.iter().map(|graft| graft.comments).sum();
    if !doc.sync_from_typed_projection_with_grafts(&baseline, merged, grafts) {
        return None;
    }
    let rendered = doc.render();
    // Declaration/encoding: keep the base document's;
    // a missing or us-ascii declaration gets the
    // canonical header + entity escaping, as before.
    let text = if rendered.trim_start().starts_with("<?xml")
        && !rendered
            .trim_start()
            .starts_with("<?xml version=\"1.0\" encoding=\"us-ascii\"?>")
    {
        rendered
    } else if rendered.trim_start().starts_with("<?xml") {
        crate::util::to_us_ascii(&rendered).into_owned()
    } else {
        format!(
            "{}\n{}",
            crate::util::XML_HEADER,
            crate::util::to_us_ascii(&rendered)
        )
    };
    let reparsed = crate::xml::parse(text.as_bytes())?;
    // Whitespace-only text is layout, not content: the
    // graft/sync indentation may add or drop it. Any
    // non-whitespace text must match exactly.
    fn same(a: &XmlNode, b: &XmlNode) -> bool {
        a.tag == b.tag
            && a.attrs == b.attrs
            && (a.text == b.text || (a.text.trim().is_empty() && b.text.trim().is_empty()))
            && a.children.len() == b.children.len()
            && a.children.iter().zip(&b.children).all(|(x, y)| same(x, y))
    }
    same(&reparsed, merged).then_some((text, carried))
}

// ── Lua ──────────────────────────────────────────────────────

/// One edit hunk against vanilla lines:
/// replace `vanilla[start..end]` with `lines`.
struct Hunk {
    start: usize,
    end: usize,
    lines: Vec<String>,
}

/// LCS-based line diff; `None` past the size cap (the
/// caller falls back to whole-file + manual editor).
fn diff_hunks(vanilla: &[&str], edited: &[&str]) -> Option<Vec<Hunk>> {
    const MAX_LINES: usize = 3000;
    if vanilla.len() > MAX_LINES || edited.len() > MAX_LINES {
        return None;
    }
    // LCS lengths table.
    let mut lcs = vec![vec![0u32; edited.len() + 1]; vanilla.len() + 1];
    for i in (0..vanilla.len()).rev() {
        for j in (0..edited.len()).rev() {
            lcs[i][j] = if vanilla[i] == edited[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < vanilla.len() || j < edited.len() {
        if i < vanilla.len() && j < edited.len() && vanilla[i] == edited[j] {
            i += 1;
            j += 1;
            continue;
        }
        let start = i;
        let mut lines = Vec::new();
        while i < vanilla.len() || j < edited.len() {
            if i < vanilla.len() && j < edited.len() && vanilla[i] == edited[j] {
                break;
            }
            if j < edited.len() && (i == vanilla.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
                lines.push(edited[j].to_owned());
                j += 1;
            } else {
                i += 1;
            }
        }
        hunks.push(Hunk {
            start,
            end: i,
            lines,
        });
    }
    Some(hunks)
}

/// Detailed Lua merge: non-overlapping hunks from several
/// mods auto-merge, overlapping distinct hunks conflict
/// per group. Needs vanilla (without it there is no base
/// to diff against; whole-file pick + manual editor).
pub(super) fn merge_lua<S: std::hash::BuildHasher>(
    unit_key: &str,
    dest_s: &str,
    variants: &[(usize, Vec<u8>)],
    vanilla: Option<&[u8]>,
    choices: &HashMap<ConflictKey, Choice, S>,
    conflicts: &mut Vec<Conflict>,
) -> Option<DetailMerge> {
    let vanilla_text = std::str::from_utf8(vanilla?).ok()?;
    let vanilla_lines: Vec<&str> = vanilla_text.lines().collect();
    let mut per_mod: Vec<(usize, Vec<Hunk>)> = Vec::new();
    for (mi, bytes) in variants {
        let text = std::str::from_utf8(bytes).ok()?;
        let lines: Vec<&str> = text.lines().collect();
        per_mod.push((*mi, diff_hunks(&vanilla_lines, &lines)?));
    }
    // Group overlapping hunks across mods.
    struct Group {
        start: usize,
        end: usize,
        hunks: Vec<(usize, usize)>, // (mod index, hunk index)
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut all: Vec<(usize, usize, usize, usize)> = per_mod
        .iter()
        .flat_map(|(mi, hunks)| {
            hunks
                .iter()
                .enumerate()
                .map(move |(hi, h)| (h.start, h.end, *mi, hi))
        })
        .collect();
    all.sort_unstable();
    for (start, end, mi, hi) in all {
        match groups.last_mut() {
            Some(group) if start < group.end || (start == group.start && end == group.end) => {
                group.end = group.end.max(end);
                group.hunks.push((mi, hi));
            }
            _ => groups.push(Group {
                start,
                end,
                hunks: vec![(mi, hi)],
            }),
        }
    }
    let mut picker = Picker {
        unit_key,
        dest_s,
        kind: DetailKind::Lua,
        choices,
        entries: Vec::new(),
        conflicts,
        agreed: 0,
    };
    let mut out_lines: Vec<String> = Vec::new();
    let mut cursor = 0;
    for (gi, group) in groups.iter().enumerate() {
        out_lines.extend(
            vanilla_lines[cursor..group.start]
                .iter()
                .map(|line| (*line).to_owned()),
        );
        // Each mod's outcome for this group: its hunks
        // applied to the vanilla slice; no hunk = vanilla.
        let outcome = |mi: usize| -> Vec<String> {
            let mut lines = Vec::new();
            let mut at = group.start;
            if let Some((_, hunks)) = per_mod.iter().find(|(m, _)| *m == mi) {
                for (hmi, hi) in &group.hunks {
                    if *hmi == mi {
                        let hunk = &hunks[*hi];
                        lines.extend(
                            vanilla_lines[at..hunk.start]
                                .iter()
                                .map(|line| (*line).to_owned()),
                        );
                        lines.extend(hunk.lines.iter().cloned());
                        at = hunk.end;
                    }
                }
            }
            lines.extend(
                vanilla_lines[at..group.end]
                    .iter()
                    .map(|line| (*line).to_owned()),
            );
            lines
        };
        let vanilla_slice: Vec<String> = vanilla_lines[group.start..group.end]
            .iter()
            .map(|line| (*line).to_owned())
            .collect();
        let sides: Vec<(usize, Option<Vec<String>>, String)> = per_mod
            .iter()
            .map(|(mi, _)| {
                let lines = outcome(*mi);
                let summary = truncate(&lines.join("\n"), 240);
                (*mi, Some(lines), summary)
            })
            .collect();
        let vanilla_value = (
            Some(vanilla_slice.clone()),
            truncate(&vanilla_slice.join("\n"), 240),
        );
        let title = format!(
            "lines {}–{}",
            group.start + 1,
            group.end.max(group.start + 1)
        );
        let picked = picker.pick(&format!("hunk{gi}"), &title, Some(&vanilla_value), &sides);
        out_lines.extend(picked.unwrap_or_default());
        cursor = group.end;
    }
    out_lines.extend(
        vanilla_lines[cursor..]
            .iter()
            .map(|line| (*line).to_owned()),
    );
    let mut text = out_lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    Some(DetailMerge {
        diff: AdbFileDiff {
            dest: dest_s.to_owned(),
            vanilla_found: true,
            entries: picker.entries,
            deletions: Vec::new(),
            agreed: picker.agreed,
            // Line-ending normalization is not a change:
            // CRLF vanilla merged unchanged is identical.
            identical_to_vanilla: {
                let mut normalized = vanilla_lines.join("\n");
                if !normalized.is_empty() {
                    normalized.push('\n');
                }
                text == normalized
            },
            preview: Some(text.clone()),
            carried_comments: 0,
        },
        merged: text.into_bytes(),
    })
}
