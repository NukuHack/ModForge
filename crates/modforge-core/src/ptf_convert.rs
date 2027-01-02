//! PTF converter: a vanilla-named whole-table XML override
//! (`Libs/Tables/rpg/perk.xml`) becomes a patched table
//! (`Libs/Tables/rpg/perk__<modid>.xml`) holding only the
//! rows that differ from the base game — the Warbox "Save
//! Patch File" shape ("only include entries that differ to
//! the base game", vawser/Warbox README). Whole differing
//! rows are emitted, never attribute-level patches: no
//! source (Warbox, the modding.wiki / official-wiki PTF
//! material, community guides) documents attribute-level
//! patch semantics, so a partial row might silently reset
//! the attributes it omits.
//!
//! Deletions are the hard edge, and no source answers them:
//! a patch table has no known way to express "this vanilla
//! row is gone", and whether a zero-row patch deletes every
//! row or is ignored is untested in game (the
//! perk-exclusivity removal case). So removal is never
//! silent and never guessed:
//!
//! - [`RemovalPolicy::KeepFull`] (default): a table whose
//!   mod copy removes vanilla rows stays a full override,
//!   with a named warning listing the removed rows; other
//!   tables still convert.
//! - [`RemovalPolicy::DropRemovals`]: convert anyway; the
//!   removed rows come back from vanilla. Explicit opt-in,
//!   still warned by name.
//! - [`RemovalPolicy::Refuse`]: any removal refuses the
//!   whole conversion with the tables named.
//!
//! Delete-all (the mod copy has no effective rows — dummy
//! empty-id rows do not count — while vanilla has rows) is
//! stricter: it keeps the full override under every policy
//! except `Refuse`, which refuses. Converting it to a
//! zero-row patch would gamble the mod's whole effect on
//! the unanswered question.
//!
//! Plan first ([`plan_convert_ptf`]): exact files, row
//! counts and warnings, originals untouched. Apply
//! ([`apply_convert_ptf`]) re-checks every source
//! fingerprint, backs originals up before writing, rolls
//! back on any failure, and re-runs the PTF checker — a
//! conversion that introduces a new checker error is
//! rolled back and reported, never left in place.
//! Non-table XML and localisation patches are not touched;
//! existing `__<mod>` patch tables are counted, not merged
//! into (a converted table whose patch name is taken stays
//! a full override with a named warning).

use crate::error::{Error, Result};
use crate::paths::existing_child_ci;
use crate::util::Fingerprint;
use crate::validate::{is_patch_table_name, is_table_xml};
use crate::xml::XmlNode;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

/// What to do when a mod table removes vanilla rows a
/// patch cannot express deleting. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemovalPolicy {
    /// Keep that table a full override (named warning);
    /// convert the rest.
    #[default]
    KeepFull,
    /// Convert anyway; removed rows return from vanilla
    /// (named warning). Never applies to delete-all.
    DropRemovals,
    /// Refuse the whole conversion, tables named.
    Refuse,
}

impl RemovalPolicy {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "keep-full" => Some(Self::KeepFull),
            "drop" => Some(Self::DropRemovals),
            "refuse" => Some(Self::Refuse),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeepFull => "keep-full",
            Self::DropRemovals => "drop",
            Self::Refuse => "refuse",
        }
    }
}

/// One vanilla-named table's conversion verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableAction {
    /// Replace the full override with this patch inner path
    /// (same container: loose dir or pak).
    Convert { patch_inner: String },
    /// Byte-for-byte row-identical to vanilla: the override
    /// does nothing and is dropped.
    DropIdentical,
    /// Left exactly as shipped, for the named reason.
    KeepFull { reason: String },
}

#[derive(Debug, Clone)]
pub struct TableConversion {
    /// Display location: `Data/Libs/Tables/rpg/perk.xml`
    /// loose, or `Data/mymod.pak:Libs/Tables/rpg/perk.xml`.
    pub location: String,
    /// Inner (pak-namespace) path of the full override.
    pub inner: String,
    pub action: TableAction,
    pub changed_rows: usize,
    pub new_rows: usize,
    /// Vanilla rows the mod copy removes (sample in
    /// `warnings`); a patch cannot express these.
    pub removed_rows: usize,
    /// Empty-identity dummy rows dropped from the patch
    /// (or with the identical override).
    pub dummy_rows: usize,
    pub warnings: Vec<String>,
}

impl TableConversion {
    #[must_use]
    pub fn describe(&self) -> String {
        let counts = format!(
            "{} changed, {} new, {} removed, {} dummy row(s)",
            self.changed_rows, self.new_rows, self.removed_rows, self.dummy_rows
        );
        match &self.action {
            TableAction::Convert { patch_inner } => {
                format!("convert {} -> {patch_inner} ({counts})", self.location)
            }
            TableAction::DropIdentical => {
                format!(
                    "drop {} (row-identical to vanilla; {counts})",
                    self.location
                )
            }
            TableAction::KeepFull { reason } => {
                format!(
                    "keep {} as full override: {reason} ({counts})",
                    self.location
                )
            }
        }
    }
}

/// A loose-file operation inside the mod folder.
#[derive(Debug, Clone)]
enum LooseOp {
    Delete { rel: String, expected: Fingerprint },
    Create { rel: String, bytes: Vec<u8> },
}

/// One entry operation inside a pak.
#[derive(Debug, Clone)]
enum PakOp {
    Remove {
        inner: String,
        expected: Fingerprint,
    },
    Add {
        inner: String,
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone)]
struct PakPlan {
    rel: String,
    expected: Fingerprint,
    ops: Vec<PakOp>,
}

/// The dry-run plan: everything apply will do, decided.
/// Originals are untouched until [`apply_convert_ptf`].
#[derive(Debug)]
pub struct ConvertPlan {
    pub mod_id: String,
    /// Where vanilla tables were read from, for display.
    pub vanilla_source: String,
    pub removals: RemovalPolicy,
    pub tables: Vec<TableConversion>,
    /// Plan-wide warnings (modid fallback, untouched
    /// shapes); per-table warnings ride on the tables.
    pub warnings: Vec<String>,
    /// Existing `__<mod>` patch tables left untouched.
    pub untouched_patch_tables: usize,
    loose_ops: Vec<LooseOp>,
    pak_plans: Vec<PakPlan>,
}

impl ConvertPlan {
    /// Tables that will actually change on apply (convert
    /// or drop), plus 0-byte `.tbl` drops riding along.
    #[must_use]
    pub fn actionable(&self) -> usize {
        self.tables
            .iter()
            .filter(|t| !matches!(t.action, TableAction::KeepFull { .. }))
            .count()
    }

    #[must_use]
    pub fn has_work(&self) -> bool {
        !self.loose_ops.is_empty() || self.pak_plans.iter().any(|p| !p.ops.is_empty())
    }

    /// The exact plan, one line per table plus warnings —
    /// what the CLI prints and the GUI modal shows.
    #[must_use]
    pub fn describe_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "PTF conversion for mod {} against {} (removals: {})",
            self.mod_id,
            self.vanilla_source,
            self.removals.as_str()
        )];
        if self.tables.is_empty() {
            lines.push("no vanilla-named table XML overrides found".to_owned());
        }
        for table in &self.tables {
            lines.push(table.describe());
            for warning in &table.warnings {
                lines.push(format!("  warning: {warning}"));
            }
        }
        for warning in &self.warnings {
            lines.push(format!("warning: {warning}"));
        }
        if self.untouched_patch_tables > 0 {
            lines.push(format!(
                "{} existing patch table(s) left untouched",
                self.untouched_patch_tables
            ));
        }
        lines
    }
}

#[derive(Debug, Default)]
pub struct ConvertOutcome {
    /// What was done, one line per table / file.
    pub applied: Vec<String>,
    pub warnings: Vec<String>,
    /// Checker summary after conversion, e.g.
    /// `checker after conversion: 0 error(s), 1 warning(s), 2 info`.
    pub validation: String,
}

// ── Vanilla source ───────────────────────────────────────

enum VanillaSource {
    /// Game/Data dir or a single pak: `(pak, entry index)`
    /// in lexicographic order; the last pak holding a path
    /// wins, like the game's mount order.
    Paks(Vec<(PathBuf, Vec<(String, u64)>)>),
    /// Extracted tree root holding `Libs/Tables/…`.
    Extracted(PathBuf),
    /// The `Tables` directory itself.
    TablesDir(PathBuf),
}

impl VanillaSource {
    fn describe(&self, given: &Path) -> String {
        match self {
            Self::Paks(paks) if paks.len() == 1 => paks[0].0.display().to_string(),
            Self::Paks(paks) => format!("{} ({} paks)", given.display(), paks.len()),
            Self::Extracted(_) | Self::TablesDir(_) => given.display().to_string(),
        }
    }

    fn read_table(&self, inner: &str) -> Option<Vec<u8>> {
        match self {
            Self::Paks(paks) => {
                let (pak, _) = paks.iter().rev().find(|(_, index)| {
                    index
                        .iter()
                        .any(|(name, _)| name.replace('\\', "/").eq_ignore_ascii_case(inner))
                })?;
                crate::pak::read_entry(pak, inner).ok().flatten()
            }
            Self::Extracted(root) => read_ci_path(root, inner),
            Self::TablesDir(dir) => {
                let rest = inner.get("libs/tables/".len()..)?;
                read_ci_path(dir, rest)
            }
        }
    }
}

/// Resolve a user-supplied vanilla source: a `Tables.pak`
/// file, a game dir (`Data/*.pak`), a `Data` dir, an
/// extracted root (`Libs/Tables/…`), or a `Tables` dir.
fn resolve_vanilla(path: &Path) -> Result<VanillaSource> {
    if path.is_file() {
        let index = crate::pak::entry_index(path)?;
        return Ok(VanillaSource::Paks(vec![(path.to_path_buf(), index)]));
    }
    if !path.is_dir() {
        return Err(Error::msg(format!(
            "vanilla source not found: {} (pass the game folder, its Data folder, Tables.pak, or an extracted Libs/Tables tree)",
            path.display()
        )));
    }
    // Game dir first, then the dir itself as Data/.
    for candidate in [existing_child_ci(path, "Data"), path.to_path_buf()] {
        let mut paks: Vec<PathBuf> = std::fs::read_dir(&candidate)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| {
                        p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !paks.is_empty() {
            paks.sort();
            let mut indexed = Vec::with_capacity(paks.len());
            for pak in paks {
                // An unreadable vanilla pak is named, not
                // silently skipped: diffing against a partial
                // vanilla would invent "new" rows.
                let index = crate::pak::entry_index(&pak).map_err(|e| {
                    Error::msg(format!("vanilla pak {} unreadable: {e}", pak.display()))
                })?;
                indexed.push((pak, index));
            }
            return Ok(VanillaSource::Paks(indexed));
        }
    }
    let libs = existing_child_ci(path, "Libs");
    if existing_child_ci(&libs, "Tables").is_dir() {
        return Ok(VanillaSource::Extracted(path.to_path_buf()));
    }
    if path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("Tables"))
    {
        return Ok(VanillaSource::TablesDir(path.to_path_buf()));
    }
    Err(Error::msg(format!(
        "no vanilla tables under {} (expected Data/*.pak, Tables.pak, or Libs/Tables/)",
        path.display()
    )))
}

/// Read `inner` (slash form) under `root`, resolving each
/// component case-insensitively like the game FS.
fn read_ci_path(root: &Path, inner: &str) -> Option<Vec<u8>> {
    let mut current = root.to_path_buf();
    for part in inner.split('/').filter(|p| !p.is_empty()) {
        current = existing_child_ci(&current, part);
    }
    std::fs::read(current).ok()
}

// ── Row model ────────────────────────────────────────────

/// One row's identity within its table. `key` is
/// `group␟tag␟identity`, all case-folded except the
/// identity value, which is verbatim (ids are).
struct RowInfo {
    key: String,
    display: String,
    fingerprint: String,
    dummy: bool,
}

/// Canonical row fingerprint: tag/attr names case-folded,
/// attrs sorted, children in order, text trimmed. Two rows
/// with the same fingerprint are the same row however the
/// author formatted them; attribute *values* stay verbatim
/// (`1.0` vs `1` is a change, and including the row is the
/// safe side).
fn fingerprint(node: &XmlNode, out: &mut String) {
    out.push('<');
    out.push_str(&node.tag.to_ascii_lowercase());
    let mut attrs: Vec<(String, &str)> = node
        .attrs
        .iter()
        .map(|(n, v)| (n.to_ascii_lowercase(), v.as_str()))
        .collect();
    attrs.sort();
    for (name, value) in attrs {
        out.push(' ');
        out.push_str(&name);
        out.push('=');
        out.push_str(value);
    }
    out.push('>');
    out.push_str(node.text.trim());
    for child in &node.children {
        fingerprint(child, out);
    }
    out.push_str("</>");
}

fn node_fingerprint(node: &XmlNode) -> String {
    let mut out = String::new();
    fingerprint(node, &mut out);
    out
}

/// Generic identity attribute ranking, same as detailed
/// merge (`mod_merge::detail::identity_attr`): guid beats
/// id beats name. Registered tables use the registry
/// identity instead (composite keys included).
fn identity_attr(node: &XmlNode) -> Option<(&str, &str)> {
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

fn registered_entry(tag: &str) -> Option<&'static crate::model::ItemEntry> {
    crate::model::ItemEntry::by_xml_obj_name(tag).or_else(|| {
        crate::model::ItemEntry::all()
            .iter()
            .find(|e| e.xml_obj_name.eq_ignore_ascii_case(tag))
    })
}

/// Groups of a table document: `<database>` children, or
/// the root itself as the single group (`<buffs>…` shape
/// some tools ship). Returns `(is_database, groups)`.
fn groups_of(root: &XmlNode) -> (bool, Vec<&XmlNode>) {
    if root.tag.eq_ignore_ascii_case("database") {
        (true, root.children.iter().collect())
    } else {
        (false, vec![root])
    }
}

/// Classify one row. `Err(reason)` = a shape conversion
/// must not guess at (foreign registered row).
fn row_info(group: &XmlNode, row: &XmlNode) -> std::result::Result<RowInfo, String> {
    let fp = node_fingerprint(row);
    let (identity, dummy, unkeyed) = match registered_entry(&row.tag) {
        Some(entry) => {
            if !entry.parent_name.eq_ignore_ascii_case(&group.tag) {
                return Err(format!(
                    "<{}> rows belong in <{}>, not <{}> (foreign table row; the checker flags this as an error)",
                    row.tag, entry.parent_name, group.tag
                ));
            }
            let id = entry.id_of(row);
            let dummy = crate::model::empty_identity_id(&id);
            (id, dummy, false)
        }
        None => match identity_attr(row) {
            Some((name, value)) => (format!("{name}={value}"), false, false),
            None => (format!("unkeyed:{fp}"), false, true),
        },
    };
    Ok(RowInfo {
        key: format!(
            "{}\u{1f}{}\u{1f}{identity}",
            group.tag.to_ascii_lowercase(),
            row.tag.to_ascii_lowercase()
        ),
        display: if unkeyed {
            format!("<{}> (no identity attribute)", row.tag)
        } else {
            format!("<{}> {identity}", row.tag)
        },
        fingerprint: fp,
        dummy,
    })
}

struct Diff {
    /// Patch groups (only groups carrying rows, or whose
    /// attrs differ from vanilla).
    patch_groups: Vec<XmlNode>,
    changed: usize,
    new_rows: usize,
    removed: Vec<String>,
    dummy: usize,
    identical: bool,
    delete_all: bool,
    /// Root/group attributes differ from vanilla.
    attrs_differ: bool,
    warnings: Vec<String>,
}

/// Diff one mod table against its vanilla counterpart.
/// `Err(reason)` keeps the full override.
fn diff_table(mod_root: &XmlNode, vanilla_root: &XmlNode) -> std::result::Result<Diff, String> {
    let (_, mod_groups) = groups_of(mod_root);
    let (_, vanilla_groups) = groups_of(vanilla_root);
    let mut warnings = Vec::new();
    if !mod_root.text.trim().is_empty() && mod_root.text.trim() != vanilla_root.text.trim() {
        return Err("root element text differs from vanilla; a patch cannot express it".into());
    }
    let root_attrs_differ = node_fingerprint(&XmlNode {
        tag: mod_root.tag.clone(),
        attrs: mod_root.attrs.clone(),
        children: Vec::new(),
        text: String::new(),
    }) != node_fingerprint(&XmlNode {
        tag: vanilla_root.tag.clone(),
        attrs: vanilla_root.attrs.clone(),
        children: Vec::new(),
        text: String::new(),
    });
    if root_attrs_differ {
        warnings.push(
            "root element attributes differ from vanilla; carried into the patch as-is (unverified that the patch loader applies them)"
                .to_owned(),
        );
    }

    // Vanilla index: key -> fingerprints (duplicates kept:
    // a mod row matching any vanilla copy is unchanged).
    let mut vanilla_rows: HashMap<String, Vec<String>> = HashMap::new();
    let mut vanilla_display: BTreeMap<String, String> = BTreeMap::new();
    let mut vanilla_total = 0usize;
    let mut vanilla_dummies = 0usize;
    for group in &vanilla_groups {
        for row in &group.children {
            let info = row_info(group, row)?;
            if info.dummy {
                vanilla_dummies += 1;
                continue;
            }
            vanilla_total += 1;
            vanilla_display
                .entry(info.key.clone())
                .or_insert(info.display);
            vanilla_rows
                .entry(info.key)
                .or_default()
                .push(info.fingerprint);
        }
    }
    if vanilla_dummies > 0 {
        warnings.push(format!(
            "vanilla table itself carries {vanilla_dummies} empty-identity dummy row(s); ignored"
        ));
    }
    let vanilla_group_attrs: HashMap<String, String> = vanilla_groups
        .iter()
        .map(|g| {
            (
                g.tag.to_ascii_lowercase(),
                node_fingerprint(&XmlNode {
                    tag: g.tag.clone(),
                    attrs: g.attrs.clone(),
                    children: Vec::new(),
                    text: String::new(),
                }),
            )
        })
        .collect();

    let mut diff = Diff {
        patch_groups: Vec::new(),
        changed: 0,
        new_rows: 0,
        removed: Vec::new(),
        dummy: 0,
        identical: false,
        delete_all: false,
        attrs_differ: root_attrs_differ,
        warnings,
    };
    let mut mod_keys: BTreeSet<String> = BTreeSet::new();
    let mut mod_effective = 0usize;
    for group in &mod_groups {
        if !group.text.trim().is_empty() {
            return Err(format!(
                "<{}> group carries text; a patch cannot express it",
                group.tag
            ));
        }
        // Duplicate identities inside one group: identical
        // copies dedupe (warned); differing copies are a
        // shape a patch cannot be trusted with.
        let mut seen: HashMap<String, String> = HashMap::new();
        let mut patch_rows: Vec<XmlNode> = Vec::new();
        for row in &group.children {
            let info = row_info(group, row)?;
            if info.dummy {
                diff.dummy += 1;
                continue;
            }
            mod_effective += 1;
            if let Some(previous) = seen.get(&info.key) {
                if *previous == info.fingerprint {
                    diff.warnings.push(format!(
                        "duplicate identical row {} deduplicated",
                        info.display
                    ));
                    continue;
                }
                return Err(format!(
                    "duplicate differing rows for {}: a patch cannot be trusted to reproduce which copy wins",
                    info.display
                ));
            }
            seen.insert(info.key.clone(), info.fingerprint.clone());
            mod_keys.insert(info.key.clone());
            match vanilla_rows.get(&info.key) {
                None => {
                    diff.new_rows += 1;
                    patch_rows.push(row.clone());
                }
                Some(copies) if copies.contains(&info.fingerprint) => {}
                Some(_) => {
                    diff.changed += 1;
                    patch_rows.push(row.clone());
                }
            }
        }
        let group_attrs_differ = vanilla_group_attrs
            .get(&group.tag.to_ascii_lowercase())
            .is_none_or(|vanilla| {
                *vanilla
                    != node_fingerprint(&XmlNode {
                        tag: group.tag.clone(),
                        attrs: group.attrs.clone(),
                        children: Vec::new(),
                        text: String::new(),
                    })
            });
        if group_attrs_differ {
            diff.attrs_differ = true;
        }
        if group_attrs_differ && vanilla_group_attrs.contains_key(&group.tag.to_ascii_lowercase()) {
            diff.warnings.push(format!(
                "<{}> group attributes differ from vanilla; carried into the patch as-is (unverified that the patch loader applies them)",
                group.tag
            ));
        }
        if !patch_rows.is_empty() || group_attrs_differ {
            // A group that only differs in attrs ships empty
            // but present, so the attrs at least reach the
            // patch file.
            diff.patch_groups.push(XmlNode {
                tag: group.tag.clone(),
                attrs: group.attrs.clone(),
                children: patch_rows,
                text: String::new(),
            });
        }
    }
    for (key, display) in &vanilla_display {
        if !mod_keys.contains(key) {
            diff.removed.push(display.clone());
        }
    }
    diff.delete_all = vanilla_total > 0 && mod_effective == 0;
    diff.identical =
        diff.changed == 0 && diff.new_rows == 0 && diff.removed.is_empty() && !diff.attrs_differ;
    Ok(diff)
}

/// Render the patch document in the mod file's own shape
/// (`<database>` root or single group), canonical layout.
fn render_patch(mod_root: &XmlNode, patch_groups: Vec<XmlNode>) -> Vec<u8> {
    let (is_database, _) = groups_of(mod_root);
    let root = if is_database {
        XmlNode {
            tag: mod_root.tag.clone(),
            attrs: mod_root.attrs.clone(),
            children: patch_groups,
            text: String::new(),
        }
    } else {
        // Single-group shape: exactly the one group (a
        // group-root mod file has one group by construction;
        // extra groups cannot occur here).
        patch_groups.into_iter().next().unwrap_or_else(|| XmlNode {
            tag: mod_root.tag.clone(),
            attrs: mod_root.attrs.clone(),
            children: Vec::new(),
            text: String::new(),
        })
    };
    crate::util::normalize_xml(&crate::util::to_us_ascii(&root.render(0))).into_bytes()
}

// ── Planning ─────────────────────────────────────────────

/// One shipped table XML occurrence (loose or in a pak),
/// with its sibling `.tbl` state in the same container.
struct Occurrence {
    location: String,
    inner: String,
    bytes: Vec<u8>,
    /// Container identity: `None` loose, `Some(pak rel)`.
    pak: Option<String>,
    /// Loose rel path (`Data/Libs/Tables/…`) when loose.
    loose_rel: Option<String>,
    /// Patch inner path already taken in this container.
    patch_taken: bool,
    /// Patch `.tbl` shadow already present (orphan shadow):
    /// conversion keeps it instead of recreating it.
    shadow_taken: bool,
    /// Sibling vanilla-named `.tbl`: `Some(size)`.
    sibling_tbl: Option<u64>,
}

fn patch_inner_for(inner: &str, mod_id: &str) -> String {
    let normalized = inner.replace('\\', "/");
    let (dir, file) = normalized
        .rfind('/')
        .map_or(("", normalized.as_str()), |i| {
            (&normalized[..=i], &normalized[i + 1..])
        });
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    format!("{dir}{stem}__{mod_id}.xml")
}

fn sibling_tbl_inner(inner: &str) -> String {
    let normalized = inner.replace('\\', "/");
    match normalized.rfind('.') {
        Some(i) => format!("{}.tbl", &normalized[..i]),
        None => format!("{normalized}.tbl"),
    }
}

fn strip_data_prefix(rel: &str) -> Option<&str> {
    rel.get(..5)
        .filter(|p| p.eq_ignore_ascii_case("data/"))
        .map(|_| &rel[5..])
}

/// Plan a conversion. `vanilla` is the game folder, its
/// `Data` folder, `Tables.pak`, or an extracted tables
/// tree. Nothing is written.
pub fn plan_convert_ptf(
    mod_dir: &Path,
    vanilla: &Path,
    removals: RemovalPolicy,
) -> Result<ConvertPlan> {
    if !mod_dir.is_dir() {
        return Err(Error::msg(format!(
            "mod folder not found: {}",
            mod_dir.display()
        )));
    }
    let source = resolve_vanilla(vanilla)?;
    let mut warnings = Vec::new();
    let manifest_id = std::fs::read(existing_child_ci(mod_dir, "mod.manifest"))
        .ok()
        .and_then(|bytes| crate::services::parse_manifest(&bytes))
        .map(|m| m.id)
        .filter(|id| !id.trim().is_empty());
    let mod_id = if let Some(id) = manifest_id {
        id
    } else {
        let folder = crate::util::os_string(mod_dir.file_name());
        warnings.push(format!(
            "no usable mod.manifest modid; patch suffix uses the folder name '{folder}'"
        ));
        folder
    };

    // Scan loose Data/ files + Data/*.pak entries, mirroring
    // the checker (staging is export scratch, never shipped).
    let mut occurrences: Vec<Occurrence> = Vec::new();
    let mut untouched_patch_tables = 0usize;
    let mut loose_names: BTreeSet<String> = BTreeSet::new();
    let mut loose_tbls: BTreeMap<String, (String, u64)> = BTreeMap::new();
    let mut files = Vec::new();
    crate::pak::collect_files(mod_dir, &mut files);
    files.sort();
    let mut pak_rels: Vec<(String, PathBuf)> = Vec::new();
    for file in &files {
        let Ok(rel) = file.strip_prefix(mod_dir) else {
            continue;
        };
        let rel = crate::util::slash_path(rel);
        if crate::paths::is_stage_rel(&rel) {
            continue;
        }
        let Some(inner) = strip_data_prefix(&rel) else {
            continue;
        };
        if crate::util::ends_with_ignore_case(&rel, ".pak") {
            if !inner.contains('/') {
                pak_rels.push((rel, file.clone()));
            }
            continue;
        }
        loose_names.insert(inner.to_ascii_lowercase());
        if is_table_xml(inner) {
            if is_patch_table_name(inner) {
                untouched_patch_tables += 1;
            } else if let Ok(bytes) = std::fs::read(file) {
                occurrences.push(Occurrence {
                    location: rel.clone(),
                    inner: inner.to_owned(),
                    bytes,
                    pak: None,
                    loose_rel: Some(rel),
                    patch_taken: false,
                    shadow_taken: false,
                    sibling_tbl: None,
                });
            }
        } else if crate::util::ends_with_ignore_case(inner, ".tbl")
            && is_table_xml(&format!("{inner}.xml"))
        {
            let size = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
            loose_tbls.insert(inner.to_ascii_lowercase(), (rel, size));
        }
    }
    for occurrence in &mut occurrences {
        occurrence.patch_taken =
            loose_names.contains(&patch_inner_for(&occurrence.inner, &mod_id).to_ascii_lowercase());
        occurrence.shadow_taken = loose_names.contains(
            &sibling_tbl_inner(&patch_inner_for(&occurrence.inner, &mod_id)).to_ascii_lowercase(),
        );
        occurrence.sibling_tbl = loose_tbls
            .get(&sibling_tbl_inner(&occurrence.inner).to_ascii_lowercase())
            .map(|(_, size)| *size);
    }

    // Pak occurrences. Duplicate inner names inside one pak
    // make a rewrite unsafe (write_pak rejects them), so
    // those tables keep full with the reason named.
    let mut pak_plans: BTreeMap<String, PakPlan> = BTreeMap::new();
    let mut pak_duplicate_tables: BTreeSet<String> = BTreeSet::new();
    for (rel, path) in &pak_rels {
        let index = crate::pak::entry_index(path)
            .map_err(|e| Error::msg(format!("pak {rel} unreadable: {e}")))?;
        let names: BTreeSet<String> = index
            .iter()
            .map(|(n, _)| n.replace('\\', "/").to_ascii_lowercase())
            .collect();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (name, _) in &index {
            let lower = name.replace('\\', "/").to_ascii_lowercase();
            if !seen.insert(lower.clone()) && is_table_xml(&lower) {
                pak_duplicate_tables.insert(format!("{rel}:{lower}"));
            }
        }
        let tbl_sizes: BTreeMap<String, u64> = index
            .iter()
            .map(|(n, size)| (n.replace('\\', "/").to_ascii_lowercase(), *size))
            .collect();
        let entries = crate::pak::read_entries_filtered(path, |name| {
            let normalized = name.replace('\\', "/");
            is_table_xml(&normalized) && !is_patch_table_name(&normalized)
        })
        .map_err(|e| Error::msg(format!("pak {rel} unreadable: {e}")))?;
        untouched_patch_tables += index
            .iter()
            .filter(|(n, _)| {
                let normalized = n.replace('\\', "/");
                is_table_xml(&normalized) && is_patch_table_name(&normalized)
            })
            .count();
        for entry in entries {
            let inner = entry.name.replace('\\', "/");
            occurrences.push(Occurrence {
                location: format!("{rel}:{inner}"),
                patch_taken: names.contains(&patch_inner_for(&inner, &mod_id).to_ascii_lowercase()),
                shadow_taken: names.contains(
                    &sibling_tbl_inner(&patch_inner_for(&inner, &mod_id)).to_ascii_lowercase(),
                ),
                sibling_tbl: tbl_sizes
                    .get(&sibling_tbl_inner(&inner).to_ascii_lowercase())
                    .copied(),
                inner,
                bytes: entry.data,
                pak: Some(rel.clone()),
                loose_rel: None,
            });
        }
        let fingerprint = fingerprint_file(path)?;
        pak_plans.insert(
            rel.clone(),
            PakPlan {
                rel: rel.clone(),
                expected: fingerprint,
                ops: Vec::new(),
            },
        );
    }
    occurrences.sort_by(|a, b| a.location.cmp(&b.location));

    let mut plan = ConvertPlan {
        mod_id: mod_id.clone(),
        vanilla_source: source.describe(vanilla),
        removals,
        tables: Vec::new(),
        warnings,
        untouched_patch_tables,
        loose_ops: Vec::new(),
        pak_plans: Vec::new(),
    };
    let mut refused: Vec<String> = Vec::new();

    for occurrence in occurrences {
        let mut table = TableConversion {
            location: occurrence.location.clone(),
            inner: occurrence.inner.clone(),
            action: TableAction::KeepFull {
                reason: String::new(),
            },
            changed_rows: 0,
            new_rows: 0,
            removed_rows: 0,
            dummy_rows: 0,
            warnings: Vec::new(),
        };
        let keep = |table: &mut TableConversion, reason: String| {
            table.action = TableAction::KeepFull { reason };
        };

        if let Some(pak) = &occurrence.pak
            && pak_duplicate_tables
                .contains(&format!("{pak}:{}", occurrence.inner.to_ascii_lowercase()))
        {
            keep(
                &mut table,
                "pak carries duplicate entries for this table; rewriting it is unsafe".into(),
            );
            plan.tables.push(table);
            continue;
        }
        let Some(mod_root) = crate::xml::parse(&occurrence.bytes) else {
            keep(
                &mut table,
                "table XML does not parse (the checker reports it); not converted blind".into(),
            );
            plan.tables.push(table);
            continue;
        };
        let Some(vanilla_bytes) = source.read_table(&occurrence.inner) else {
            keep(
                &mut table,
                "no vanilla counterpart in the vanilla source; a mod-only table stays whole".into(),
            );
            plan.tables.push(table);
            continue;
        };
        let Some(vanilla_root) = crate::xml::parse(&vanilla_bytes) else {
            keep(
                &mut table,
                "vanilla counterpart does not parse; cannot diff safely".into(),
            );
            plan.tables.push(table);
            continue;
        };
        let diff = match diff_table(&mod_root, &vanilla_root) {
            Ok(diff) => diff,
            Err(reason) => {
                keep(&mut table, reason);
                plan.tables.push(table);
                continue;
            }
        };
        table.changed_rows = diff.changed;
        table.new_rows = diff.new_rows;
        table.removed_rows = diff.removed.len();
        table.dummy_rows = diff.dummy;
        table.warnings.extend(diff.warnings);
        if diff.dummy > 0 {
            table.warnings.push(format!(
                "{} empty-identity dummy row(s) dropped (official-tool template placeholders)",
                diff.dummy
            ));
        }
        let removed_sample = sample(&diff.removed);

        // Decide the action. Delete-all first: it outranks
        // every policy except Refuse.
        let mut patch_bytes: Option<Vec<u8>> = None;
        if diff.delete_all {
            let reason = format!(
                "deletes every vanilla row ({} removed, no effective mod rows{}): a patch table has no known way to express deleting all rows and a zero-row patch may be ignored — unanswered in game, so the full override stays",
                diff.removed.len(),
                if diff.dummy > 0 {
                    format!("; {} dummy row(s) do not count", diff.dummy)
                } else {
                    String::new()
                }
            );
            if removals == RemovalPolicy::Refuse {
                refused.push(format!("{}: {reason}", occurrence.location));
            }
            keep(&mut table, reason);
        } else if !diff.removed.is_empty() && removals != RemovalPolicy::DropRemovals {
            let reason = format!(
                "removes {} vanilla row(s) a patch cannot express deleting ({removed_sample})",
                diff.removed.len()
            );
            if removals == RemovalPolicy::Refuse {
                refused.push(format!("{}: {reason}", occurrence.location));
            }
            keep(&mut table, reason);
        } else if diff.identical {
            table.action = TableAction::DropIdentical;
        } else if occurrence.patch_taken {
            keep(
                &mut table,
                format!(
                    "patch name {} already exists in this container; merging into an existing patch is not guessed at",
                    patch_inner_for(&occurrence.inner, &mod_id)
                ),
            );
        } else {
            if !diff.removed.is_empty() {
                table.warnings.push(format!(
                    "converting with --removals drop: {} removed vanilla row(s) ({removed_sample}) will come back from vanilla",
                    diff.removed.len()
                ));
            }
            table.action = TableAction::Convert {
                patch_inner: patch_inner_for(&occurrence.inner, &mod_id),
            };
            patch_bytes = Some(render_patch(&mod_root, diff.patch_groups));
        }

        // Sibling .tbl: binary is real data that may be the
        // actual override — converting/dropping the XML
        // beside it would change what applies. 0-byte is
        // the startup-crash class and drops either way.
        match occurrence.sibling_tbl {
            Some(size) if size > 0 => {
                if matches!(table.action, TableAction::KeepFull { .. }) {
                    table.warnings.push(format!(
                        "binary sibling {} ({size} bytes) left untouched",
                        sibling_tbl_inner(&occurrence.inner)
                    ));
                } else {
                    keep(
                        &mut table,
                        format!(
                            "binary sibling {} ({size} bytes) may be the real override; XML left whole beside it",
                            sibling_tbl_inner(&occurrence.inner)
                        ),
                    );
                    patch_bytes = None;
                }
            }
            Some(_) => {
                table.warnings.push(format!(
                    "0-byte vanilla .tbl {} dropped with the conversion (startup-crash class)",
                    sibling_tbl_inner(&occurrence.inner)
                ));
                push_tbl_drop(&mut plan, &mut pak_plans, &occurrence);
            }
            None => {}
        }

        // Materialize file/entry ops for convert/drop.
        match &table.action {
            TableAction::Convert { patch_inner } => {
                let bytes = patch_bytes.expect("convert decided with bytes");
                push_convert_ops(
                    &mut plan,
                    &mut pak_plans,
                    &occurrence,
                    patch_inner,
                    bytes,
                    &mod_id,
                );
            }
            TableAction::DropIdentical => {
                push_remove_ops(&mut plan, &mut pak_plans, &occurrence);
            }
            TableAction::KeepFull { .. } => {}
        }
        plan.tables.push(table);
    }

    if !refused.is_empty() {
        return Err(Error::msg(format!(
            "conversion refused (--removals refuse):\n{}",
            refused.join("\n")
        )));
    }
    plan.pak_plans = pak_plans
        .into_values()
        .filter(|p| !p.ops.is_empty())
        .collect();
    Ok(plan)
}

fn sample(items: &[String]) -> String {
    const MAX: usize = 5;
    if items.len() <= MAX {
        items.join(", ")
    } else {
        format!(
            "{}, … and {} more",
            items[..MAX].join(", "),
            items.len() - MAX
        )
    }
}

fn fingerprint_file(path: &Path) -> Result<Fingerprint> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| Error::msg(format!("cannot read {}: {e}", path.display())))?;
    crate::util::fingerprint_reader(&mut file)
        .map_err(|e| Error::msg(format!("cannot read {}: {e}", path.display())))
}

fn push_tbl_drop(
    plan: &mut ConvertPlan,
    pak_plans: &mut BTreeMap<String, PakPlan>,
    occurrence: &Occurrence,
) {
    let tbl_inner = sibling_tbl_inner(&occurrence.inner);
    match (&occurrence.pak, &occurrence.loose_rel) {
        (Some(pak), _) => {
            if let Some(pak_plan) = pak_plans.get_mut(pak) {
                pak_plan.ops.push(PakOp::Remove {
                    inner: tbl_inner,
                    expected: Fingerprint::of_bytes(&[]),
                });
            }
        }
        (None, Some(rel)) => {
            let dir = rel.rfind('/').map_or("", |i| &rel[..=i]);
            let file = tbl_inner.rsplit('/').next().unwrap_or(&tbl_inner);
            plan.loose_ops.push(LooseOp::Delete {
                rel: format!("{dir}{file}"),
                expected: Fingerprint::of_bytes(&[]),
            });
        }
        _ => {}
    }
}

fn push_remove_ops(
    plan: &mut ConvertPlan,
    pak_plans: &mut BTreeMap<String, PakPlan>,
    occurrence: &Occurrence,
) {
    match (&occurrence.pak, &occurrence.loose_rel) {
        (Some(pak), _) => {
            if let Some(pak_plan) = pak_plans.get_mut(pak) {
                pak_plan.ops.push(PakOp::Remove {
                    inner: occurrence.inner.clone(),
                    expected: Fingerprint::of_bytes(&occurrence.bytes),
                });
            }
        }
        (None, Some(rel)) => plan.loose_ops.push(LooseOp::Delete {
            rel: rel.clone(),
            expected: Fingerprint::of_bytes(&occurrence.bytes),
        }),
        _ => {}
    }
}

fn push_convert_ops(
    plan: &mut ConvertPlan,
    pak_plans: &mut BTreeMap<String, PakPlan>,
    occurrence: &Occurrence,
    patch_inner: &str,
    patch_bytes: Vec<u8>,
    _mod_id: &str,
) {
    // The 0-byte patch .tbl shadow export generates beside
    // patch tables rides along, so a converted mod has the
    // same shape as an exported one (whether the game
    // needs it is still an open validation question).
    let shadow_inner = sibling_tbl_inner(patch_inner);
    match (&occurrence.pak, &occurrence.loose_rel) {
        (Some(pak), _) => {
            if let Some(pak_plan) = pak_plans.get_mut(pak) {
                pak_plan.ops.push(PakOp::Remove {
                    inner: occurrence.inner.clone(),
                    expected: Fingerprint::of_bytes(&occurrence.bytes),
                });
                pak_plan.ops.push(PakOp::Add {
                    inner: patch_inner.to_owned(),
                    bytes: patch_bytes,
                });
                if !occurrence.shadow_taken {
                    pak_plan.ops.push(PakOp::Add {
                        inner: shadow_inner,
                        bytes: Vec::new(),
                    });
                }
            }
        }
        (None, Some(rel)) => {
            let dir = rel.rfind('/').map_or("", |i| &rel[..=i]);
            let patch_file = patch_inner.rsplit('/').next().unwrap_or(patch_inner);
            let shadow_file = shadow_inner.rsplit('/').next().unwrap_or(&shadow_inner);
            plan.loose_ops.push(LooseOp::Delete {
                rel: rel.clone(),
                expected: Fingerprint::of_bytes(&occurrence.bytes),
            });
            plan.loose_ops.push(LooseOp::Create {
                rel: format!("{dir}{patch_file}"),
                bytes: patch_bytes,
            });
            if !occurrence.shadow_taken {
                plan.loose_ops.push(LooseOp::Create {
                    rel: format!("{dir}{shadow_file}"),
                    bytes: Vec::new(),
                });
            }
        }
        _ => {}
    }
}

// ── Applying ─────────────────────────────────────────────

fn inside(mod_dir: &Path, rel: &str) -> Option<PathBuf> {
    let path = Path::new(rel);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return None;
    }
    Some(mod_dir.join(path))
}

/// Apply a plan: verify preconditions, back up, write,
/// re-check with the PTF checker, roll back on any
/// failure or newly introduced checker error. Writes
/// `ptf-conversion.txt` provenance into the mod folder.
pub fn apply_convert_ptf(
    mod_dir: &Path,
    plan: &ConvertPlan,
    backup_dir: &Path,
) -> Result<ConvertOutcome> {
    if !mod_dir.is_dir() {
        return Err(Error::msg(format!(
            "mod folder not found: {}",
            mod_dir.display()
        )));
    }
    if !plan.has_work() {
        return Ok(ConvertOutcome {
            applied: Vec::new(),
            warnings: plan.warnings.clone(),
            validation: "nothing to convert; checker not re-run".to_owned(),
        });
    }
    // Preconditions: every source exactly as planned, every
    // create target still absent. Any drift aborts before
    // a single write.
    for op in &plan.loose_ops {
        match op {
            LooseOp::Delete { rel, expected } => {
                let path =
                    inside(mod_dir, rel).ok_or_else(|| Error::msg(format!("unsafe path {rel}")))?;
                let now = fingerprint_file(&path)
                    .map_err(|_| Error::msg(format!("{rel} changed since the plan; re-plan")))?;
                if now != *expected {
                    return Err(Error::msg(format!(
                        "{rel} changed since the plan; re-plan before converting"
                    )));
                }
            }
            LooseOp::Create { rel, .. } => {
                let path =
                    inside(mod_dir, rel).ok_or_else(|| Error::msg(format!("unsafe path {rel}")))?;
                if path.exists() {
                    return Err(Error::msg(format!(
                        "{rel} appeared since the plan; re-plan before converting"
                    )));
                }
            }
        }
    }
    for pak_plan in &plan.pak_plans {
        let path = inside(mod_dir, &pak_plan.rel)
            .ok_or_else(|| Error::msg(format!("unsafe path {}", pak_plan.rel)))?;
        if fingerprint_file(&path)? != pak_plan.expected {
            return Err(Error::msg(format!(
                "{} changed since the plan; re-plan before converting",
                pak_plan.rel
            )));
        }
    }

    let baseline = crate::validate::validate_mod_folder(mod_dir)?;
    let baseline_errors: BTreeSet<String> = baseline
        .findings
        .iter()
        .filter(|f| f.severity() == crate::validate::Severity::Error)
        .map(|f| format!("{:?}|{}|{:?}|{}", f.kind, f.path, f.origin, f.detail))
        .collect();

    // Backups first: every existing file apply will delete
    // or rewrite, plus provenance if one already exists.
    let mut touched: Vec<String> = Vec::new();
    for op in &plan.loose_ops {
        if let LooseOp::Delete { rel, .. } = op {
            touched.push(rel.clone());
        }
    }
    for pak_plan in &plan.pak_plans {
        touched.push(pak_plan.rel.clone());
    }
    let provenance_rel = "ptf-conversion.txt";
    let provenance_existed = mod_dir.join(provenance_rel).is_file();
    if provenance_existed {
        touched.push(provenance_rel.to_owned());
    }
    for rel in &touched {
        let src = inside(mod_dir, rel).expect("checked above");
        let dest = inside(backup_dir, rel)
            .ok_or_else(|| Error::msg(format!("unsafe backup path {rel}")))?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::msg(format!("backup dir: {e}")))?;
        }
        std::fs::copy(&src, &dest)
            .map_err(|e| Error::msg(format!("backup of {rel}: {e}; nothing written")))?;
    }

    let created: Vec<String> = plan
        .loose_ops
        .iter()
        .filter_map(|op| match op {
            LooseOp::Create { rel, .. } => Some(rel.clone()),
            LooseOp::Delete { .. } => None,
        })
        .collect();
    let rollback = |why: String| -> Error {
        let mut failures = Vec::new();
        for rel in &created {
            if let Some(path) = inside(mod_dir, rel)
                && path.exists()
                && std::fs::remove_file(&path).is_err()
            {
                failures.push(rel.clone());
            }
        }
        if !provenance_existed {
            let _ = std::fs::remove_file(mod_dir.join(provenance_rel));
        }
        for rel in &touched {
            let (Some(src), Some(dest)) = (inside(backup_dir, rel), inside(mod_dir, rel)) else {
                failures.push(rel.clone());
                continue;
            };
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::copy(&src, &dest).is_err() {
                failures.push(rel.clone());
            }
        }
        if failures.is_empty() {
            Error::msg(format!("{why}; rolled back, originals restored"))
        } else {
            Error::msg(format!(
                "{why}; ROLLBACK INCOMPLETE for {} — restore from {}",
                failures.join(", "),
                backup_dir.display()
            ))
        }
    };

    // Writes.
    let write_result = (|| -> std::result::Result<(), String> {
        for op in &plan.loose_ops {
            match op {
                LooseOp::Delete { rel, .. } => {
                    let path = inside(mod_dir, rel).expect("checked above");
                    std::fs::remove_file(&path).map_err(|e| format!("delete {rel}: {e}"))?;
                }
                LooseOp::Create { rel, bytes } => {
                    let path = inside(mod_dir, rel).expect("checked above");
                    crate::util::write_atomic(&path, bytes)
                        .map_err(|e| format!("write {rel}: {e}"))?;
                }
            }
        }
        for pak_plan in &plan.pak_plans {
            let path = inside(mod_dir, &pak_plan.rel).expect("checked above");
            let entries = crate::pak::read_entries(&path)
                .map_err(|e| format!("read {}: {e}", pak_plan.rel))?;
            let mut kept: Vec<(String, Vec<u8>)> = Vec::with_capacity(entries.len());
            for entry in entries {
                let normalized = entry.name.replace('\\', "/");
                let removed = pak_plan.ops.iter().any(|op| match op {
                    PakOp::Remove { inner, expected } => {
                        normalized.eq_ignore_ascii_case(inner)
                            && Fingerprint::of_bytes(&entry.data) == *expected
                    }
                    PakOp::Add { .. } => false,
                });
                if !removed {
                    kept.push((entry.name, entry.data));
                }
            }
            // Every planned removal must have matched exactly
            // the planned bytes (pak fingerprint already
            // guarantees it; this is the belt to its braces).
            for op in &pak_plan.ops {
                if let PakOp::Remove { inner, .. } = op
                    && kept
                        .iter()
                        .any(|(name, _)| name.replace('\\', "/").eq_ignore_ascii_case(inner))
                {
                    return Err(format!(
                        "{}: entry {inner} did not match the plan",
                        pak_plan.rel
                    ));
                }
            }
            for op in &pak_plan.ops {
                if let PakOp::Add { inner, bytes } = op {
                    if kept
                        .iter()
                        .any(|(name, _)| name.replace('\\', "/").eq_ignore_ascii_case(inner))
                    {
                        return Err(format!(
                            "{}: patch entry {inner} already exists",
                            pak_plan.rel
                        ));
                    }
                    kept.push((inner.clone(), bytes.clone()));
                }
            }
            crate::pak::write_pak(&path, &kept)
                .map_err(|e| format!("re-pack {}: {e}", pak_plan.rel))?;
        }
        Ok(())
    })();
    if let Err(why) = write_result {
        return Err(rollback(why));
    }

    // Provenance, then the checker gate.
    let mut outcome = ConvertOutcome {
        applied: plan
            .tables
            .iter()
            .filter(|t| !matches!(t.action, TableAction::KeepFull { .. }))
            .map(TableConversion::describe)
            .collect(),
        warnings: plan
            .warnings
            .iter()
            .cloned()
            .chain(
                plan.tables
                    .iter()
                    .flat_map(|t| t.warnings.iter().map(|w| format!("{}: {w}", t.location))),
            )
            .collect(),
        validation: String::new(),
    };
    let provenance = format!(
        "{}\n\nApplied with originals backed up in {}.\n",
        plan.describe_lines().join("\n"),
        backup_dir.display()
    );
    if let Err(e) = crate::util::write_atomic(&mod_dir.join(provenance_rel), provenance.as_bytes())
    {
        return Err(rollback(format!("write {provenance_rel}: {e}")));
    }
    let after = crate::validate::validate_mod_folder(mod_dir)
        .map_err(|e| rollback(format!("checker re-run failed: {e}")))?;
    let introduced: Vec<String> = after
        .findings
        .iter()
        .filter(|f| f.severity() == crate::validate::Severity::Error)
        .filter(|f| {
            !baseline_errors.contains(&format!(
                "{:?}|{}|{:?}|{}",
                f.kind, f.path, f.origin, f.detail
            ))
        })
        .map(|f| format!("{}: {}", f.path, f.message()))
        .collect();
    if !introduced.is_empty() {
        return Err(rollback(format!(
            "conversion introduced checker error(s): {}",
            introduced.join("; ")
        )));
    }
    let (errors, warnings, infos) = after.counts();
    outcome.validation = format!(
        "checker after conversion: {errors} error(s), {warnings} warning(s), {infos} info (no new errors)"
    );
    Ok(outcome)
}

#[cfg(test)]
mod tests;
