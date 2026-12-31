//! Merge several loaded mods into one new mod.
//!
//! Git-style, without a base: everything that appears in only one mod or is
//! identical across mods merges silently; the rest becomes a [`Conflict`]
//! the user resolves by picking one mod's value (or typing a custom value
//! for plain text / number fields). Conflicts are granular: config keys,
//! localization keys, single item *attributes*, icons and loose files, so a
//! "3 vs 4" on one attribute does not drag in the rest of the item.

use crate::adb::AnimDb;
use crate::language::Language;
use crate::model::{AttrValue, Attribute, ItemBody, ItemPath, ModData, ModItem};
use crate::paths::{child_dirs_ci, is_stage_inner, mod_folder};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConflictKey {
    /// lowercased cvar name
    Config(String),
    /// language pak stem, key
    Loc(String, String),
    /// icon inner mount path (lowercased, `/` separators;
    /// the source pak is not part of the identity)
    Icon(String),
    /// "class|id|path", attribute name
    ItemAttr(String, String),
    /// "class|id|path"
    ItemBody(String),
    /// "class|id" present under several paths
    DuplicateId(String),
    /// relative path (lowercased, `/` separators)
    File(String),
    /// smart .adb merge: "dest|subkey" (fragment GUID, blend
    /// key, attribute name, …)
    Adb(String),
    /// detailed XML merge: "dest|element/path[@attr]"
    Xml(String),
    /// detailed Lua merge: "dest|hunkN"
    Lua(String),
    /// not a conflict: "dest|old modid" (lowercased) keys
    /// the opt-in force override of one hardcoded-path
    /// warning (see `lua_path`)
    LuaPathOverride(String),
    /// not a conflict: bundle select's whole-row pick for
    /// one item collision ("class|id|path" of the anchor),
    /// valued `Choice::Mod(base)` (see `bundle`)
    BundleBase(String),
    /// not a conflict: one pick's take-the-bundle toggle,
    /// keyed like [`ConflictKey::BundleBase`], valued
    /// `Choice::BundleToggle(on)`; absent = merge-wide
    /// default
    BundleTake(String),
    /// not a conflict: one bundle part's checkbox
    /// ("class|id|path", part id), valued
    /// `Choice::BundleToggle(checked)`; absent = checked
    BundlePart(String, String),
    /// not a conflict: the merge-wide take-bundle default,
    /// valued `Choice::BundleToggle(on)`; absent = off
    BundleDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum ConflictKind {
    #[name = "Config"]
    Config,
    #[name = "Text"]
    Localization,
    #[name = "Icon"]
    Icon,
    #[name = "Item attribute"]
    ItemAttribute,
    #[name = "Item"]
    ItemBody,
    #[name = "Duplicate id"]
    DuplicateId,
    #[name = "File"]
    File,
    #[name = "Animation DB"]
    Adb,
    #[name = "XML"]
    Xml,
    #[name = "Lua"]
    Lua,
}

#[derive(Debug, Clone)]
pub struct Candidate {
    /// index into the `mods` slice given to [`plan`] / [`build`]
    pub mod_index: usize,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct Conflict {
    pub key: ConflictKey,
    pub title: String,
    pub context: String,
    pub candidates: Vec<Candidate>,
    /// a custom value may be typed instead of picking a candidate
    pub editable: bool,
    /// Duplicate-id conflicts: each candidate's row XML
    /// (mod index, text), seeding the manual merged-result
    /// editor. Empty for other kinds.
    pub variants: Vec<(usize, String)>,
}

impl Conflict {
    /// Derived from the key (was a stored field that could
    /// disagree with it).
    #[must_use]
    pub const fn kind(&self) -> ConflictKind {
        key_kind(&self.key)
    }
}

const fn key_kind(key: &ConflictKey) -> ConflictKind {
    match key {
        ConflictKey::Config(_) => ConflictKind::Config,
        ConflictKey::Loc(..) => ConflictKind::Localization,
        ConflictKey::Icon(_) => ConflictKind::Icon,
        ConflictKey::ItemAttr(..) => ConflictKind::ItemAttribute,
        // Bundle keys never surface as conflicts; the row
        // pick they default is an item-body decision.
        ConflictKey::ItemBody(_)
        | ConflictKey::BundleBase(_)
        | ConflictKey::BundleTake(_)
        | ConflictKey::BundlePart(..)
        | ConflictKey::BundleDefault => ConflictKind::ItemBody,
        ConflictKey::DuplicateId(_) => ConflictKind::DuplicateId,
        ConflictKey::File(_) => ConflictKind::File,
        ConflictKey::Adb(_) => ConflictKind::Adb,
        ConflictKey::Xml(_) => ConflictKind::Xml,
        ConflictKey::Lua(_) | ConflictKey::LuaPathOverride(_) => ConflictKind::Lua,
    }
}

/// How one mod's `.adb` entry compares to the vanilla
/// (base-game) entry with the same key, for the side-by-side
/// 3-way merge view. `Unknown` when no vanilla file was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum AdbChange {
    #[name = "= vanilla"]
    Unchanged,
    #[name = "changed"]
    Changed,
    /// Not in vanilla, present in this mod.
    #[name = "added"]
    Added,
    /// In vanilla, absent (or attribute removed) in this mod.
    #[name = "removed"]
    Removed,
    #[name = "no vanilla"]
    Unknown,
}

/// One mod's side of an [`AdbEntryDiff`].
#[derive(Debug, Clone)]
pub struct AdbSide {
    pub mod_index: usize,
    pub summary: String,
    pub change: AdbChange,
}

/// What the 3-way merge decided for one differing `.adb` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdbEntryStatus {
    /// Only one distinct change vs vanilla (or a recorded
    /// pick): taken automatically, still overridable per entry.
    AutoTaken(usize),
    /// Several distinct changes vs vanilla (or no vanilla to
    /// compare): needs a pick, like any other conflict.
    Conflict,
}

/// One differing `.adb` entry (fragment or attribute) with the
/// vanilla summary and every mod's side, for the git-like
/// side-by-side view. Entries all mods agree on are counted in
/// [`AdbFileDiff::agreed`], not listed.
#[derive(Debug, Clone)]
pub struct AdbEntryDiff {
    pub key: ConflictKey,
    pub title: String,
    pub status: AdbEntryStatus,
    /// Vanilla summary; `None` = entry not in vanilla, or no
    /// vanilla file found (see [`AdbFileDiff::vanilla_found`]).
    pub vanilla: Option<String>,
    pub sides: Vec<AdbSide>,
}

/// Why an entry/attribute is missing from one mod.
/// Deletions show as red tokens in the merge view;
/// absences (older base, not deletions) are only counted
/// in provenance — listing ~1k of them buried the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbDeletionKind {
    /// Attribute present in vanilla, removed by this mod.
    AttributeRemoved { vanilla_value: String },
    /// Entry/attribute absent in this mod, present in
    /// vanilla and/or other mods. Absence is not treated
    /// as a deletion (older base), so the merged file
    /// keeps it.
    Absent {
        in_vanilla: bool,
        present_in: Vec<usize>,
    },
}

/// One deletion/absence record; counted in
/// `merge-provenance.txt`, deletions also visible as red
/// tokens in the merge view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDeletion {
    /// Entry title, e.g. `Group Door fragment guid:{1}` or
    /// `Group Door @Tags` for an attribute.
    pub title: String,
    /// Mod the entry/attribute is missing from.
    pub mod_index: usize,
    pub kind: AdbDeletionKind,
    /// True only when the merged result actually deletes it
    /// (an attribute removal that won); absences are kept.
    pub merged_deleted: bool,
}

/// Per-file `.adb` 3-way diff: one column per mod,
/// tokens coloured against vanilla (no vanilla column).
#[derive(Debug, Clone)]
pub struct AdbFileDiff {
    /// Destination path in the merged mod, `/` separators.
    pub dest: String,
    /// A vanilla copy was found in the game Data folder/paks.
    pub vanilla_found: bool,
    pub entries: Vec<AdbEntryDiff>,
    /// Deletion/absence records (provenance count).
    pub deletions: Vec<AdbDeletion>,
    /// Entries every mod agreed on (not listed).
    pub agreed: usize,
    /// Merged result equals vanilla: the merged mod would do
    /// nothing for this file.
    pub identical_to_vanilla: bool,
    /// Merged-result text preview (XML/Lua detailed merge):
    /// seeds the manual editor. `None` for `.adb`.
    pub preview: Option<String>,
    /// Comment/PI nodes carried into the merged output
    /// with fragments inserted from non-base sources
    /// (provenance note; 0 when none were carried).
    pub carried_comments: usize,
}

/// Text variants of one file conflict, for the manual
/// merged-result editor seed. Only single-part text files.
#[derive(Debug, Clone)]
pub struct FileText {
    /// ConflictKey::File payload (lowercased dest).
    pub key: String,
    pub dest: String,
    pub variants: Vec<(usize, String)>,
}

impl AdbFileDiff {
    #[must_use]
    pub fn auto_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| matches!(e.status, AdbEntryStatus::AutoTaken(_)))
            .count()
    }
    #[must_use]
    pub fn conflict_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.status == AdbEntryStatus::Conflict)
            .count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Mod(usize),
    Custom(String),
    /// duplicate-id conflicts only: keep every path's version
    KeepBoth,
    /// loose-file conflicts only: automated strategy for this file
    Loose(LooseStrategy),
    /// hardcoded-path warnings only: rewrite exact
    /// `mods/<old>/` string literals in that one shipped
    /// script to the merged mod's path (opt-in per warning)
    ForceLuaPathOverride,
    /// bundle keys only: a toggle state (take-bundle
    /// per-pick / merge-wide default, part checkbox)
    BundleToggle(bool),
}

/// Automated handling for loose files several mods ship at the
/// same path with different content. `Manual` (default) is the
/// existing behaviour: a conflict the user picks per file, never
/// a silent drop. The others apply to every loose collision
/// unless a per-file [`Choice`] overrides them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
pub enum LooseStrategy {
    #[default]
    #[name = "Manual pick"]
    Manual,
    /// Last mod in merge order wins (load-order intuition:
    /// later overrides earlier), the rest are overwritten.
    #[name = "Whatever (last wins)"]
    Whatever,
    /// Keep every version, renamed `name__<modid>.ext`.
    /// Renamed game files no longer load under the original
    /// path — good for licences/docs, not for game data.
    #[name = "Keep all (rename)"]
    KeepAll,
    /// One combined file at the original path: header plus a
    /// section per mod. Text files only; binary falls back to
    /// [`LooseStrategy::KeepAll`] with a warning. Documentation
    /// value; the game will not parse the combined form.
    #[name = "Sum by (combine text)"]
    SumBy,
}

/// Opt-in merge switches beyond the loose-file strategy.
/// Default is exactly the historical merge: no
/// localization fallback fill.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MergeOptions {
    pub loose: LooseStrategy,
    /// Localization fallback chain, in fill order, ending
    /// in English (see [`parse_fallback_chain`]). Empty =
    /// off (default): languages merge per-language only.
    /// Non-empty: after the per-language merge, a key
    /// missing in a shipped language is filled from the
    /// first chain language that has it, and every filled
    /// key is reported in the plan and provenance. A real
    /// translation (even an empty string) is never
    /// overwritten. Whether the game itself falls back
    /// for a missing key is unproven, so this stays
    /// opt-in and the filled text ships as ordinary text
    /// in that language's pak.
    pub loc_fallback: Vec<Language>,
    /// Loose-overrides-last pak naming for the merged
    /// mod's export (opt-in, default off): loose Data
    /// files pack into `zzz_<modid>_loose.pak` instead of
    /// `data.pak`. Recorded in provenance and carried on
    /// [`MergeOutput`] so the export that follows the
    /// merge uses it; refused with single-Data-pak (pak
    /// merge) at export.
    pub loose_overrides_last: bool,
}

impl MergeOptions {
    #[must_use]
    pub fn with_loose(loose: LooseStrategy) -> Self {
        Self {
            loose,
            ..Self::default()
        }
    }
}

/// Parse a user-ordered fallback chain (`"es, fr, de"`,
/// ISO codes or language names, comma/space separated).
/// Duplicates drop, English is appended when missing so
/// the chain always ends in English, and an unknown
/// token is an error naming it — never a silently
/// shortened chain. Empty text is English alone.
pub fn parse_fallback_chain(text: &str) -> Result<Vec<Language>, String> {
    let mut chain: Vec<Language> = Vec::new();
    for token in text.split([',', ' ', '\t', ';']).filter(|t| !t.is_empty()) {
        let lang = Language::from_any(token)
            .ok_or_else(|| format!("unknown language '{token}' in fallback chain"))?;
        if !chain.contains(&lang) {
            chain.push(lang);
        }
    }
    if !chain.contains(&Language::ENGLISH) {
        chain.push(Language::ENGLISH);
    }
    Ok(chain)
}

/// Fallback-filled keys for one language: every key the
/// merge added to `language` because it was missing
/// there, with the chain language its text came from.
/// The plan's report; provenance lists the same keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocFallbackFill {
    pub language: Language,
    /// (key, source language), key order as filled
    /// (merged key order).
    pub filled: Vec<(String, Language)>,
}

/// One file to write into the merged folder: loose at
/// `dest`, or packed raw into the pak at `pack_into`
/// (texture/icon entries — never decoded/re-encoded,
/// pak deflate is lossless container compression).
#[derive(Debug, Clone)]
pub struct LooseCopy {
    pub dest: PathBuf,
    pub kind: LooseCopyKind,
    /// Mod-relative pak (`Data/<modid>.pak`) this entry
    /// packs into instead of landing loose at `dest`.
    pub pack_into: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum LooseCopyKind {
    /// Copied from a loose source file.
    File(PathBuf),
    /// Entry inside a source `.pak` (pak path, inner path),
    /// extracted at apply time instead of copied loose.
    PakEntry(PathBuf, String),
    /// Generated content (sum-by combined files).
    Generated(Vec<u8>),
    /// Bytes held in memory (carried pak entry of a
    /// full-loaded mod whose folder may be gone, or a
    /// merged copy materialized at build time so apply
    /// survives source deletion).
    Memory(std::sync::Arc<[u8]>),
}

impl LooseCopy {
    const fn copy(source: PathBuf, dest: PathBuf) -> Self {
        Self {
            dest,
            kind: LooseCopyKind::File(source),
            pack_into: None,
        }
    }
    const fn pak(pak: PathBuf, inner: String, dest: PathBuf) -> Self {
        Self {
            dest,
            kind: LooseCopyKind::PakEntry(pak, inner),
            pack_into: None,
        }
    }
    const fn generated(dest: PathBuf, content: Vec<u8>) -> Self {
        Self {
            dest,
            kind: LooseCopyKind::Generated(content),
            pack_into: None,
        }
    }
    /// Bytes when the copy is held in memory (generated
    /// or materialized at build), `None` for disk copies.
    #[must_use]
    pub fn held_bytes(&self) -> Option<&[u8]> {
        match &self.kind {
            LooseCopyKind::Generated(content) => Some(content),
            LooseCopyKind::Memory(data) => Some(data),
            LooseCopyKind::File(_) | LooseCopyKind::PakEntry(..) => None,
        }
    }
}

/// One loose-file candidate: a file on disk or an entry inside
/// a source mod's `.pak`, both headed for the same dest path.
#[derive(Clone)]
struct FileSrc {
    mod_index: usize,
    dest: PathBuf,
    size: u64,
    kind: FileSrcKind,
}

#[derive(Clone)]
enum FileSrcKind {
    Loose(PathBuf),
    Pak(PathBuf, String),
    /// In-memory carried entry: bytes plus the origin
    /// description for provenance (`Data/Tables.pak:inner`).
    Memory(std::sync::Arc<[u8]>, String),
}

impl FileSrc {
    /// Source bytes, `None` when unreadable. The old
    /// `unwrap_or_default` merged an unreadable .adb as
    /// "unparseable" (fine) but an unreadable sum-by text
    /// file as an empty section — that mod's content
    /// silently gone from the combined file.
    fn read(&self) -> Option<Vec<u8>> {
        match &self.kind {
            FileSrcKind::Loose(p) => std::fs::read(p).ok(),
            FileSrcKind::Pak(p, inner) => crate::pak::read_entry(p, inner).ok().flatten(),
            FileSrcKind::Memory(data, _) => Some(data.to_vec()),
        }
    }
    /// Streamed content hash (never holds a large file in
    /// RAM), `None` when the source cannot be read whole.
    /// Unreadable must never hash as empty: two different
    /// unreadable files of one size grouped as "identical"
    /// and one was silently dropped from the merge.
    fn content_hash(&self) -> Option<u64> {
        match &self.kind {
            FileSrcKind::Loose(p) => {
                let fp = crate::util::hash_file(p).ok()?;
                (fp.len == self.size).then_some(fp.hash)
            }
            FileSrcKind::Pak(p, inner) => match crate::pak::hash_entry(p, inner) {
                Ok(Some(fp)) if fp.len == self.size => Some(fp.hash),
                _ => None,
            },
            // Same FNV-1a the streamed hashes compute, so a
            // memory candidate groups identical with its
            // disk twin in another mod.
            FileSrcKind::Memory(data, _) => Some(crate::util::fnv1a(data)),
        }
    }
    fn to_copy(&self, dest: PathBuf) -> LooseCopy {
        match &self.kind {
            FileSrcKind::Loose(p) => LooseCopy::copy(p.clone(), dest),
            FileSrcKind::Pak(p, inner) => LooseCopy::pak(p.clone(), inner.clone(), dest),
            FileSrcKind::Memory(data, _) => LooseCopy {
                dest,
                kind: LooseCopyKind::Memory(data.clone()),
                pack_into: None,
            },
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MergeStats {
    pub items: usize,
    pub config: usize,
    pub localization: usize,
    pub icons: usize,
    /// true loose files only (textures pack, see `packed`)
    pub files: usize,
    /// texture/icon entries packed raw into the merged
    /// mod's Data pak (pool icons included)
    pub packed: usize,
    /// packed texture entries (.dds incl. split parts, .png, …)
    pub textures: usize,
    /// subset of `files`: audio (.ogg/.wav/.bank/…)
    pub audio: usize,
    /// subset of `files`: Lua scripts
    pub scripts: usize,
    /// subset of `files`: .adb animation databases
    pub adb: usize,
    /// subset of `files`: .mtl materials
    pub materials: usize,
    /// subset of `files`: .ent entities
    pub entities: usize,
    /// entries present in several mods with identical content
    pub identical: usize,
    /// items present in several mods that merged without a conflict
    pub auto_merged_items: usize,
    /// same class+id under several paths (kept, or awaiting a pick)
    pub duplicate_ids: usize,
    /// localization keys fallback-filled into a language
    /// they were missing from (opt-in; 0 unless the
    /// fallback chain was on). Filled keys also count in
    /// `localization` — they ship as text.
    pub loc_filled: usize,
}

#[derive(Debug, Default, Clone)]
pub struct ModMergePlan {
    pub conflicts: Vec<Conflict>,
    /// Side-by-side 3-way diffs for smart-merged `.adb` files.
    pub adb_diffs: Vec<AdbFileDiff>,
    /// Detailed XML merges (same diff shape as `.adb`).
    pub xml_diffs: Vec<AdbFileDiff>,
    /// Detailed Lua merges (same diff shape as `.adb`).
    pub lua_diffs: Vec<AdbFileDiff>,
    /// Text variants for the manual merged-result editor.
    pub file_texts: Vec<FileText>,
    /// Structured hardcoded-path warnings (also in
    /// `warnings` as plain strings): counts plus the
    /// per-warning force-override key for the GUI.
    pub lua_path_warnings: Vec<LuaPathWarning>,
    /// Item collisions offering a whole-row / bundle pick,
    /// each candidate with its per-part preview (see
    /// `bundle`).
    pub bundles: Vec<BundleOpportunity>,
    /// Localization fallback fill report (empty unless
    /// the opt-in chain was on and filled something).
    pub loc_fallback: Vec<LocFallbackFill>,
    pub warnings: Vec<String>,
    pub stats: MergeStats,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeMeta {
    pub id: String,
    pub name: String,
    /// Empty = auto "Merged from: …" listing the sources.
    pub description: String,
    pub author: String,
    pub version: String,
    pub created: String,
}

#[derive(Debug)]
pub struct MergeOutput {
    pub data: ModData,
    /// Export naming the merge was built with (see
    /// [`MergeOptions::loose_overrides_last`]).
    pub loose_overrides_last: bool,
    /// loose files to write into the new mod folder
    pub copies: Vec<LooseCopy>,
    pub stats: MergeStats,
    /// human-readable provenance for `merge-provenance.txt` in the
    /// merged folder (ignored by the game; the editor does not need it)
    pub provenance: String,
}

/// One phase of a merge analyze/build, in run order. The
/// GUI shows the label with `done`/`total` within the phase;
/// totals reset per phase (sources, then item keys, then
/// file units…), which is the honest shape of the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergePhase {
    /// Full-loading / ensuring every selected source.
    LoadingSources,
    /// Bundle opportunities + resolution defaults.
    Bundles,
    Config,
    Localization,
    Icons,
    Items,
    DuplicateIds,
    /// Walking sources for loose/pak-entry candidates.
    CollectFiles,
    /// Classifying candidates into mergeable dests.
    ClassifyFiles,
    /// Resolving file units (detailed .adb/XML/Lua here).
    ResolveFiles,
    LuaLoader,
    /// Build only: reading every copy into memory.
    Materializing,
    /// Build only: writing the provenance text.
    Provenance,
}

impl MergePhase {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::LoadingSources => "Loading sources",
            Self::Bundles => "Bundle picks",
            Self::Config => "Config",
            Self::Localization => "Localization",
            Self::Icons => "Icons",
            Self::Items => "Items",
            Self::DuplicateIds => "Duplicate ids",
            Self::CollectFiles => "Collecting files",
            Self::ClassifyFiles => "Classifying files",
            Self::ResolveFiles => "Merging files",
            Self::LuaLoader => "Lua loader",
            Self::Materializing => "Reading merged files",
            Self::Provenance => "Provenance",
        }
    }
}

/// Progress within one [`MergePhase`]: `done` of `total`
/// units (sources, keys, candidates, units, copies…).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeProgress {
    pub phase: MergePhase,
    pub done: usize,
    pub total: usize,
}

/// Progress callback for analyze/build: called at phase
/// boundaries and inside the long loops (per source, per
/// file unit, per materialized copy; chunked in the cheap
/// per-key loops). Returning `false` cancels: the run stops
/// at that checkpoint and reports [`MergeCancelled`] /
/// [`MergeBuildError::Cancelled`] instead of a result.
/// Nothing is written by analyze/build either way — output
/// lands only when the caller exports a finished build —
/// so a cancelled run leaves no partial output by shape.
pub type MergeProgressSink = std::sync::Arc<dyn Fn(MergeProgress) -> bool + Send + Sync>;

/// The progress sink asked to cancel; no plan was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeCancelled;

impl std::fmt::Display for MergeCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("merge cancelled")
    }
}

impl std::error::Error for MergeCancelled {}

/// Why a build produced no output: cancelled through the
/// progress sink, or the ordinary build failure (unresolved
/// conflicts, a source with no folder, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeBuildError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for MergeBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("merge cancelled"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MergeBuildError {}

impl From<String> for MergeBuildError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<MergeCancelled> for MergeBuildError {
    fn from(_: MergeCancelled) -> Self {
        Self::Cancelled
    }
}

/// Report one checkpoint; `false` = cancel requested.
fn checkpoint(
    sink: Option<&MergeProgressSink>,
    phase: MergePhase,
    done: usize,
    total: usize,
) -> bool {
    sink.is_none_or(|sink| sink(MergeProgress { phase, done, total }))
}

/// One merge source: parsed pools (`data`: items, config,
/// localization, icons, inventory counts, label/id for
/// provenance) plus where its loose/pak-entry candidates
/// live on disk. Mod merge builds one source per mod
/// ([`SourceRoot::ModFolder`], resolved by mod id exactly
/// as before); pak merge builds one source per pak of a
/// single mod plus a loose-files source, reusing every
/// merge phase (item attributes, detailed .adb/XML/Lua,
/// identical dedupe, split-DDS units, .tbl guard,
/// strategies, provenance) unchanged.
#[derive(Debug, Clone)]
pub struct MergeSource {
    pub data: ModData,
    pub roots: Vec<SourceRoot>,
    /// Source-level warnings (unreadable/nested pak, …)
    /// surfaced in the plan and provenance, never silent.
    pub warnings: Vec<String>,
}

impl MergeSource {
    /// A whole mod as one source, candidates discovered
    /// from its installed folder by mod id.
    #[must_use]
    pub fn from_mod(data: ModData) -> Self {
        // Load warnings ride along: a metadata mod whose
        // folder is gone (or over the size guard) must
        // surface in the plan/provenance, not merge as a
        // silently empty source.
        let warnings = data.load_warnings.clone();
        Self {
            data,
            roots: vec![SourceRoot::ModFolder],
            warnings,
        }
    }

    /// A whole mod as one source rooted at an explicit
    /// folder (folder-source merge: an unzipped mod that
    /// is not installed). Candidates come from `folder`
    /// itself, never from an installed mod that happens
    /// to share the id.
    #[must_use]
    pub fn from_folder(data: ModData, folder: PathBuf) -> Self {
        let warnings = data.load_warnings.clone();
        Self {
            data,
            roots: vec![SourceRoot::Folder(folder)],
            warnings,
        }
    }
}

/// Where one source's loose-file candidates are discovered.
#[derive(Debug, Clone)]
pub enum SourceRoot {
    /// The mod's installed folder (Data/, Localization/,
    /// root), resolved by mod id — mod merge's shape.
    ModFolder,
    /// An explicit mod folder (Data/, Localization/,
    /// root) that is not installed — folder-source
    /// merge's shape. Same candidate walk as `ModFolder`,
    /// rooted where the user pointed instead of by id.
    Folder(PathBuf),
    /// One pak file; its entries head for `top`
    /// (`Data` for a mod Data pak).
    Pak { top: String, pak: PathBuf },
    /// Loose files under `dir` heading for `top`
    /// (`Data`/`Localization`); `.pak` files inside are
    /// not expanded (they are their own sources).
    LooseTree { top: String, dir: PathBuf },
    /// Top-level loose files of a mod folder (readmes,
    /// `mod.xml`), bookkeeping and paks excluded.
    RootFiles { dir: PathBuf },
    /// Loose files plus pak entries under `dir` heading
    /// for `top` (pak merge's Localization tree: loc paks
    /// stay, but their unrepresented entries must carry).
    PakTree { top: String, dir: PathBuf },
}

#[derive(Default)]
struct Run {
    conflicts: Vec<Conflict>,
    adb_diffs: Vec<AdbFileDiff>,
    xml_diffs: Vec<AdbFileDiff>,
    lua_diffs: Vec<AdbFileDiff>,
    file_texts: Vec<FileText>,
    lua_path_warnings: Vec<LuaPathWarning>,
    warnings: Vec<String>,
    errors: Vec<String>,
    stats: MergeStats,
    /// loose-file strategy mapping lines for the provenance file
    loose_notes: Vec<String>,
    /// resolved-conflict lines for the provenance file, in
    /// resolution order (detailed .adb/XML/Lua entries and
    /// duplicate ids have their own sections there)
    resolved: Vec<String>,
    /// duplicate-id group lines for the provenance file
    duplicate_notes: Vec<String>,
    /// every loose file copied/generated, dest + source,
    /// for the provenance file
    loose_copies: Vec<String>,
    /// loose units several mods shipped identically (copied
    /// once), for the provenance file
    identical_loose: Vec<String>,
    /// loose files each source contributed to the output
    /// (identical dedupes credit every shipping mod), by
    /// selection index: provenance + the empty-mod warning
    /// derive from this, never from pool counts alone
    loose_contributed: Vec<usize>,
    /// packed texture entries each source contributed
    packed_contributed: Vec<usize>,
    /// every packed texture entry, dest pak + source,
    /// for the provenance file
    packed_copies: Vec<String>,
    /// output modid (packed textures land in its Data pak)
    out_id: String,
    /// bundle opportunities computed for this run (plan
    /// preview; build re-derives the same set)
    bundles: Vec<BundleOpportunity>,
    /// bundle pick lines for the provenance file
    bundle_notes: Vec<String>,
    /// fallback fill report + provenance lines (opt-in)
    loc_fallback: Vec<LocFallbackFill>,
    loc_fallback_notes: Vec<String>,
    /// progress/cancel sink for this run, if the caller
    /// wants either (the GUI worker does; tests/CLI don't)
    progress: Option<MergeProgressSink>,
    /// the sink asked to cancel: phases stop at the next
    /// checkpoint and the caller reports cancellation
    /// instead of the partial run
    cancelled: bool,
}

impl Run {
    /// One progress checkpoint; `false` once cancelled
    /// (sticky, so later phases skip without re-asking).
    fn checkpoint(&mut self, phase: MergePhase, done: usize, total: usize) -> bool {
        if !self.cancelled && !checkpoint(self.progress.as_ref(), phase, done, total) {
            self.cancelled = true;
        }
        !self.cancelled
    }
}

/// Credit `n` contributed loose files to source `mi`.
fn credit(r: &mut Run, mi: usize, n: usize) {
    if let Some(slot) = r.loose_contributed.get_mut(mi) {
        *slot += n;
    }
}

/// Credit `n` contributed packed textures to source `mi`.
fn credit_packed(r: &mut Run, mi: usize, n: usize) {
    if let Some(slot) = r.packed_contributed.get_mut(mi) {
        *slot += n;
    }
}

/// Pak file name for the merged mod's Data pak, sanitized
/// the way export sanitizes stems (illegal chars only —
/// a modid is otherwise verbatim).
fn merged_pak_rel(out_id: &str) -> PathBuf {
    let stem: String = out_id
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    PathBuf::from("Data").join(format!("{stem}.pak"))
}

/// Texture/icon entries under `Data/` pack raw into the
/// merged mod's Data pak instead of dumping loose (the
/// merged folder then matches what export would produce,
/// at pak-deflated size). Everything else stays loose:
/// scripts keep their merge/conflict semantics and land
/// as files export packs later.
fn packed_dest(dest: &std::path::Path) -> bool {
    use crate::inventory::ContentKind as Kind;
    let slash = crate::util::slash_path(dest);
    slash
        .get(..5)
        .is_some_and(|top| top.eq_ignore_ascii_case("Data/"))
        && matches!(
            crate::inventory::classify_content(&slash),
            Kind::Texture | Kind::Icon
        )
}

fn item_key(class: &str, id: &str, path: &ItemPath) -> String {
    format!("{class}|{id}|{path}")
}

fn fingerprint(data: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

fn mod_label(m: &ModData) -> String {
    if m.name.trim().is_empty() {
        m.id.clone()
    } else {
        m.name.clone()
    }
}

/// Provenance reference to a source mod: `#<selection order>
/// <modid>`, matching the numbered selection list at the top
/// of `merge-provenance.txt` (the number also tells two
/// selections of the same mod apart).
fn mod_ref(mods: &[&ModData], i: usize) -> String {
    match mods.get(i) {
        Some(m) if !m.id.trim().is_empty() => format!("#{} {}", i + 1, m.id),
        Some(m) => format!("#{} {}", i + 1, mod_label(m)),
        None => format!("#{}", i + 1),
    }
}

/// One-line form of a value for the provenance dump: newlines
/// escaped, very long values cut with their full length noted
/// (a localization paragraph must not bury the audit trail;
/// the full text stays in the source and merged mods).
fn shown(value: &str) -> String {
    const MAX: usize = 500;
    let count = value.chars().count();
    if count > MAX {
        let cut: String = value.chars().take(MAX).collect();
        format!("{cut:?}… ({count} chars)")
    } else {
        format!("{value:?}")
    }
}

/// [`shown`] without the surrounding quotes, for summaries
/// that are descriptions rather than literal values.
fn shown_plain(value: &str) -> String {
    shown(value)
        .trim_start_matches('"')
        .trim_end_matches('"')
        .to_owned()
}

/// One resolved-conflict provenance line: kind, title,
/// context, every candidate, and what won. `quote` for
/// literal values ([`shown`]); plain for descriptions
/// like `3 bytes`.
fn resolved_line(
    mods: &[&ModData],
    kind: ConflictKind,
    title: &str,
    context: &str,
    candidates: &[Candidate],
    quote: bool,
    outcome: &str,
) -> String {
    let cands: Vec<String> = candidates
        .iter()
        .map(|c| {
            format!(
                "{} = {}",
                mod_ref(mods, c.mod_index),
                if quote {
                    shown(&c.value)
                } else {
                    c.value.clone()
                }
            )
        })
        .collect();
    format!(
        "[{}] {title} ({context}): {} -> {outcome}",
        kind.name(),
        cands.join("; ")
    )
}

/// Resolve a text-like field. Identical values pass; differing ones need a
/// choice, otherwise a conflict is recorded and the first value stands in.
fn pick_text<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    r: &mut Run,
    key: ConflictKey,
    title: &str,
    context: &str,
    vals: &[(usize, String)],
    choices: &HashMap<ConflictKey, Choice, S>,
) -> String {
    let first = vals[0].1.clone();
    if vals.iter().all(|(_, v)| *v == first) {
        if vals.len() > 1 {
            r.stats.identical += 1;
        }
        return first;
    }
    let candidates = dedupe_candidates(
        vals.iter()
            .map(|(m, v)| Candidate {
                mod_index: *m,
                value: v.clone(),
            })
            .collect(),
    );
    match choices.get(&key) {
        Some(Choice::Custom(s)) => {
            r.resolved.push(resolved_line(
                mods,
                key_kind(&key),
                title,
                context,
                &candidates,
                true,
                &format!("custom value {}", shown(s)),
            ));
            return s.clone();
        }
        Some(Choice::Mod(i)) => {
            if let Some((_, v)) = vals.iter().find(|(m, _)| m == i) {
                r.resolved.push(resolved_line(
                    mods,
                    key_kind(&key),
                    title,
                    context,
                    &candidates,
                    true,
                    &format!("took {}", mod_ref(mods, *i)),
                ));
                return v.clone();
            }
        }
        None
        | Some(
            Choice::KeepBoth
            | Choice::Loose(_)
            | Choice::ForceLuaPathOverride
            | Choice::BundleToggle(_),
        ) => {}
    }
    r.conflicts.push(Conflict {
        key,
        title: title.to_owned(),
        context: context.to_owned(),
        candidates,
        editable: true,
        variants: Vec::new(),
    });
    first
}

/// One candidate per distinct (mod, value): duplicate rows
/// inside one mod must not repeat the same pick in the UI.
fn dedupe_candidates(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::with_capacity(candidates.len());
    for c in candidates {
        if !out
            .iter()
            .any(|o| o.mod_index == c.mod_index && o.value == c.value)
        {
            out.push(c);
        }
    }
    out
}

fn sanitize_modid(id: &str) -> String {
    let clean: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "mod".into()
    } else {
        clean
    }
}

/// `dir/name.ext` + modid -> `dir/name__<modid>.ext`
/// (no extension: `dir/name__<modid>`; dotfiles keep their name).
fn keep_all_dest(dest: &std::path::Path, modid: &str) -> PathBuf {
    let name = dest
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let renamed = match name.rfind('.') {
        Some(dot) if dot > 0 => format!(
            "{}__{}{}",
            &name[..dot],
            sanitize_modid(modid),
            &name[dot..]
        ),
        _ => format!("{name}__{}", sanitize_modid(modid)),
    };
    dest.with_file_name(renamed)
}

fn is_text(data: &[u8]) -> bool {
    !data.contains(&0)
        && std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)).is_ok()
}

/// Comment prefix for sum-by headers/separators, by extension.
fn comment_prefix(dest: &std::path::Path) -> Option<&'static str> {
    let ext = dest.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "lua" | "sql" => "-- ",
        "cfg" | "ini" => "; ",
        "txt" | "md" | "py" | "sh" | "toml" | "yaml" | "yml" | "properties" => "# ",
        "js" | "ts" | "java" | "c" | "h" | "cpp" | "hpp" | "rs" | "cs" => "// ",
        _ => return None,
    })
}

fn sum_by_content(
    dest: &std::path::Path,
    parts: &[(String, String, Vec<u8>)], // (modid, label, content)
) -> Vec<u8> {
    let path = crate::util::slash_path(dest);
    let ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let xml = matches!(
        ext.as_str(),
        "xml" | "html" | "htm" | "ent" | "mtl" | "adb" | "manifest" | "ui"
    );
    let prefix = comment_prefix(dest).unwrap_or("");
    let line = |text: &str| -> String {
        if xml {
            format!("<!-- {text} -->\n")
        } else {
            format!("{prefix}{text}\n")
        }
    };
    let mut out = String::new();
    out.push_str(&line(&format!("Merged by ModForge: {path}")));
    out.push_str(&line(&format!(
        "Combined from {} mod(s); sections below, in merge order. Documentation form — the game will not parse this combined file.",
        parts.len()
    )));
    for (modid, label, content) in parts {
        out.push('\n');
        out.push_str(&line(&format!("===== {modid} ({label}) =====")));
        out.push_str(&String::from_utf8_lossy(content));
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.into_bytes()
}

/// Split-DDS part suffix of a dest path: `tex.dds` -> "",
/// `tex.dds.1` / `tex.dds.a` / `tex.dds.12a` -> ".1" / ".a" /
/// ".12a", anything else -> None. The whole set (main + mips +
/// alpha) is one texture and must merge as a unit: picking or
/// renaming one part without the rest corrupts the texture.
fn dds_part_suffix(dest: &std::path::Path) -> Option<String> {
    // Membership/base from the one split-DDS home; the suffix
    // is lowercased (`.1A` renames to `.1a`, as before).
    let name = dest.file_name()?.to_str()?;
    let base = crate::files::split_dds_base_ref(name)?;
    Some(name[base.len()..].to_ascii_lowercase())
}

/// Base dest of a split-DDS part (`tex.dds.1` -> `tex.dds`).
fn dds_base(dest: &std::path::Path) -> PathBuf {
    match dds_part_suffix(dest) {
        Some(suffix) if !suffix.is_empty() => {
            let text = dest.to_string_lossy();
            PathBuf::from(&text[..text.len() - suffix.len()])
        }
        _ => dest.to_path_buf(),
    }
}

fn count_emitted(stats: &mut MergeStats, dest: &std::path::Path, packed: bool) {
    if packed {
        stats.packed += 1;
    } else {
        stats.files += 1;
    }
    // One classification home (inventory): a script/adb/
    // material/entity in the result is counted as itself,
    // not as an anonymous loose file. Split-DDS parts
    // count individually here (files shipped), unlike the
    // inventory's one-unit-per-set.
    use crate::inventory::ContentKind as Kind;
    match crate::inventory::classify_content(&crate::util::slash_path(dest)) {
        Kind::Texture | Kind::Icon => stats.textures += 1,
        Kind::Audio => stats.audio += 1,
        Kind::Script => stats.scripts += 1,
        Kind::Adb => stats.adb += 1,
        Kind::Material => stats.materials += 1,
        Kind::Entity => stats.entities += 1,
        _ => {}
    }
}

/// Shared inputs for the merge phases: the source mods in merge
/// order and the user's conflict choices.
struct MergeCtx<'a, S: std::hash::BuildHasher> {
    mods: &'a [&'a ModData],
    choices: &'a HashMap<ConflictKey, Choice, S>,
}

/// (class, id, path) of an item row; keys borrow from the mods.
type ItemKey<'a> = (&'a str, &'a str, ItemPath);
/// (class, id) -> every (mod, path) shipping that id.
type ItemsById<'a> = crate::util::FastMap<(&'a str, &'a str), Vec<(usize, ItemPath)>>;

fn run<S: std::hash::BuildHasher>(
    sources: &[MergeSource],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: &MergeOptions,
    base: Option<&ModData>,
    out: &mut ModData,
    progress: Option<&MergeProgressSink>,
) -> (Run, Vec<LooseCopy>) {
    let mods: Vec<&ModData> = sources.iter().map(|s| &s.data).collect();
    let mods = &mods[..];
    let mut r = Run {
        loose_contributed: vec![0; mods.len()],
        packed_contributed: vec![0; mods.len()],
        out_id: out.id.clone(),
        warnings: sources.iter().flat_map(|s| s.warnings.clone()).collect(),
        progress: progress.cloned(),
        ..Run::default()
    };
    // Pak merge's base pools: config/localization/manifest
    // belong to the mod once, not to any one pak, so they
    // seed the output instead of self-conflicting per pak.
    if let Some(base) = base {
        out.config.clone_from(&base.config);
        out.localizations.clone_from(&base.localizations);
        r.stats.config += base.config.len();
        r.stats.localization += base
            .localizations
            .values()
            .map(indexmap::IndexMap::len)
            .sum::<usize>();
    }
    // Bundle select: whole-row picks default their
    // connected conflicts to the base mod. Defaults go
    // *under* the explicit choices — an explicit
    // per-conflict pick always wins, which is what makes
    // a bundle pick manually back-trackable part by part
    // (see `bundle`).
    if !r.checkpoint(MergePhase::Bundles, 0, 1) {
        return (r, Vec::new());
    }
    let bundles = bundle::opportunities(mods);
    let resolution = bundle_resolution(&bundles, choices);
    r.bundle_notes = bundle::notes(mods, &bundles, choices, &resolution);
    r.bundles = bundles;
    let mut effective: HashMap<ConflictKey, Choice> = resolution
        .defaults
        .iter()
        .map(|(key, base)| (key.clone(), Choice::Mod(*base)))
        .collect();
    effective.extend(
        choices
            .iter()
            .map(|(key, choice)| (key.clone(), choice.clone())),
    );
    // Explicit picks are exactly the caller's map keys:
    // borrow it instead of cloning every key into a set
    // (bundle defaults live only in `effective`).
    let explicit = choices;
    let choices = &effective;
    let ctx = MergeCtx { mods, choices };
    // Phase checkpoints between the merge phases; the long
    // loops (items, files) checkpoint inside themselves.
    // A cancelled run returns what it has and the caller
    // discards it whole — never a partial plan/output.
    if r.checkpoint(MergePhase::Config, 0, 1) {
        merge_config(&ctx, &mut r, out);
    }
    if r.checkpoint(MergePhase::Localization, 0, 1) {
        merge_localization(&ctx, &mut r, out);
        fill_loc_fallback(&options.loc_fallback, &mut r, out);
    }
    let mut copies: Vec<LooseCopy> = Vec::new();
    if r.checkpoint(MergePhase::Icons, 0, 1) {
        merge_icons(&ctx, &mut r, out, &mut copies);
    }
    let by_id = if r.checkpoint(MergePhase::Items, 0, 1) {
        merge_items(&ctx, &mut r, out)
    } else {
        Default::default()
    };
    if r.checkpoint(MergePhase::DuplicateIds, 0, 1) {
        resolve_duplicate_ids(&ctx, &mut r, out, &by_id);
    }
    if r.cancelled {
        return (r, copies);
    }
    copies.extend(merge_loose_files(
        sources,
        mods,
        game_dir,
        choices,
        &resolution.conditional,
        explicit,
        options.loose,
        &out.id,
        &mut r,
    ));
    if r.checkpoint(MergePhase::LuaLoader, 0, 1) {
        add_lua_loader(mods, &out.id, choices, &mut r, &mut copies);
    }
    (r, copies)
}

/// The game auto-runs only `Scripts/Mods/<modid>.lua`.
/// Merging armdayperk + elp shipped both entry scripts
/// verbatim but no `merged_perks.lua`, so no Lua ran at
/// all. Generate the merged entry point: it
/// `Script.LoadScript`s each source mod's shipped entry
/// script (`<source_modid>.lua` at its shipped dest, so
/// conflict picks / strategies are reflected) in
/// selection order. Originals stay byte-identical unless
/// the user force-overrides a hardcoded old path in one
/// (see `lua_path`); siblings (`elp_weapons.lua`) keep
/// loading via their own entry, `.luaBACKUP` stays inert.
/// Pak merge (one mod, entry already `<modid>.lua`)
/// generates nothing.
fn add_lua_loader<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    out_id: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    r: &mut Run,
    copies: &mut Vec<LooseCopy>,
) {
    let dest_of = |copy: &LooseCopy| crate::util::slash_path(&copy.dest);
    let entry_dest = format!("Data/Scripts/Mods/{out_id}.lua");
    // Shipped source entry scripts, selection order.
    let mut load: Vec<(usize, String)> = Vec::new(); // (mod, inner)
    for (mi, m) in mods.iter().enumerate() {
        if m.id.eq_ignore_ascii_case(out_id) {
            continue;
        }
        let want = format!("Data/Scripts/Mods/{}.lua", m.id);
        if let Some(copy) = copies
            .iter()
            .find(|c| c.pack_into.is_none() && dest_of(c).eq_ignore_ascii_case(&want))
        {
            let inner = dest_of(copy)
                .strip_prefix("Data/")
                .unwrap_or(&want)
                .to_owned();
            if !load.iter().any(|(_, i)| i.eq_ignore_ascii_case(&inner)) {
                load.push((mi, inner));
            }
        }
    }
    // Hardcoded old mod folder (`mods/armdayperk/...`)
    // and other source-id references in shipped scripts:
    // warn per script, rewrite only on per-warning opt-in.
    // Before the loader exists, so its LoadScript lines
    // never warn; also when no entry script ships at all.
    lua_path::scan_shipped_scripts(mods, out_id, choices, r, copies);
    if load.is_empty() {
        return;
    }
    // An entry point already ships at the merged name.
    if let Some(existing) = copies
        .iter()
        .position(|c| c.pack_into.is_none() && dest_of(c).eq_ignore_ascii_case(&entry_dest))
    {
        // It is a source mod's own entry (merged id kept
        // that mod's id): rename that copy aside (content
        // byte-identical) and load it in selection order,
        // instead of the loader overwriting it or
        // LoadScript-ing itself.
        let owner = mods.iter().position(|m| m.id.eq_ignore_ascii_case(out_id));
        let Some(owner) = owner else {
            r.warnings.push(format!(
                "Scripts/Mods/{out_id}.lua already ships in the merge, so no generated entry-point loader was added; the merged mods' entry scripts ({}) will only run if that file loads them",
                load.iter()
                    .map(|(_, inner)| inner.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            return;
        };
        let taken: HashSet<String> = copies.iter().map(|c| dest_of(c).to_lowercase()).collect();
        let mut renamed = format!("Scripts/Mods/{out_id}_merged_entry.lua");
        let mut n = 2;
        while taken.contains(&format!("data/{}", renamed.to_lowercase())) {
            renamed = format!("Scripts/Mods/{out_id}_merged_entry{n}.lua");
            n += 1;
        }
        copies[existing].dest = PathBuf::from("Data").join(&renamed);
        r.loose_notes.push(format!(
            "entry script Scripts/Mods/{out_id}.lua (from {}) renamed to {renamed} so the generated loader can take the entry-point name; content unchanged",
            mod_ref(mods, owner)
        ));
        load.push((owner, renamed));
        load.sort_by_key(|(mi, _)| *mi);
    }
    let mut content = format!(
        "-- Generated by ModForge merge: entry point for '{out_id}'.\n\
         -- The game auto-runs only Scripts/Mods/{out_id}.lua, so this\n\
         -- loads each merged mod's entry script in merge order.\n\
         -- Original scripts are unchanged.\n"
    );
    for (_, inner) in &load {
        let escaped = inner.replace('\\', "\\\\").replace('"', "\\\"");
        use std::fmt::Write as _;
        let _ = writeln!(content, "Script.LoadScript(\"{escaped}\")");
    }
    let origin = format!(
        "entry-point loader for {}",
        load.iter()
            .map(|(mi, inner)| format!("{}: {inner}", mod_ref(mods, *mi)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    r.loose_notes.push(format!(
        "generated entry-point loader Scripts/Mods/{out_id}.lua loads {}",
        load.iter()
            .map(|(_, inner)| inner.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    emit_generated(
        r,
        copies,
        &PathBuf::from(&entry_dest),
        content.into_bytes(),
        &origin,
        &[],
    );
}

/// Config phase (cvar names are case-insensitive).
fn merge_config<S: std::hash::BuildHasher>(ctx: &MergeCtx<'_, S>, r: &mut Run, out: &mut ModData) {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (String, Vec<(usize, String)>)> = HashMap::new();
    for (mi, m) in ctx.mods.iter().enumerate() {
        for (k, v) in &m.config {
            let lk = k.to_ascii_lowercase();
            if !groups.contains_key(&lk) {
                order.push(lk.clone());
                groups.insert(lk.clone(), (k.clone(), Vec::new()));
            }
            if let Some(g) = groups.get_mut(&lk) {
                g.1.push((mi, v.clone()));
            }
        }
    }
    for lk in &order {
        let Some((display, vals)) = groups.get(lk) else {
            continue;
        };
        let v = pick_text(
            ctx.mods,
            r,
            ConflictKey::Config(lk.clone()),
            display,
            "mod.cfg",
            vals,
            ctx.choices,
        );
        out.config.insert(display.clone(), v);
        r.stats.config += 1;
    }
}

/// Localization phase: per (language, key) text pick.
fn merge_localization<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
) {
    let mut langs: HashMap<String, Language> = HashMap::new();
    let mut loc_order: Vec<(String, String)> = Vec::new();
    let mut loc: HashMap<(String, String), Vec<(usize, String)>> = HashMap::new();
    for (mi, m) in ctx.mods.iter().enumerate() {
        for (lang, entries) in &m.localizations {
            let stem = lang.pak_stem().to_owned();
            langs.insert(stem.clone(), *lang);
            for (k, v) in entries {
                let key = (stem.clone(), k.clone());
                if !loc.contains_key(&key) {
                    loc_order.push(key.clone());
                }
                loc.entry(key).or_default().push((mi, v.clone()));
            }
        }
    }
    for key in &loc_order {
        let Some(vals) = loc.get(key) else {
            continue;
        };
        let v = pick_text(
            ctx.mods,
            r,
            ConflictKey::Loc(key.0.clone(), key.1.clone()),
            &key.1,
            &key.0,
            vals,
            ctx.choices,
        );
        if let Some(lang) = langs.get(&key.0) {
            out.localizations
                .entry(*lang)
                .or_default()
                .insert(key.1.clone(), v);
            r.stats.localization += 1;
        }
    }
}

/// Localization fallback fill (opt-in, chain non-empty):
/// a key missing in a shipped language takes the first
/// chain language's merged text. Sources are the merged
/// pools as the per-language phase left them (a filled
/// value never fills another language — the chain order
/// is the user's, not a cascade), a present key is never
/// overwritten (empty string is a real translation), and
/// languages the merge does not ship are not invented:
/// fill only completes languages already present. Every
/// filled key is reported (plan + provenance), marked as
/// filled, because whether the game falls back on its
/// own is unproven and the shipped text must stay
/// auditable as not-a-translation.
fn fill_loc_fallback(chain: &[Language], r: &mut Run, out: &mut ModData) {
    if chain.is_empty() || out.localizations.len() < 2 {
        return;
    }
    // Key universe in merged order: languages in pool
    // order, keys in each pool's order, first sight wins.
    let mut keys: Vec<String> = Vec::new();
    for entries in out.localizations.values() {
        for key in entries.keys() {
            if !keys.contains(key) {
                keys.push(key.clone());
            }
        }
    }
    // Snapshot of real merged text; fills read only this.
    let snapshot = out.localizations.clone();
    let languages: Vec<Language> = out.localizations.keys().copied().collect();
    for language in languages {
        let mut filled: Vec<(String, Language)> = Vec::new();
        for key in &keys {
            if snapshot
                .get(&language)
                .is_some_and(|entries| entries.contains_key(key))
            {
                continue;
            }
            let Some((from, text)) =
                chain
                    .iter()
                    .filter(|from| **from != language)
                    .find_map(|from| {
                        snapshot
                            .get(from)
                            .and_then(|entries| entries.get(key))
                            .map(|text| (*from, text.clone()))
                    })
            else {
                continue;
            };
            out.localizations
                .entry(language)
                .or_default()
                .insert(key.clone(), text);
            filled.push((key.clone(), from));
        }
        if !filled.is_empty() {
            r.stats.localization += filled.len();
            r.stats.loc_filled += filled.len();
            for (key, from) in &filled {
                r.loc_fallback_notes.push(format!(
                    "{}: {key} filled from {} (fallback, not a translation)",
                    language.name(),
                    from.name()
                ));
            }
            r.loc_fallback.push(LocFallbackFill { language, filled });
        }
    }
}

/// Icons phase: identical icons dedupe, differing ones conflict.
///
/// Grouped by inner mount path alone, case-insensitive —
/// never by full [`ItemPath`]: the pak half differs per
/// source mod (`a.pak:Libs/…/x.dds` vs `b.pak:libs/…/x.dds`
/// is one game path), and keying on it let differing
/// copies sail past as separate packed textures with no
/// conflict, racing for the same inner path in the merged
/// pak. A differing icon is a manual texture conflict
/// like any other DDS, whatever the loose-file strategy.
fn merge_icons<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
    copies: &mut Vec<LooseCopy>,
) {
    let mut icon_order: Vec<String> = Vec::new();
    let mut icons: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (mi, m) in ctx.mods.iter().enumerate() {
        for (ii, icon) in m.icons().iter().enumerate() {
            let key = icon.path.inner().replace('\\', "/").to_ascii_lowercase();
            if !icons.contains_key(&key) {
                icon_order.push(key.clone());
            }
            icons.entry(key).or_default().push((mi, ii));
        }
    }
    for key in &icon_order {
        let Some(all_refs) = icons.get(key) else {
            continue;
        };
        // One candidate per mod: a mod shipping the same
        // icon twice (two paks, pak + loose) collapses to
        // its first copy — differing later copies are
        // named, never silent (the icon top-up's rule).
        let mut refs: Vec<(usize, usize)> = Vec::new();
        for &(m, i) in all_refs {
            match refs.iter().find(|(kept, _)| *kept == m) {
                None => refs.push((m, i)),
                Some(&(_, kept)) => {
                    let icon = &ctx.mods[m].icons()[i];
                    if icon.data != ctx.mods[m].icons()[kept].data {
                        let warning = format!(
                            "icon {} ships with different content in more than one place in mod {}; the first copy wins in the merge",
                            icon.path.inner(),
                            ctx.mods[m].id
                        );
                        if !r.warnings.contains(&warning) {
                            r.warnings.push(warning);
                        }
                    }
                }
            }
        }
        let (fm, fi) = refs[0];
        let first = &ctx.mods[fm].icons()[fi];
        // Byte equality, not fingerprint equality: identical
        // means identical.
        let same = refs
            .iter()
            .all(|(m, i)| ctx.mods[*m].icons()[*i].data == first.data);
        // Card title like other DDS conflicts: the shipped
        // dest, canonical casing, not a source pak path.
        let title = format!(
            "Data/{}",
            crate::paths::canonical_inner_path(first.path.inner())
        );
        let (chosen, chosen_ref) = if same {
            if refs.len() > 1 {
                r.stats.identical += 1;
            }
            (first, (fm, fi))
        } else {
            let key = ConflictKey::Icon(key.clone());
            let candidates = dedupe_candidates(
                refs.iter()
                    .map(|(m, i)| Candidate {
                        mod_index: *m,
                        value: format!(
                            "{} bytes · #{:08x}",
                            ctx.mods[*m].icons()[*i].data.len(),
                            fingerprint(&ctx.mods[*m].icons()[*i].data) & 0xffff_ffff
                        ),
                    })
                    .collect(),
            );
            match ctx.choices.get(&key) {
                Some(Choice::Mod(want)) if refs.iter().any(|(m, _)| m == want) => {
                    let (m, i) = refs
                        .iter()
                        .find(|(m, _)| m == want)
                        .copied()
                        .unwrap_or((fm, fi));
                    r.resolved.push(resolved_line(
                        ctx.mods,
                        ConflictKind::Icon,
                        &title,
                        "texture",
                        &candidates,
                        false,
                        &format!("took {}", mod_ref(ctx.mods, *want)),
                    ));
                    (&ctx.mods[m].icons()[i], (m, i))
                }
                _ => {
                    r.conflicts.push(Conflict {
                        key,
                        title,
                        context: "texture".into(),
                        candidates,
                        editable: false,
                        variants: Vec::new(),
                    });
                    (first, (fm, fi))
                }
            }
        };
        // Dest casing is the group's first-seen casing
        // (like file textures), so the conflict title is
        // the shipped path whoever wins the pick; the pool
        // copy carries that same inner so export stages
        // exactly the packed entry, not a case twin.
        let inner = crate::paths::canonical_inner_path(first.path.inner());
        let mut shipped = chosen.clone();
        shipped.path = chosen.path.with_inner(&inner);
        out.push_icon(shipped);
        r.stats.icons += 1;
        // The pool icon also ships as a packed copy, so
        // the merged folder holds it in the Data pak even
        // before export (export stages the same inner from
        // the pool and dedupes identical). Raw bytes only.
        let dest = PathBuf::from("Data").join(&inner);
        let pak_rel = merged_pak_rel(&r.out_id);
        r.packed_copies.push(format!(
            "{}:{} <- {}: {} ({} bytes)",
            crate::util::slash_path(&pak_rel),
            inner,
            mod_ref(ctx.mods, chosen_ref.0),
            chosen.path,
            chosen.data.len()
        ));
        count_emitted(&mut r.stats, &dest, true);
        if same {
            for (m, _) in &refs {
                credit_packed(r, *m, 1);
            }
        } else {
            credit_packed(r, chosen_ref.0, 1);
        }
        copies.push(LooseCopy {
            dest,
            kind: LooseCopyKind::Memory(chosen.data.clone().into()),
            pack_into: Some(pak_rel),
        });
    }
}

/// Items phase: merge every (class, id, path) key, returning the
/// (class, id) index the duplicate-id pass needs.
fn merge_items<'a, S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'a, S>,
    r: &mut Run,
    out: &mut ModData,
) -> ItemsById<'a> {
    // Borrowed keys: cloning class+id strings per row into
    // both maps was two allocations per item per merge.
    let mut item_order: Vec<ItemKey<'_>> = Vec::new();
    let mut items: crate::util::FastMap<ItemKey<'_>, Vec<(usize, usize)>> =
        crate::util::FastMap::default();
    let mut by_id: ItemsById<'_> = crate::util::FastMap::default();
    // Empty-id template placeholders never merge (load
    // drops them; this is the defense for in-memory rows):
    // identical templates from dozens of mods kept-both
    // into `_dup` paks that shadowed the real tables.
    let mut templates = 0usize;
    for (mi, m) in ctx.mods.iter().enumerate() {
        for (ii, item) in m.items.iter().enumerate() {
            if item.has_empty_identity() {
                templates += 1;
                continue;
            }
            let key = (item.entry.class, item.id.as_str(), item.path);
            if !items.contains_key(&key) {
                item_order.push(key);
            }
            items.entry(key).or_default().push((mi, ii));
            by_id
                .entry((item.entry.class, item.id.as_str()))
                .or_default()
                .push((mi, item.path));
        }
    }
    if let Some(warning) = crate::services::template_rows_warning(templates) {
        r.warnings.push(warning);
    }
    for (index, key) in item_order.iter().enumerate() {
        // Chunked: per-key checkpoints would swamp the sink
        // at base-game scale for no cancel-latency gain.
        if index % 64 == 0 && !r.checkpoint(MergePhase::Items, index, item_order.len()) {
            break;
        }
        let Some(refs) = items.get(key) else {
            continue;
        };
        merge_item_key(ctx, r, out, key, refs);
    }
    by_id
}

/// Merge one (class, id, path) key across the mods shipping it:
/// verbatim carry, identical-set dedupe, whole-set / whole-item
/// pick, or attribute-level merge, in that order.
fn merge_item_key<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
    key: &ItemKey<'_>,
    refs: &[(usize, usize)],
) {
    let mods = ctx.mods;
    let (fm, fi) = refs[0];
    let first = &mods[fm].items[fi];
    // Rows grouped by mod. The id is not always unique
    // within a table (generic combat tables key rows by
    // action_type_id, shared by dozens of distinct rows),
    // so several rows from one mod under one key are a
    // set, not versions of one item: attribute-merging
    // them conflicts the mod against itself (the same
    // candidate repeated per row) and collapses the set
    // to a single row.
    let mut per_mod: Vec<(usize, Vec<usize>)> = Vec::new();
    for (m, i) in refs {
        match per_mod.iter_mut().find(|(pm, _)| pm == m) {
            Some((_, rows)) => rows.push(*i),
            None => per_mod.push((*m, vec![*i])),
        }
    }
    if per_mod.len() == 1 {
        // Only one mod ships this key: carry every row
        // verbatim, however many share the id.
        let (m, rows) = &per_mod[0];
        push_item_rows(mods, out, &mut r.stats, *m, rows);
        return;
    }
    // Identical row sets (as multisets) in every mod
    // dedupe to one set.
    if per_mod.iter().all(|g| same_item_set(mods, &per_mod[0], g)) {
        r.stats.identical += 1;
        let (m, rows) = &per_mod[0];
        push_item_rows(mods, out, &mut r.stats, *m, rows);
        return;
    }
    let ikey = item_key(key.0, key.1, &key.2);
    if per_mod.iter().any(|(_, rows)| rows.len() > 1) {
        // Non-unique id in at least one mod and the sets
        // differ: rows cannot be matched across mods, so
        // pick one mod's whole set for this id.
        pick_item_set(ctx, r, out, key, &per_mod, ikey);
        return;
    }
    let all_attrs = refs
        .iter()
        .all(|(m, i)| matches!(mods[*m].items[*i].body, ItemBody::Attributes(_)));
    if !all_attrs {
        // Storm / mixed bodies: whole-item pick.
        pick_whole_item(ctx, r, out, key, refs, first, ikey);
        return;
    }
    merge_item_attributes(ctx, r, out, key, refs, first, &ikey);
}

/// Carry one mod's rows for a key into the output, verbatim.
fn push_item_rows(
    mods: &[&ModData],
    out: &mut ModData,
    stats: &mut MergeStats,
    m: usize,
    rows: &[usize],
) {
    for i in rows {
        out.items.push(mods[m].items[*i].clone());
    }
    stats.items += rows.len();
}

/// Two mods' row sets for one key are the same multiset of rows.
fn same_item_set(mods: &[&ModData], a: &(usize, Vec<usize>), b: &(usize, Vec<usize>)) -> bool {
    if a.1.len() != b.1.len() {
        return false;
    }
    let mut used = vec![false; b.1.len()];
    a.1.iter().all(|ai| {
        match b
            .1
            .iter()
            .enumerate()
            .find(|(n, bi)| !used[*n] && mods[a.0].items[*ai].same_content(&mods[b.0].items[**bi]))
        {
            Some((n, _)) => {
                used[n] = true;
                true
            }
            None => false,
        }
    })
}

/// Non-unique id with differing row sets: pick one mod's whole
/// set for this id (rows cannot be matched across mods).
fn pick_item_set<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
    key: &ItemKey<'_>,
    per_mod: &[(usize, Vec<usize>)],
    ikey: String,
) {
    let (mods, choices) = (ctx.mods, ctx.choices);
    let ckey = ConflictKey::ItemBody(ikey);
    let picked = match choices.get(&ckey) {
        Some(Choice::Mod(want)) => per_mod.iter().find(|(m, _)| m == want),
        _ => None,
    };
    let context = format!(
        "{} · {} · id shared by several rows; pick one mod's set",
        key.0, key.2
    );
    let candidates: Vec<Candidate> = per_mod
        .iter()
        .map(|(m, rows)| Candidate {
            mod_index: *m,
            value: format!("{} row(s) with this id", rows.len()),
        })
        .collect();
    if let Some((m, rows)) = picked {
        r.resolved.push(resolved_line(
            mods,
            ConflictKind::ItemBody,
            key.1,
            &context,
            &candidates,
            false,
            &format!("took {}'s set", mod_ref(mods, *m)),
        ));
        push_item_rows(mods, out, &mut r.stats, *m, rows);
    } else {
        r.conflicts.push(Conflict {
            key: ckey,
            title: key.1.to_owned(),
            context,
            candidates,
            editable: false,
            variants: Vec::new(),
        });
        let (m, rows) = &per_mod[0];
        push_item_rows(mods, out, &mut r.stats, *m, rows);
    }
}

/// Storm / mixed bodies: whole-item pick.
fn pick_whole_item<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
    key: &ItemKey<'_>,
    refs: &[(usize, usize)],
    first: &ModItem,
    ikey: String,
) {
    let (mods, choices) = (ctx.mods, ctx.choices);
    let ckey = ConflictKey::ItemBody(ikey);
    let picked = match choices.get(&ckey) {
        Some(Choice::Mod(want)) => refs.iter().find(|(m, _)| m == want).copied(),
        _ => None,
    };
    let context = format!("{} · {}", key.0, key.2);
    let candidates = dedupe_candidates(
        refs.iter()
            .map(|(m, i)| Candidate {
                mod_index: *m,
                value: match &mods[*m].items[*i].body {
                    ItemBody::Attributes(a) => {
                        format!("{} attributes", a.len())
                    }
                    ItemBody::Storm(_) => "STORM definition".into(),
                },
            })
            .collect(),
    );
    r.stats.items += 1;
    if let Some((m, i)) = picked {
        r.resolved.push(resolved_line(
            mods,
            ConflictKind::ItemBody,
            key.1,
            &context,
            &candidates,
            false,
            &format!("took {}", mod_ref(mods, m)),
        ));
        out.items.push(mods[m].items[i].clone());
    } else {
        r.conflicts.push(Conflict {
            key: ckey,
            title: key.1.to_owned(),
            context,
            candidates,
            editable: false,
            variants: Vec::new(),
        });
        out.items.push(first.clone());
    }
}

/// Attribute-level merge: union of attribute names, per-attribute
/// pick (identical values pass, differing ones conflict).
fn merge_item_attributes<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
    key: &ItemKey<'_>,
    refs: &[(usize, usize)],
    first: &ModItem,
    ikey: &str,
) {
    let (mods, choices) = (ctx.mods, ctx.choices);
    // Attribute-level merge: union of attribute names, per-attribute pick.
    let mut names: Vec<&'static str> = Vec::new();
    for (m, i) in refs {
        if let ItemBody::Attributes(attrs) = &mods[*m].items[*i].body {
            for a in attrs {
                if !names.contains(&a.name) {
                    names.push(a.name);
                }
            }
        }
    }
    let mut merged: Vec<Attribute> = Vec::new();
    for name in names {
        let mut have: Vec<(usize, &Attribute)> = Vec::new();
        for (m, i) in refs {
            if let ItemBody::Attributes(attrs) = &mods[*m].items[*i].body
                && let Some(a) = attrs.iter().find(|a| a.name == name)
            {
                have.push((*m, a));
            }
        }
        let fa = have[0].1;
        if have.iter().all(|(_, a)| a.value == fa.value) {
            merged.push(fa.clone());
            continue;
        }
        let ckey = ConflictKey::ItemAttr(ikey.to_owned(), name.to_owned());
        let editable = matches!(fa.value, AttrValue::Double(_) | AttrValue::Str(_));
        let (resolved, outcome) = match choices.get(&ckey) {
            Some(Choice::Mod(want)) => (
                have.iter()
                    .find(|(m, _)| m == want)
                    .map(|(_, a)| (*a).clone()),
                Some(format!("took {}", mod_ref(mods, *want))),
            ),
            Some(Choice::Custom(text)) if editable => {
                let attr = match &fa.value {
                    AttrValue::Double(_) => {
                        if let Ok(n) = text.trim().parse::<f64>() {
                            Some(Attribute {
                                name,
                                value: AttrValue::Double(n),
                            })
                        } else {
                            r.errors
                                .push(format!("'{text}' is not a number ({} / {name})", key.1));
                            None
                        }
                    }
                    _ => Some(Attribute {
                        name,
                        value: AttrValue::Str(text.clone()),
                    }),
                };
                (attr, Some(format!("custom value {}", shown(text))))
            }
            _ => (None, None),
        };
        let candidates = dedupe_candidates(
            have.iter()
                .map(|(m, a)| Candidate {
                    mod_index: *m,
                    value: a.display_value(),
                })
                .collect(),
        );
        if let Some(a) = resolved {
            if let Some(outcome) = outcome {
                r.resolved.push(resolved_line(
                    mods,
                    ConflictKind::ItemAttribute,
                    &format!("{} · {name}", key.1),
                    &format!("{} · {}", key.0, key.2),
                    &candidates,
                    true,
                    &outcome,
                ));
            }
            merged.push(a);
        } else {
            r.conflicts.push(Conflict {
                key: ckey,
                title: format!("{} · {name}", key.1),
                context: format!("{} · {}", key.0, key.2),
                candidates,
                editable,
                variants: Vec::new(),
            });
            merged.push(fa.clone());
        }
    }
    let mut item = first.clone();
    item.body = ItemBody::Attributes(merged);
    out.items.push(item);
    r.stats.items += 1;
    r.stats.auto_merged_items += 1;
}

/// Same class+id under several paths (see the note in the body):
/// dedupe identical bodies, conflict on differing ones.
fn resolve_duplicate_ids<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    out: &mut ModData,
    by_id: &ItemsById<'_>,
) {
    // Same class+id under several paths: the game loads every
    // version, so this is never silently dropped. Identical
    // bodies dedupe to one; differing bodies are a conflict —
    // keep both paths, or keep only one mod's version.
    // One index over the merged items + one retain at the
    // end: rescanning and retaining over all items per
    // duplicate group was O(groups x items). Groups are
    // disjoint by (class, id), so the union of drops is
    // exactly what the sequential retains removed.
    let mut out_by_id: crate::util::FastMap<(&str, &str), Vec<usize>> =
        crate::util::FastMap::default();
    for (i, it) in out.items.iter().enumerate() {
        out_by_id
            .entry((it.entry.class, it.id.as_str()))
            .or_default()
            .push(i);
    }
    let mut dup_keys: Vec<(&str, &str)> = by_id
        .iter()
        .filter(|(_, list)| list.iter().map(|(_, p)| p).collect::<HashSet<_>>().len() >= 2)
        .map(|(key, _)| *key)
        .collect();
    dup_keys.sort_unstable();
    let mut drop: crate::util::FastSet<usize> = crate::util::FastSet::default();
    // Manual rows apply after the loop: out_by_id borrows
    // out.items' class/id strings for its whole lifetime.
    let mut manual_rows: Vec<(usize, Vec<ModItem>)> = Vec::new();
    for (class, id) in dup_keys {
        let list = &by_id[&(class, id)];
        let Some(idxs) = out_by_id.get(&(class, id)) else {
            continue;
        };
        if idxs.len() < 2 {
            continue;
        }
        r.stats.duplicate_ids += 1;
        // Provenance: who ships this id where, deduped.
        let mut shipped: Vec<String> = Vec::new();
        for (m, path) in list {
            let line = format!("{} @ {path}", mod_ref(ctx.mods, *m));
            if !shipped.contains(&line) {
                shipped.push(line);
            }
        }
        let shipped = shipped.join("; ");
        let first_body = &out.items[idxs[0]].body;
        if idxs.iter().all(|i| &out.items[*i].body == first_body) {
            // identical under several paths: one copy is enough
            r.stats.identical += 1;
            r.duplicate_notes.push(format!(
                "{class} '{id}': {shipped} -> identical bodies, deduped to one copy (kept {})",
                out.items[idxs[0]].path
            ));
            drop.extend(idxs[1..].iter().copied());
            continue;
        }
        let ckey = ConflictKey::DuplicateId(format!("{class}|{id}"));
        match ctx.choices.get(&ckey) {
            Some(Choice::KeepBoth) => {
                r.duplicate_notes.push(format!(
                    "{class} '{id}': {shipped} -> kept all {} paths (all versions load in game)",
                    idxs.len()
                ));
                r.warnings.push(format!(
                    "{class} '{id}' kept under {} paths; both versions will load in game.",
                    idxs.len()
                ));
            }
            Some(Choice::Mod(want)) => {
                let keep_paths: HashSet<ItemPath> = list
                    .iter()
                    .filter(|(m, _)| m == want)
                    .map(|(_, p)| *p)
                    .collect();
                let dropped: Vec<String> = idxs
                    .iter()
                    .filter(|i| !keep_paths.contains(&out.items[**i].path))
                    .map(|i| out.items[*i].path.to_string())
                    .collect();
                r.duplicate_notes.push(format!(
                    "{class} '{id}': {shipped} -> took {} only{}",
                    mod_ref(ctx.mods, *want),
                    if dropped.is_empty() {
                        String::new()
                    } else {
                        format!("; dropped {}", dropped.join(", "))
                    }
                ));
                drop.extend(
                    idxs.iter()
                        .filter(|i| !keep_paths.contains(&out.items[**i].path))
                        .copied(),
                );
            }
            Some(Choice::Custom(text)) => {
                // Manual merged rows: one row, a sibling-row
                // fragment (mod a's row + mod b's row), the
                // table group, or a <database> document —
                // every row in the text ships, replacing
                // every candidate.
                let template = out.items[idxs[0]].clone();
                match crate::services::items_from_xml_text(text, &template) {
                    Ok(parsed) => {
                        for warning in &parsed.warnings {
                            r.warnings
                                .push(format!("{class} '{id}' manual rows: {warning}"));
                        }
                        let n = parsed.items.len();
                        manual_rows.push((idxs[0], parsed.items));
                        r.duplicate_notes.push(format!(
                            "{class} '{id}': {shipped} -> manual text ({})",
                            if n == 1 {
                                "single merged row".to_owned()
                            } else {
                                format!("{n} merged rows")
                            }
                        ));
                        drop.extend(idxs[1..].iter().copied());
                    }
                    Err(e) => {
                        r.warnings.push(format!(
                            "{class} '{id}' manual rows do not parse ({e}); conflict stays unresolved"
                        ));
                        push_duplicate_conflict(ctx, r, class, id, idxs.len(), list, &shipped);
                    }
                }
            }
            _ => {
                push_duplicate_conflict(ctx, r, class, id, idxs.len(), list, &shipped);
            }
        }
    }
    // Manual rows replace their first candidate slot;
    // extra rows insert right after it (descending index
    // order keeps earlier slots valid).
    manual_rows.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
    for (i, rows) in manual_rows {
        let extra = rows.len().saturating_sub(1);
        r.stats.items += extra;
        let mut rows = rows.into_iter();
        if let Some(first) = rows.next() {
            out.items[i] = first;
        }
        for (offset, row) in rows.enumerate() {
            out.items.insert(i + 1 + offset, row);
        }
        // Inserts shift later drop indices; drops were
        // recorded pre-insert, so shift those past i.
        if extra > 0 {
            drop = drop
                .into_iter()
                .map(|d| if d > i { d + extra } else { d })
                .collect();
        }
    }
    if !drop.is_empty() {
        r.stats.items -= drop.len();
        let mut n = 0;
        out.items.retain(|_| {
            let keep = !drop.contains(&n);
            n += 1;
            keep
        });
    }
}

/// Unresolved duplicate-id conflict, with each candidate's
/// row XML for the manual merged-result editor.
fn push_duplicate_conflict<S: std::hash::BuildHasher>(
    ctx: &MergeCtx<'_, S>,
    r: &mut Run,
    class: &str,
    id: &str,
    paths: usize,
    list: &[(usize, ItemPath)],
    shipped: &str,
) {
    let mut cands: Vec<Candidate> = Vec::new();
    let mut variants: Vec<(usize, String)> = Vec::new();
    for (m, path) in list {
        if cands
            .iter()
            .any(|c: &Candidate| c.mod_index == *m && c.value == path.to_string())
        {
            continue;
        }
        cands.push(Candidate {
            mod_index: *m,
            value: path.to_string(),
        });
        if let Some(item) = ctx.mods.get(*m).and_then(|md| {
            md.items
                .iter()
                .find(|i| i.entry.class == class && i.id == id && i.path == *path)
        }) {
            variants.push((*m, crate::services::item_to_xml_text(item)));
        }
    }
    r.duplicate_notes.push(format!(
        "{class} '{id}': {shipped} -> unresolved (keep all, one mod's, or manual text)"
    ));
    r.conflicts.push(Conflict {
        key: ConflictKey::DuplicateId(format!("{class}|{id}")),
        title: id.to_owned(),
        context: format!(
            "{class} · same id under {paths} paths; keep both, one mod's, or edit the merged row"
        ),
        candidates: cands,
        editable: false,
        variants,
    });
}

/// (mod, top, rel, kind, size) loose-file candidate before
/// classification; `top` is "Data", "Localization" or "" (mod root).
type LooseCandidate = (usize, String, String, FileSrcKind, u64);
/// One mod's variant of a loose-file unit: (mod, [(part suffix, src)]).
type LooseVariant = (usize, Vec<(String, FileSrc)>);
/// Identity signature of a variant: (suffix, size, content hash)
/// per part, sorted.
type VariantSig = Vec<(String, u64, Option<u64>)>;
/// Variants grouped by identical content: (signature, variants).
type VariantGroups<'a> = Vec<(VariantSig, Vec<&'a LooseVariant>)>;

/// Everything under Data/ and Localization/, plus extra files at
/// the mod root (readmes etc.), preserving paths — including
/// entries inside source .paks, which merge like loose files.
/// Represented content is not copied twice: manifest/config are
/// regenerated, table XML / icons / localization text already
/// loaded into ModData merge through items/icons/text, and
/// generated localization tables come from the merged text.
/// Only genuinely unmergeable entries (unsafe inner paths,
/// unreadable paks, 0-byte vanilla .tbl) are skipped, each
/// warned individually — never a whole pak.
#[allow(
    clippy::too_many_arguments,
    reason = "one merge phase's inputs; bundling hides the borrow split"
)]
fn merge_loose_files<S: std::hash::BuildHasher, E: std::hash::BuildHasher>(
    sources: &[MergeSource],
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    bundle_conditional: &HashSet<ConflictKey>,
    explicit: &HashMap<ConflictKey, Choice, E>,
    loose: LooseStrategy,
    out_id: &str,
    r: &mut Run,
) -> Vec<LooseCopy> {
    let mut copies: Vec<LooseCopy> = Vec::new();
    if game_dir.trim().is_empty() {
        return copies;
    }
    let candidates = collect_loose_candidates(sources, mods, game_dir, r);
    if r.cancelled {
        return copies;
    }
    let (file_order, files) = classify_loose_candidates(mods, out_id, r, candidates);
    if r.cancelled {
        return copies;
    }
    let (unit_order, units) = group_loose_units(&file_order, &files);
    // every dest name that exists, so keep-all renames never
    // collide with a real file or each other; borrowed
    // from file_order (cloning every dest string into the
    // set was per-merge waste), renames land in `renamed`
    let reserved: HashSet<&str> = file_order.iter().map(String::as_str).collect();
    let mut merge = LooseMerge {
        mods,
        game_dir,
        choices,
        bundle_conditional,
        explicit,
        loose,
        reserved,
        renamed: HashSet::new(),
        vanilla_cache: HashMap::new(),
        n_whatever: 0,
        n_keep_all: 0,
        n_sum_by: 0,
    };
    merge.resolve_units(r, &mut copies, &unit_order, &units);
    copies
}

/// Walk each source's roots, listing loose files and
/// `.pak` entries as candidates (unreadable paks warn and
/// are skipped whole; their entries never reach
/// classification).
fn collect_loose_candidates(
    sources: &[MergeSource],
    mods: &[&ModData],
    game_dir: &str,
    r: &mut Run,
) -> Vec<LooseCandidate> {
    // (mod, top, rel, kind, size) candidates before classification
    let mut candidates: Vec<LooseCandidate> = Vec::new();
    for (mi, source) in sources.iter().enumerate() {
        if !r.checkpoint(MergePhase::CollectFiles, mi, sources.len()) {
            break;
        }
        let m = mods[mi];
        for root in &source.roots {
            match root {
                SourceRoot::ModFolder | SourceRoot::Folder(_) => {
                    let folder = match root {
                        SourceRoot::Folder(folder) => folder.clone(),
                        _ => mod_folder(game_dir, &m.id),
                    };
                    // Every case-variant Data/Localization
                    // folder merges (canonical first): picking
                    // one spelling dropped the other's files.
                    for (dirs, top) in [
                        (child_dirs_ci(&folder, "Data"), "Data"),
                        (child_dirs_ci(&folder, "Localization"), "Localization"),
                    ] {
                        for dir in dirs {
                            collect_root_candidates(mi, m, &dir, top, true, &mut candidates, r);
                        }
                    }
                    collect_root_candidates(mi, m, &folder, "", true, &mut candidates, r);
                }
                SourceRoot::Pak { top, pak } => {
                    collect_pak_candidates(mi, m, pak, top, &mut candidates, r);
                }
                SourceRoot::LooseTree { top, dir } => {
                    collect_root_candidates(mi, m, dir, top, false, &mut candidates, r);
                }
                SourceRoot::RootFiles { dir } => {
                    collect_root_candidates(mi, m, dir, "", false, &mut candidates, r);
                }
                SourceRoot::PakTree { top, dir } => {
                    collect_root_candidates(mi, m, dir, top, true, &mut candidates, r);
                }
            }
        }
        // In-memory carried entries fill dests disk no
        // longer has (folder deleted after a full load,
        // unreadable pak): disk stays authoritative per
        // dest, so a present file/entry never duplicates.
        let disk_dests: HashSet<String> = candidates
            .iter()
            .filter(|(index, ..)| *index == mi)
            .map(|(_, top, rel, ..)| format!("{top}/{rel}").to_lowercase())
            .collect();
        for entry in &source.data.carried {
            let top = entry.top();
            let rel = if top.is_empty() {
                entry.dest.clone()
            } else {
                entry.inner().to_owned()
            };
            if disk_dests.contains(&format!("{top}/{rel}").to_lowercase()) {
                continue;
            }
            let origin = entry.origin.as_ref().map_or_else(
                || entry.dest.clone(),
                |origin| format!("{origin}:{}", entry.inner()),
            );
            candidates.push((
                mi,
                top.to_owned(),
                rel,
                FileSrcKind::Memory(entry.data.clone(), origin),
                entry.data.len() as u64,
            ));
        }
    }
    candidates
}

/// One pak's entries as candidates under `top`.
fn collect_pak_candidates(
    mi: usize,
    m: &ModData,
    pak: &std::path::Path,
    top: &str,
    candidates: &mut Vec<LooseCandidate>,
    r: &mut Run,
) {
    match crate::pak::entry_index(pak) {
        Ok(entries) => {
            for (inner, size) in entries {
                let inner = inner.replace('\\', "/");
                if inner.is_empty() || inner.ends_with('/') {
                    continue;
                }
                candidates.push((
                    mi,
                    top.to_owned(),
                    inner.clone(),
                    FileSrcKind::Pak(pak.to_path_buf(), inner),
                    size,
                ));
            }
        }
        Err(e) => r.warnings.push(format!(
            "'{}' ships {} but it cannot be read ({e}); its entries are skipped.",
            mod_label(m),
            pak.display()
        )),
    }
}

/// Loose files under one root as candidates. With
/// `expand_paks`, `.pak` files contribute their entries
/// (mod merge); without, paks are skipped whole (pak
/// merge: each pak is its own source). The root top
/// (`top == ""`) takes top-level files only, bookkeeping
/// excluded, root paks counting as Data when expanded.
fn collect_root_candidates(
    mi: usize,
    m: &ModData,
    root: &std::path::Path,
    top: &str,
    expand_paks: bool,
    candidates: &mut Vec<LooseCandidate>,
    r: &mut Run,
) {
    let mut list = Vec::new();
    crate::pak::collect_files(root, &mut list);
    list.sort();
    for f in list {
        let Ok(rel) = f.strip_prefix(root) else {
            continue;
        };
        let rel_s = crate::util::slash_path(rel);
        let low = rel_s.to_ascii_lowercase();
        if top.is_empty()
            && (rel_s.contains('/')
                || matches!(
                    low.as_str(),
                    "mod.manifest" | "mod.cfg" | "merge-provenance.txt"
                ))
        {
            continue;
        }
        // Staging is Data/_stage only; a shipped
        // Localization/_stage/… is content.
        if top == "Data" && is_stage_inner(&rel_s) {
            continue;
        }
        if crate::util::ends_with_ignore_case(&low, ".pak") {
            if expand_paks {
                let pak_top = if top.is_empty() { "Data" } else { top };
                collect_pak_candidates(mi, m, &f, pak_top, candidates, r);
            }
            continue;
        }
        let size = std::fs::metadata(&f).map_or(0, |md| md.len());
        candidates.push((mi, top.to_owned(), rel_s, FileSrcKind::Loose(f), size));
    }
}

/// Classify candidates into mergeable dest files, in first-seen
/// order: unsafe paths, staging, generated localization tables,
/// already-represented pak content and crash-causing `.tbl`
/// entries are dropped (warned where the user must know).
fn classify_loose_candidates(
    mods: &[&ModData],
    out_id: &str,
    r: &mut Run,
    candidates: Vec<LooseCandidate>,
) -> (Vec<String>, HashMap<String, Vec<FileSrc>>) {
    let mut file_order: Vec<String> = Vec::new();
    let mut files: HashMap<String, Vec<FileSrc>> = HashMap::new();
    // Patch .tbl renames onto the merged modid, for one
    // aggregated warning + provenance notes (old -> new).
    let mut tbl_renames: Vec<(String, String)> = Vec::new();
    let candidate_total = candidates.len();
    for (index, (mi, top, rel_s, kind, size)) in candidates.into_iter().enumerate() {
        if index % 512 == 0 && !r.checkpoint(MergePhase::ClassifyFiles, index, candidate_total) {
            break;
        }
        let m = mods[mi];
        let low = rel_s.to_ascii_lowercase();
        // Memory candidates are pak entries held in RAM:
        // represented checks apply exactly as for disk paks.
        let is_pak = matches!(kind, FileSrcKind::Pak(..) | FileSrcKind::Memory(..));
        // unsafe inner path (pak entry escaping the folder)
        if rel_s.starts_with('/') || rel_s.split('/').any(|c| c == ".." || c.contains(':')) {
            r.warnings.push(format!(
                "'{}' has unsafe path {top}/{rel_s}; skipped.",
                mod_label(m)
            ));
            continue;
        }
        if top == "Data" && is_stage_inner(&rel_s) {
            continue;
        }
        let file_name = low.rsplit('/').next().unwrap_or(&low);
        // Generated localization tables: merged text
        // regenerates them — but only when the text pool
        // actually loaded. A metadata-only mod represents
        // nothing (plan/build ensure full loads first; this
        // gate is the defense in depth).
        if !m.is_metadata()
            && top == "Localization"
            && (file_name.starts_with("text__") || file_name.contains("_xml__"))
            && crate::util::ends_with_ignore_case(&low, ".xml")
        {
            continue;
        }
        if !m.is_metadata()
            && top == "Data"
            && low.starts_with("libs/ui/textures")
            && crate::util::ends_with_ignore_case(&low, ".dds")
            && m.icons()
                .iter()
                .any(|i| i.path.inner().eq_ignore_ascii_case(&rel_s))
        {
            // Pool icon (pak or loose origin): merge_icons
            // ships it packed; a file candidate would
            // duplicate the same inner path.
            continue;
        }
        if is_pak && !m.is_metadata() {
            // Already represented in ModData: table/storm XML
            // parsed into items, localization text into text,
            // loaded icons into icons — merging those again as
            // loose files would duplicate them on export.
            let dest = if top.is_empty() {
                rel_s.clone()
            } else {
                format!("{top}/{rel_s}")
            };
            let represented = crate::inventory::is_pool_represented(&dest)
                || (top == "Data"
                    && low.starts_with("libs/ui/textures")
                    && crate::util::ends_with_ignore_case(&low, ".dds")
                    && m.icons()
                        .iter()
                        .any(|i| i.path.inner().eq_ignore_ascii_case(&rel_s)));
            if represented {
                continue;
            }
        }
        // Shared PTF classification (validate.rs): a 0-byte
        // vanilla-named .tbl crashes startup (1.5.6), so it
        // is never carried into the merged mod; binary .tbl
        // and whole-table XML overrides warn and carry.
        match crate::validate::classify_table_entry(&rel_s, size) {
            Some(crate::validate::FindingKind::EmptyVanillaTbl) => {
                r.warnings.push(format!(
                "'{}' has 0-byte {top}/{rel_s} (vanilla table name): it crashes game startup, so it is dropped from the merge.",
                mod_label(m)
            ));
                continue;
            }
            Some(crate::validate::FindingKind::BinaryTbl) => {
                r.warnings.push(format!(
                "'{}' has binary {top}/{rel_s}; it is preserved in the folder but export does not pack non-empty .tbl files.",
                mod_label(m)
            ));
            }
            Some(crate::validate::FindingKind::VanillaTableOverride) => {
                r.warnings.push(format!(
                "'{}' loose {top}/{rel_s} overrides a whole vanilla table (not a __patch); it is carried as-is.",
                mod_label(m)
            ));
            }
            _ => {}
        }
        // Patch .tbl shadows/binary patch tables rename
        // onto the merged modid: the game only loads
        // `<table>__<modid>.tbl`, so keeping a source
        // suffix (`perk__big_perks.tbl` in all_perks) is
        // inert. Renaming before grouping means shadows
        // from several sources meet at one dest and go
        // through the normal identical-dedupe / collision
        // handling. Vanilla-named .tbl never renames (the
        // 0-byte crash class dropped above; binary vanilla
        // tables carry verbatim).
        let renamed_tbl = if top == "Data" {
            crate::validate::patch_tbl_renamed(&rel_s, out_id)
        } else {
            None
        };
        let dest_rel = renamed_tbl.clone().unwrap_or_else(|| rel_s.clone());
        if let Some(new_rel) = &renamed_tbl {
            let pair = (format!("{top}/{rel_s}"), format!("{top}/{new_rel}"));
            if !tbl_renames.contains(&pair) {
                tbl_renames.push(pair);
            }
        }
        let dest = if top.is_empty() {
            PathBuf::from(&dest_rel)
        } else {
            PathBuf::from(&top).join(&dest_rel)
        };
        let key = dest.to_string_lossy().replace('\\', "/").to_lowercase();
        if !files.contains_key(&key) {
            file_order.push(key.clone());
        }
        let src = FileSrc {
            mod_index: mi,
            dest,
            size,
            kind,
        };
        // Same mod shipping two differently-suffixed patch
        // .tbl for one table: both rename to one dest and
        // grouping keeps the first — warn when they differ
        // instead of dropping one silently (identical
        // 0-byte shadows dedupe quietly, as before).
        if renamed_tbl.is_some()
            && let Some(existing) = files
                .get(&key)
                .and_then(|srcs| srcs.iter().find(|s| s.mod_index == mi))
            && (existing.size != src.size || existing.content_hash() != src.content_hash())
        {
            r.warnings.push(format!(
                "'{}' ships two patch .tbl files for {top}/{dest_rel} with different content; only the first is kept.",
                mod_label(m)
            ));
        }
        files.entry(key).or_default().push(src);
    }
    if !tbl_renames.is_empty() {
        let shown: Vec<String> = tbl_renames
            .iter()
            .take(4)
            .map(|(old, new)| format!("{old} -> {new}"))
            .collect();
        r.warnings.push(format!(
            "{} patch .tbl file(s) renamed to the merged modid suffix (the game only loads <table>__<modid>.tbl): {}{}",
            tbl_renames.len(),
            shown.join(", "),
            if tbl_renames.len() > shown.len() {
                ", …"
            } else {
                ""
            }
        ));
        for (old, new) in &tbl_renames {
            r.loose_notes
                .push(format!("patch .tbl renamed: {old} -> {new}"));
        }
    }
    (file_order, files)
}

/// Group dest files into merge units (split-DDS sets stay whole).
fn group_loose_units(
    file_order: &[String],
    files: &HashMap<String, Vec<FileSrc>>,
) -> (Vec<String>, HashMap<String, Vec<LooseVariant>>) {
    // Group dests into merge units: a split-DDS set
    // (tex.dds + .1/.a/.1a parts) is one unit, everything
    // else is a single-file unit. Collision, identical
    // dedupe and strategies all act on the whole unit, so
    // a texture is never half one mod's and half another's,
    // and keep-all renames every part together.
    let mut unit_order: Vec<String> = Vec::new();
    // unit key -> per-mod variants
    let mut units: HashMap<String, Vec<LooseVariant>> = HashMap::new();
    for key in file_order {
        let Some(srcs) = files.get(key) else { continue };
        for src in srcs {
            let (unit_key, suffix) = match dds_part_suffix(&src.dest) {
                Some(suffix) => (
                    dds_base(&src.dest)
                        .to_string_lossy()
                        .replace('\\', "/")
                        .to_lowercase(),
                    suffix,
                ),
                None => (key.clone(), String::new()),
            };
            if !units.contains_key(&unit_key) {
                unit_order.push(unit_key.clone());
            }
            let variants = units.entry(unit_key).or_default();
            match variants.iter_mut().find(|(m, _)| *m == src.mod_index) {
                Some((_, parts)) => {
                    // same mod, same part twice (loose + pak):
                    // keep the first, they target one dest
                    if !parts.iter().any(|(suf, _)| *suf == suffix) {
                        parts.push((suffix, src.clone()));
                    }
                }
                None => variants.push((src.mod_index, vec![(suffix, src.clone())])),
            }
        }
    }
    (unit_order, units)
}

/// Group a unit's per-mod variants by identical content.
fn group_identical_variants(variants: &[LooseVariant]) -> VariantGroups<'_> {
    // group identical variants: same part set, same sizes,
    // same streamed hashes — size checked before hashing,
    // contents never held in RAM (sum-by text excepted)
    let mut groups: VariantGroups<'_> = Vec::new();
    if variants.len() == 1 {
        groups.push((Vec::new(), vec![&variants[0]]));
    } else {
        for v in variants {
            // cheap pre-check: differing part/size layout
            // cannot be identical, skip hashing those
            let layout: Vec<(String, u64)> = {
                let mut l: Vec<_> =
                    v.1.iter()
                        .map(|(suf, src)| (suf.clone(), src.size))
                        .collect();
                l.sort();
                l
            };
            let found = groups.iter_mut().find(|g| {
                // An unreadable variant (None hash) is
                // identical to nothing, not even another
                // unreadable one.
                g.0.iter().all(|part| part.2.is_some())
                    && g.0.len() == layout.len()
                    && g.0
                        .iter()
                        .zip(&layout)
                        .all(|(a, b)| a.0 == b.0 && a.1 == b.1)
                    && g.0 == variant_signature(&v.1)
            });
            match found {
                Some(g) => g.1.push(v),
                None => groups.push((variant_signature(&v.1), vec![v])),
            }
        }
    }
    groups
}

/// Sorted (suffix, size, streamed hash) signature of one variant.
fn variant_signature(parts: &[(String, FileSrc)]) -> VariantSig {
    let mut sig: VariantSig = parts
        .iter()
        .map(|(suf, src)| (suf.clone(), src.size, src.content_hash()))
        .collect();
    sig.sort();
    sig
}

/// Where a loose copy came from, for the provenance dump:
/// `#<n> <modid>: Mods/<folder>/…` (relative to the game
/// folder, so no local paths leak), pak entries as
/// `<pak path>:<inner path>`.
fn source_desc(mods: &[&ModData], game_dir: &str, src: &FileSrc) -> String {
    // Relative to the game folder for installed sources
    // (Mods/<folder>/…); a folder source outside the game
    // is shown from its source root's name down
    // (<root>/<folder>/…), never as an absolute local path.
    let rel = |p: &std::path::Path| {
        if let Ok(rel) = p.strip_prefix(game_dir) {
            return crate::util::slash_path(rel);
        }
        if let Some(root) = mods
            .get(src.mod_index)
            .and_then(|m| m.source_folder.as_deref())
            .and_then(|folder| folder.parent())
            && let Ok(rel) = p.strip_prefix(root)
        {
            let root_name = root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            return format!("{root_name}/{}", crate::util::slash_path(rel));
        }
        crate::util::slash_path(p.file_name().map(std::path::Path::new).unwrap_or(p))
    };
    match &src.kind {
        FileSrcKind::Loose(p) => format!(
            "{}: {} ({} bytes)",
            mod_ref(mods, src.mod_index),
            rel(p),
            src.size
        ),
        FileSrcKind::Pak(p, inner) => format!(
            "{}: {}:{inner} ({} bytes)",
            mod_ref(mods, src.mod_index),
            rel(p),
            src.size
        ),
        FileSrcKind::Memory(_, origin) => format!(
            "{}: in-memory {origin} ({} bytes)",
            mod_ref(mods, src.mod_index),
            src.size
        ),
    }
}

/// Emit one variant's parts as copies (renamed under
/// `rename_base` for keep-all, part suffixes following the base),
/// recording each copy's source for the provenance dump.
fn emit_parts(
    mods: &[&ModData],
    game_dir: &str,
    r: &mut Run,
    copies: &mut Vec<LooseCopy>,
    parts: &[(String, FileSrc)],
    rename_base: Option<&PathBuf>,
) {
    for (suffix, src) in parts {
        let dest = match rename_base {
            Some(base) => {
                let mut text = base.to_string_lossy().into_owned();
                text.push_str(suffix);
                PathBuf::from(text)
            }
            None => src.dest.clone(),
        };
        let packed = packed_dest(&dest);
        if packed {
            let pak_rel = merged_pak_rel(&r.out_id);
            let inner = crate::util::slash_path(&dest)
                .strip_prefix("Data/")
                .map_or_else(
                    || crate::util::slash_path(&dest),
                    crate::paths::canonical_inner_path,
                );
            r.packed_copies.push(format!(
                "{}:{} <- {}",
                crate::util::slash_path(&pak_rel),
                inner,
                source_desc(mods, game_dir, src)
            ));
            count_emitted(&mut r.stats, &dest, true);
            credit_packed(r, src.mod_index, 1);
            let mut copy = src.to_copy(PathBuf::from("Data").join(inner));
            copy.pack_into = Some(pak_rel);
            copies.push(copy);
        } else {
            r.loose_copies.push(format!(
                "{} <- {}",
                crate::util::slash_path(&dest),
                source_desc(mods, game_dir, src)
            ));
            count_emitted(&mut r.stats, &dest, false);
            credit(r, src.mod_index, 1);
            copies.push(src.to_copy(dest));
        }
    }
}

/// Emit a generated loose file (smart/detailed merge, sum-by,
/// manual text), recording its origin for the provenance dump.
fn emit_generated(
    r: &mut Run,
    copies: &mut Vec<LooseCopy>,
    dest: &std::path::Path,
    content: Vec<u8>,
    origin: &str,
    contributors: &[usize],
) {
    let packed = packed_dest(dest);
    for &mi in contributors {
        if packed {
            credit_packed(r, mi, 1);
        } else {
            credit(r, mi, 1);
        }
    }
    if packed {
        let pak_rel = merged_pak_rel(&r.out_id);
        let inner = crate::util::slash_path(dest)
            .strip_prefix("Data/")
            .map_or_else(
                || crate::util::slash_path(dest),
                crate::paths::canonical_inner_path,
            );
        r.packed_copies.push(format!(
            "{}:{} <- generated: {origin} ({} bytes)",
            crate::util::slash_path(&pak_rel),
            inner,
            content.len()
        ));
        count_emitted(&mut r.stats, dest, true);
        let mut copy = LooseCopy::generated(PathBuf::from("Data").join(inner), content);
        copy.pack_into = Some(pak_rel);
        copies.push(copy);
    } else {
        r.loose_copies.push(format!(
            "{} <- generated: {origin} ({} bytes)",
            crate::util::slash_path(dest),
            content.len()
        ));
        count_emitted(&mut r.stats, dest, false);
        copies.push(LooseCopy::generated(dest.to_path_buf(), content));
    }
}

/// Candidate list of a colliding loose unit for the
/// provenance dump: every mod shipping each distinct
/// variant (identical variants grouped), with its size.
fn file_candidates(mods: &[&ModData], groups: &VariantGroups<'_>) -> String {
    groups
        .iter()
        .map(|g| {
            let who: Vec<String> = g.1.iter().map(|(m, _)| mod_ref(mods, *m)).collect();
            format!("{} = {}", who.join(", "), variant_label(&g.1[0].1))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Every mod shipping a colliding loose unit, identical
/// variants included, for generated-file origins.
fn group_mods(mods: &[&ModData], groups: &VariantGroups<'_>) -> String {
    groups
        .iter()
        .flat_map(|g| g.1.iter().map(|(m, _)| mod_ref(mods, *m)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every mod shipping a colliding unit (identical
/// variants included), as selection indices.
fn group_mod_indices(groups: &VariantGroups<'_>) -> Vec<usize> {
    groups
        .iter()
        .flat_map(|g| g.1.iter().map(|(m, _)| *m))
        .collect()
}

/// Candidate label for a loose-file variant ("3 parts · N bytes").
fn variant_label(parts: &[(String, FileSrc)]) -> String {
    let bytes: u64 = parts.iter().map(|(_, s)| s.size).sum();
    if parts.len() > 1 {
        format!("{} parts · {bytes} bytes", parts.len())
    } else {
        format!("{bytes} bytes")
    }
}

/// Wrap a sibling-row XML fragment into a loadable
/// table document: rows grouped under their table parent
/// (registered parent name, else `<tag>s` — the game's
/// convention, e.g. perk_companion -> perk_companions)
/// inside `<database>`. `None` when the text is not a
/// fragment of elements.
fn wrap_xml_fragment(text: &str) -> Option<String> {
    let rows = crate::xml::parse_fragment(text).ok()?;
    let mut database = crate::xml::XmlNode::new("database");
    for row in rows {
        let parent = crate::model::ItemEntry::by_xml_obj_name(&row.tag)
            .map_or_else(|| format!("{}s", row.tag), |e| e.parent_name.to_owned());
        if let Some(group) = database.children.iter_mut().find(|g| g.tag == parent) {
            group.children.push(row);
        } else {
            let mut group = crate::xml::XmlNode::new(parent);
            group.children.push(row);
            database.children.push(group);
        }
    }
    let mut out = database.render(0);
    out.push('\n');
    Some(out)
}

/// One loose-file merge unit ready to resolve: its per-mod
/// variants grouped by identical content, plus the dest naming
/// every strategy shares.
struct LooseUnit<'a> {
    key: &'a str,
    variants: &'a [LooseVariant],
    groups: VariantGroups<'a>,
    base_dest: PathBuf,
    dest_s: String,
    is_dds_set: bool,
    /// A DDS texture (single file or split set). Textures
    /// are not loose files: a collision is always the
    /// user's pick, never the global loose strategy.
    is_texture: bool,
}

impl LooseUnit<'_> {
    /// Parts of the first (merge-order) distinct variant.
    fn first_parts(&self) -> &[(String, FileSrc)] {
        &self.groups[0].1[0].1
    }
    /// Provenance/conflict context naming what collided.
    const fn label(&self) -> &'static str {
        if self.is_dds_set {
            "split-DDS texture (whole set)"
        } else if self.is_texture {
            "texture"
        } else {
            "loose file"
        }
    }
}

/// Cross-unit state for resolving loose-file units: the reserved
/// dest names keep-all must not reuse, the vanilla `.adb` cache
/// (game paks are not rescanned for every unit) and the strategy
/// collision counters the summary warnings report.
/// Vanilla (base-game) bytes for a merged destination:
/// loose under `<game>/Data/` first, then game paks
/// (Tables/anim-named first). `None` = no vanilla copy.
fn vanilla_file_bytes(game_dir: &str, dest_s: &str) -> Option<Vec<u8>> {
    if game_dir.trim().is_empty() {
        return None;
    }
    let inner = dest_s
        .strip_prefix("Data/")
        .or_else(|| dest_s.strip_prefix("data/"))?;
    let data = crate::paths::data_dir(game_dir);
    if let Ok(bytes) = std::fs::read(data.join(inner)) {
        return Some(bytes);
    }
    let mut paks: Vec<PathBuf> = std::fs::read_dir(&data)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")))
        .collect();
    paks.sort_by_key(|p| {
        let name = p
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().to_ascii_lowercase());
        (
            !(name.contains("table") || name.contains("anim") || name.contains("script")),
            name,
        )
    });
    for pak in paks {
        if let Ok(Some(bytes)) = crate::pak::read_entry(&pak, inner) {
            return Some(bytes);
        }
    }
    None
}

struct LooseMerge<'a, S: std::hash::BuildHasher, E: std::hash::BuildHasher> {
    mods: &'a [&'a ModData],
    game_dir: &'a str,
    choices: &'a HashMap<ConflictKey, Choice, S>,
    /// Bundle-defaulted file keys whose third-mod
    /// eligibility only the real variants here can verify
    /// (split-DDS sets, referenced files).
    bundle_conditional: &'a HashSet<ConflictKey>,
    /// Keys the user picked explicitly (bundle defaults
    /// are in `choices` too, but are not explicit).
    explicit: &'a HashMap<ConflictKey, Choice, E>,
    loose: LooseStrategy,
    reserved: HashSet<&'a str>,
    /// Keep-all dests already emitted (owned: they are
    /// not in `file_order`, so nothing borrows them).
    renamed: HashSet<String>,
    vanilla_cache: HashMap<String, Option<AnimDb>>,
    n_whatever: usize,
    n_keep_all: usize,
    n_sum_by: usize,
}

impl<S: std::hash::BuildHasher, E: std::hash::BuildHasher> LooseMerge<'_, S, E> {
    /// Resolve every unit in first-seen order, then report the
    /// strategy collision totals.
    fn resolve_units(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit_order: &[String],
        units: &HashMap<String, Vec<LooseVariant>>,
    ) {
        for (index, unit_key) in unit_order.iter().enumerate() {
            // Per unit, not chunked: one unit can be a
            // detailed .adb/XML/Lua merge, so this is the
            // cancel latency that matters.
            if !r.checkpoint(MergePhase::ResolveFiles, index, unit_order.len()) {
                break;
            }
            let Some(variants) = units.get(unit_key) else {
                continue;
            };
            self.resolve_unit(r, copies, unit_key, variants);
        }
        self.warn_strategy_totals(r);
    }

    /// Resolve one unit: identical variants emit once, an explicit
    /// whole-file pick wins, then the smart `.adb` merge (manual
    /// strategy), then the loose-file strategy.
    fn resolve_unit(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit_key: &str,
        variants: &[LooseVariant],
    ) {
        let groups = group_identical_variants(variants);
        let first_variant = &groups[0].1[0].1;
        let base_dest = dds_base(&first_variant[0].1.dest);
        let dest_s = crate::util::slash_path(&base_dest);
        let is_dds_set = first_variant.len() > 1
            || variants.iter().any(|(_, parts)| parts.len() > 1)
            || dds_part_suffix(&first_variant[0].1.dest).is_some_and(|suf| !suf.is_empty());
        let is_texture = crate::util::ends_with_ignore_case(&dest_s, ".dds");
        let unit = LooseUnit {
            key: unit_key,
            variants,
            groups,
            base_dest,
            dest_s,
            is_dds_set,
            is_texture,
        };
        if unit.groups.len() == 1 {
            self.emit_identical_unit(r, copies, &unit);
            return;
        }
        // Patch .tbl dests carry the output modid, which
        // plan (placeholder id) and build (real id) spell
        // differently; normalize the suffix in the key so
        // a choice made on the plan still resolves at build.
        let ckey = ConflictKey::File(
            unit.key
                .strip_prefix("data/")
                .and_then(|inner| crate::validate::patch_tbl_renamed(inner, "*"))
                .map(|renamed| format!("data/{renamed}"))
                .unwrap_or_else(|| unit.key.to_owned()),
        );
        // A bundle-defaulted file (split-DDS set or
        // referenced script) follows the bundle only when
        // the base ships a variant and at most one
        // non-base mod ships a differing one. A third mod
        // also changing it makes it a separate conflict:
        // the default is blocked and the unit stays manual
        // whatever the loose strategy says. An explicit
        // pick is never blocked.
        let bundle_blocked = self.bundle_conditional.contains(&ckey)
            && !self.explicit.contains_key(&ckey)
            && match self.choices.get(&ckey) {
                Some(Choice::Mod(base)) => {
                    let base_group = unit
                        .groups
                        .iter()
                        .position(|(_, variants)| variants.iter().any(|(m, _)| m == base));
                    match base_group {
                        None => true,
                        Some(base_group) => {
                            unit.groups
                                .iter()
                                .enumerate()
                                .filter(|(gi, _)| *gi != base_group)
                                .flat_map(|(_, (_, variants))| variants.iter().map(|(m, _)| *m))
                                .filter(|m| m != base)
                                .collect::<HashSet<_>>()
                                .len()
                                > 1
                        }
                    }
                }
                _ => false,
            };
        // Textures are not loose files: the global loose
        // strategy (whatever/keep-all/sum-by) never resolves
        // a DDS collision silently — the user decides which
        // texture is superior. An explicit per-file strategy
        // pick on the conflict card still applies.
        let strategy = match self.choices.get(&ckey) {
            Some(Choice::Loose(s)) if !bundle_blocked => *s,
            _ if unit.is_texture || bundle_blocked => LooseStrategy::Manual,
            _ => self.loose,
        };
        if !bundle_blocked
            && let Some(Choice::Mod(want)) = self.choices.get(&ckey)
            && let Some((_, parts)) = unit.variants.iter().find(|(m, _)| m == want)
        {
            r.resolved.push(format!(
                "[File] {} ({}): {} -> took {}{}",
                unit.dest_s,
                unit.label(),
                file_candidates(self.mods, &unit.groups),
                mod_ref(self.mods, *want),
                if self.bundle_conditional.contains(&ckey) && !self.explicit.contains_key(&ckey) {
                    " (bundle pick)"
                } else {
                    ""
                }
            ));
            emit_parts(self.mods, self.game_dir, r, copies, parts, None);
            return;
        }
        // Manual merged-result text (the merge editor):
        // exactly what the user wrote, validated loudly.
        // A sibling-row XML fragment (mod a's row + mod b's
        // row, no root) wraps into its table document so
        // the shipped file loads; anything else broken
        // ships verbatim with the parse error named.
        if let Some(Choice::Custom(text)) = self.choices.get(&ckey) {
            let dest_s = &unit.dest_s;
            let mut shipped = text.clone();
            if crate::util::ends_with_ignore_case(dest_s, ".xml")
                && crate::xml::parse(text.as_bytes()).is_none()
            {
                if let Some(wrapped) = wrap_xml_fragment(text) {
                    r.loose_notes.push(format!(
                        "manual merged text for {dest_s} was a row fragment; wrapped into <database> table form"
                    ));
                    shipped = wrapped;
                } else {
                    let problem = crate::xml::parse_fragment(text)
                        .err()
                        .map_or_else(|| "unparseable".to_owned(), |e| e.to_string());
                    r.warnings.push(format!(
                        "Manual merged text for {dest_s} does not parse as XML or a row fragment ({problem}); it ships exactly as written."
                    ));
                }
            }
            if crate::util::ends_with_ignore_case(dest_s, ".lua") {
                for problem in crate::lua::syntax_problems(text) {
                    r.warnings.push(format!(
                        "Manual merged text for {dest_s}: Lua {problem}; it ships exactly as written."
                    ));
                }
            }
            r.loose_notes.push(format!("manual merged text: {dest_s}"));
            r.resolved.push(format!(
                "[File] {dest_s} ({}): {} -> manual merged text ({} bytes, {} lines)",
                unit.label(),
                file_candidates(self.mods, &unit.groups),
                text.len(),
                text.lines().count()
            ));
            emit_generated(
                r,
                copies,
                &unit.base_dest,
                shipped.into_bytes(),
                "manual merged text",
                &group_mod_indices(&unit.groups),
            );
            return;
        }
        if self.try_smart_adb_merge(r, copies, &unit, strategy) {
            return;
        }
        if self.try_detail_merge(r, copies, &unit, strategy) {
            return;
        }
        self.apply_strategy(r, copies, &unit, ckey, strategy);
    }

    /// A unit every mod ships identically (or only one mod ships):
    /// emit it once, noting a lone `.adb` that equals vanilla.
    fn emit_identical_unit(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit: &LooseUnit<'_>,
    ) {
        let dest_s = &unit.dest_s;
        if unit.variants.len() > 1 {
            r.stats.identical += 1;
            let who: Vec<String> = unit
                .variants
                .iter()
                .map(|(m, _)| mod_ref(self.mods, *m))
                .collect();
            r.identical_loose.push(format!(
                "{dest_s}: identical in {}; {} once (from {})",
                who.join(", "),
                if packed_dest(&unit.base_dest) {
                    "packed"
                } else {
                    "copied"
                },
                mod_ref(self.mods, unit.variants[0].0)
            ));
        }
        // A lone/identical .adb that equals vanilla
        // changes nothing in game: say so instead of
        // silently carrying it as a "change".
        if crate::util::ends_with_ignore_case(dest_s, ".adb")
            && unit.first_parts().len() == 1
            && let Some(db) = unit.first_parts()[0]
                .1
                .read()
                .as_deref()
                .and_then(AnimDb::parse)
        {
            let vanilla = self
                .vanilla_cache
                .entry(unit.key.to_owned())
                .or_insert_with(|| vanilla_adb(self.game_dir, dest_s));
            if vanilla.as_ref() == Some(&db) {
                r.warnings.push(format!(
                "Merged {dest_s} ends up identical to the base-game version, so it changes nothing in game."
            ));
                r.adb_diffs.push(AdbFileDiff {
                    dest: dest_s.clone(),
                    vanilla_found: true,
                    entries: Vec::new(),
                    deletions: Vec::new(),
                    agreed: db.fragment_count(),
                    identical_to_vanilla: true,
                    preview: None,
                    carried_comments: 0,
                });
            }
        }
        // Identical dedupe: every shipping mod contributed
        // this unit, not just the one copied from.
        for (mi, parts) in &unit.variants[1..] {
            if packed_dest(&unit.base_dest) {
                credit_packed(r, *mi, parts.len());
            } else {
                credit(r, *mi, parts.len());
            }
        }
        emit_parts(
            self.mods,
            self.game_dir,
            r,
            copies,
            unit.first_parts(),
            None,
        );
    }

    /// Smart .adb merge: same database from several
    /// mods merges keyed by group/fragment/blend
    /// instead of one whole-file pick (manual strategy
    /// only; whatever/keep-all/sum-by and an explicit
    /// whole-file pick above still win). Unparseable
    /// input falls back to the file conflict below.
    /// Returns true when the unit merged smartly; false when the
    /// smart merge does not apply or an input is unparseable
    /// (warned), leaving the strategy below to resolve it.
    fn try_smart_adb_merge(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit: &LooseUnit<'_>,
        strategy: LooseStrategy,
    ) -> bool {
        let dest_s = &unit.dest_s;
        if strategy != LooseStrategy::Manual
            || !crate::util::ends_with_ignore_case(dest_s, ".adb")
            || !unit.groups.iter().all(|g| g.1[0].1.len() == 1)
        {
            return false;
        }
        let parsed: Option<Vec<(usize, AnimDb)>> = unit
            .groups
            .iter()
            .map(|g| {
                let (mi, parts) = g.1[0];
                parts[0]
                    .1
                    .read()
                    .as_deref()
                    .and_then(AnimDb::parse)
                    .map(|db| (*mi, db))
            })
            .collect();
        // Manual-editor seeds for .adb too.
        let texts: Vec<(usize, String)> = unit
            .groups
            .iter()
            .filter_map(|g| {
                let (mi, parts) = g.1[0];
                parts[0]
                    .1
                    .read()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .map(|text| (*mi, text))
            })
            .collect();
        if texts.len() == unit.groups.len() {
            r.file_texts.push(FileText {
                key: unit.key.to_owned(),
                dest: dest_s.clone(),
                variants: texts,
            });
        }
        let Some(dbs) = parsed else {
            r.warnings.push(format!(
            "{dest_s} could not be parsed as an animation database by every mod, so it merges as a whole file instead of fragment by fragment."
        ));
            return false;
        };
        let picked = self.choices
        .keys()
        .filter(|key| {
            matches!(key, ConflictKey::Adb(k) if k.starts_with(&format!("{}|", unit.key)))
        })
        .count();
        let vanilla = self
            .vanilla_cache
            .entry(unit.key.to_owned())
            .or_insert_with(|| vanilla_adb(self.game_dir, dest_s));
        let (merged, n_groups, n_fragments, n_blends, diff) = merge_adb(
            unit.key,
            dest_s,
            &dbs,
            vanilla.as_ref(),
            self.choices,
            &mut r.conflicts,
        );
        let (auto, conflicted) = (diff.auto_count(), diff.conflict_count());
        if diff.identical_to_vanilla {
            r.warnings.push(format!(
            "Merged {dest_s} ends up identical to the base-game version, so it changes nothing in game."
        ));
        }
        // Deletions/absences: count only in
        // provenance. Real deletions show as
        // red tokens in the merge view; listing
        // every absence (older-base mods lack
        // ~1k entries) buried the useful lines.
        let n_deletions = diff.deletions.len();
        let carried_comments = diff.carried_comments;
        r.adb_diffs.push(diff);
        r.loose_notes.push(format!(
        "adb smart merge: {dest_s} <- {} ({n_groups} groups, {n_fragments} fragments, {n_blends} blends, {auto} auto-merged vs vanilla, {conflicted} conflict(s), {picked} picked, {n_deletions} deletion(s)/absence(s){})",
        dbs.iter()
            .map(|(mi, _)| self.mods[*mi].id.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        if merged.preserves_trivia() {
            ", comments/layout preserved from the base source"
        } else {
            ", canonical layout (no trivia-carrying source)"
        },
    ));
        if carried_comments > 0 {
            r.loose_notes.push(format!(
                "merge comment attachment: {dest_s}: {carried_comments} comment(s) carried with fragments inserted from non-base sources"
            ));
        }
        let contributors: Vec<usize> = dbs.iter().map(|(mi, _)| *mi).collect();
        emit_generated(
            r,
            copies,
            &unit.base_dest,
            merged.serialize_bytes(),
            &format!(
                "smart .adb merge of {}",
                group_mods(self.mods, &unit.groups)
            ),
            &contributors,
        );
        true
    }

    /// Detailed XML/Lua merge (manual strategy only, like
    /// `.adb`): per-element/hunk three-way against vanilla.
    /// Unparseable input falls back to the file conflict
    /// below with a warning. Also records text variants for
    /// the manual editor seed either way.
    fn try_detail_merge(
        &self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit: &LooseUnit<'_>,
        strategy: LooseStrategy,
    ) -> bool {
        let dest_s = &unit.dest_s;
        let is_xml = crate::util::ends_with_ignore_case(dest_s, ".xml");
        let is_lua = crate::util::ends_with_ignore_case(dest_s, ".lua");
        if strategy != LooseStrategy::Manual
            || !(is_xml || is_lua)
            || !unit.groups.iter().all(|g| g.1[0].1.len() == 1)
        {
            return false;
        }
        let variants: Option<Vec<(usize, Vec<u8>)>> = unit
            .groups
            .iter()
            .map(|g| {
                let (mi, parts) = g.1[0];
                parts[0].1.read().map(|bytes| (*mi, bytes))
            })
            .collect();
        let Some(variants) = variants else {
            return false;
        };
        // Manual-editor seeds: every distinct text variant.
        let texts: Vec<(usize, String)> = variants
            .iter()
            .filter_map(|(mi, bytes)| {
                std::str::from_utf8(bytes)
                    .ok()
                    .map(|text| (*mi, text.to_owned()))
            })
            .collect();
        if texts.len() == variants.len() {
            r.file_texts.push(FileText {
                key: unit.key.to_owned(),
                dest: dest_s.clone(),
                variants: texts,
            });
        }
        let vanilla = vanilla_file_bytes(self.game_dir, dest_s);
        let merged = if is_xml {
            merge_xml(
                unit.key,
                dest_s,
                &variants,
                vanilla.as_deref(),
                self.choices,
                &mut r.conflicts,
            )
        } else {
            merge_lua(
                unit.key,
                dest_s,
                &variants,
                vanilla.as_deref(),
                self.choices,
                &mut r.conflicts,
            )
        };
        let Some(merged) = merged else {
            r.warnings.push(format!(
                "{dest_s} could not be merged in detail ({}), so it merges as a whole file instead.",
                if is_xml {
                    "unparseable XML or differing root element"
                } else {
                    "no vanilla copy to diff against, or too large"
                }
            ));
            return false;
        };
        let (auto, conflicted) = (merged.diff.auto_count(), merged.diff.conflict_count());
        if merged.diff.identical_to_vanilla {
            r.warnings.push(format!(
                "Merged {dest_s} ends up identical to the base-game version, so it changes nothing in game."
            ));
        }
        if merged.diff.carried_comments > 0 {
            r.loose_notes.push(format!(
                "merge comment attachment: {dest_s}: {} comment(s) carried with fragments inserted from non-base sources",
                merged.diff.carried_comments
            ));
        }
        r.loose_notes.push(format!(
            "{} detailed merge: {dest_s} <- {} ({auto} auto-merged vs vanilla, {conflicted} conflict(s))",
            if is_xml { "xml" } else { "lua" },
            variants
                .iter()
                .map(|(mi, _)| self.mods[*mi].id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ));
        if is_xml {
            r.xml_diffs.push(merged.diff);
        } else {
            r.lua_diffs.push(merged.diff);
        }
        let contributors: Vec<usize> = variants.iter().map(|(mi, _)| *mi).collect();
        emit_generated(
            r,
            copies,
            &unit.base_dest,
            merged.merged,
            &format!(
                "detailed {} merge of {}",
                if is_xml { "XML" } else { "Lua" },
                group_mods(self.mods, &unit.groups)
            ),
            &contributors,
        );
        true
    }

    /// Resolve a colliding unit by its loose-file strategy:
    /// manual conflict, whatever (last wins), keep-all renames,
    /// or sum-by text combination (falling back to keep-all).
    fn apply_strategy(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit: &LooseUnit<'_>,
        ckey: ConflictKey,
        strategy: LooseStrategy,
    ) {
        let dest_s = &unit.dest_s;
        let groups = &unit.groups;
        let is_dds_set = unit.is_dds_set;
        // A per-file strategy pick resolved a shown conflict;
        // the global strategy's collisions are in the loose
        // notes instead (no conflict was ever presented).
        if strategy != LooseStrategy::Manual
            && matches!(self.choices.get(&ckey), Some(Choice::Loose(s)) if *s == strategy)
        {
            r.resolved.push(format!(
                "[File] {dest_s} ({}): {} -> per-file strategy: {}",
                unit.label(),
                file_candidates(self.mods, groups),
                strategy.name()
            ));
        }
        match strategy {
            LooseStrategy::Manual => {
                r.conflicts.push(Conflict {
                    key: ckey,
                    title: dest_s.clone(),
                    context: unit.label().into(),
                    candidates: groups
                        .iter()
                        .map(|g| Candidate {
                            mod_index: g.1[0].0,
                            value: variant_label(&g.1[0].1),
                        })
                        .collect(),
                    editable: false,
                    variants: Vec::new(),
                });
                emit_parts(
                    self.mods,
                    self.game_dir,
                    r,
                    copies,
                    unit.first_parts(),
                    None,
                );
            }
            LooseStrategy::Whatever => {
                let winner = &groups.last().expect("groups non-empty").1[0];
                self.n_whatever += 1;
                let overwritten: Vec<String> = groups[..groups.len() - 1]
                    .iter()
                    .flat_map(|g| g.1.iter().map(|(m, _)| mod_ref(self.mods, *m)))
                    .collect();
                r.loose_notes.push(format!(
                    "whatever: {dest_s} <- {} (last in merge order; {} version(s) overwritten: {})",
                    self.mods[winner.0].id,
                    groups.len() - 1,
                    overwritten.join(", ")
                ));
                emit_parts(self.mods, self.game_dir, r, copies, &winner.1, None);
            }
            LooseStrategy::KeepAll | LooseStrategy::SumBy => {
                if strategy != LooseStrategy::SumBy || !self.try_sum_by(r, copies, unit) {
                    if strategy == LooseStrategy::SumBy {
                        r.warnings.push(format!(
        "{dest_s} is binary or unreadable{}, so sum-by fell back to keep-all renaming for it.",
        if is_dds_set { " (split-DDS set)" } else { "" }
    ));
                    }
                    self.emit_keep_all(r, copies, unit);
                }
            }
        }
    }

    /// Sum-by: combine a single text file's variants into one
    /// sectioned file. False (no side effects) when the unit is
    /// not a single readable text file in every variant.
    fn try_sum_by(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit: &LooseUnit<'_>,
    ) -> bool {
        let dest_s = &unit.dest_s;
        // sum-by: single text file only; a DDS set or
        // binary falls back to keep-all for the unit
        let single_text: Option<Vec<(String, String, Vec<u8>)>> =
            if unit.groups.iter().all(|g| g.1[0].1.len() == 1) {
                let parts: Option<Vec<_>> = unit
                    .groups
                    .iter()
                    .map(|g| {
                        let (mi, parts) = g.1[0];
                        parts[0].1.read().map(|content| {
                            (
                                self.mods[*mi].id.clone(),
                                mod_label(self.mods[*mi]),
                                content,
                            )
                        })
                    })
                    .collect();
                parts.filter(|parts| parts.iter().all(|p| is_text(&p.2)))
            } else {
                None
            };
        if let Some(parts) = single_text {
            self.n_sum_by += 1;
            r.loose_notes.push(format!(
                "sum-by: {dest_s} <- combined {}",
                parts
                    .iter()
                    .map(|p| p.0.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            emit_generated(
                r,
                copies,
                &unit.base_dest,
                sum_by_content(&unit.base_dest, &parts),
                &format!(
                    "sum-by combination of {}",
                    group_mods(self.mods, &unit.groups)
                ),
                &group_mod_indices(&unit.groups),
            );
            true
        } else {
            false
        }
    }

    /// Keep-all: emit every distinct variant renamed
    /// `name__<modid>.ext` (split-DDS parts follow their base).
    fn emit_keep_all(&mut self, r: &mut Run, copies: &mut Vec<LooseCopy>, unit: &LooseUnit<'_>) {
        let dest_s = &unit.dest_s;
        self.n_keep_all += 1;
        for g in &unit.groups {
            let (mi, parts) = g.1[0];
            // rename the base, parts follow with
            // their suffixes: tex__a.dds, tex__a.dds.1
            let base = unique_keep_all_base(
                &unit.base_dest,
                &self.mods[*mi].id,
                parts,
                &self.reserved,
                &self.renamed,
            );
            for (suffix, _) in parts {
                self.renamed
                    .insert(format!("{}{}", crate::util::slash_path(&base), suffix).to_lowercase());
            }
            r.loose_notes.push(format!(
                "keep-all: {dest_s} ({}{}) -> {}{}",
                self.mods[*mi].id,
                if g.1.len() > 1 {
                    format!(
                        "; identical: {}",
                        g.1[1..]
                            .iter()
                            .map(|(m, _)| mod_ref(self.mods, *m))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                } else {
                    String::new()
                },
                crate::util::slash_path(&base),
                if parts.len() > 1 {
                    format!(" (+{} parts)", parts.len() - 1)
                } else {
                    String::new()
                }
            ));
            for (other, other_parts) in &g.1[1..] {
                if packed_dest(&unit.base_dest) {
                    credit_packed(r, *other, other_parts.len());
                } else {
                    credit(r, *other, other_parts.len());
                }
            }
            emit_parts(self.mods, self.game_dir, r, copies, parts, Some(&base));
        }
    }

    /// Summary warnings for strategy-resolved collisions.
    fn warn_strategy_totals(&self, r: &mut Run) {
        if self.n_whatever > 0 {
            r.warnings.push(format!(
        "Loose files (whatever): {} collision(s) resolved last-in-merge-order wins; overwritten versions are not in the merged mod.",
                self.n_whatever
    ));
        }
        if self.n_keep_all > 0 {
            r.warnings.push(format!(
        "Loose files (keep-all): {} collision(s) renamed name__<modid>.ext; renamed game files will not load under the original path.",
                self.n_keep_all
    ));
        }
        if self.n_sum_by > 0 {
            r.warnings.push(format!(
        "Loose files (sum-by): {} text collision(s) combined into one file each; the game will not parse the combined form.",
                self.n_sum_by
    ));
        }
    }
}

/// Keep-all dest for one variant: `name__<modid>.ext`, numbered
/// (`__2`, `__3`, …) until no part collides with a reserved name.
fn unique_keep_all_base(
    base_dest: &std::path::Path,
    modid: &str,
    parts: &[(String, FileSrc)],
    reserved: &HashSet<&str>,
    renamed: &HashSet<String>,
) -> PathBuf {
    let mut base = keep_all_dest(base_dest, modid);
    let mut n = 2;
    let collides = |base: &PathBuf| {
        parts.iter().any(|(suffix, _)| {
            let candidate = format!("{}{}", crate::util::slash_path(base), suffix).to_lowercase();
            reserved.contains(candidate.as_str()) || renamed.contains(&candidate)
        })
    };
    while collides(&base) {
        let stem = keep_all_dest(base_dest, modid);
        let name = stem
            .file_name()
            .map_or_else(String::new, |x| x.to_string_lossy().into_owned());
        let renamed = match name.rfind('.') {
            Some(dot) if dot > 0 => {
                format!("{}__{}{}", &name[..dot], n, &name[dot..])
            }
            _ => format!("{name}__{n}"),
        };
        base = stem.with_file_name(renamed);
        n += 1;
    }
    base
}

mod adb;
mod bundle;
mod detail;
mod folder_source;
mod lua_path;
mod pak_merge;

pub use bundle::{
    bundle_base, bundle_default_on, bundle_part_checked, bundle_resolution, bundle_resolved_keys,
    bundle_take, BundleCandidate, BundleOpportunity, BundlePart, BundlePartKind, BundlePartStatus,
    BundleResolution,
};
pub use folder_source::{
    folder_output_problem, mask_matches, masks_match_text, parse_masks, scan_folder_source,
    FolderSourceScan, SkippedFolder,
};
pub use lua_path::LuaPathWarning;

pub use pak_merge::{
    build_pak_merge, build_pak_merge_with_options_progress, build_pak_merge_with_progress,
    pak_merge_sources, pak_merge_summary, pak_merge_worthwhile, plan_pak_merge,
    plan_pak_merge_with_options_progress, plan_pak_merge_with_progress, PakSourceKind,
    PakSourceSummary,
};

use adb::{merge_adb, vanilla_adb};
use detail::{merge_lua, merge_xml};

fn base_output(mods: &[&ModData], meta: &MergeMeta) -> ModData {
    let names: Vec<String> = mods.iter().map(|m| mod_label(m)).collect();
    let auto_description = format!("Merged from: {}", names.join(", "));
    let mut out = ModData::new(
        &meta.id,
        &meta.name,
        if meta.description.trim().is_empty() {
            &auto_description
        } else {
            &meta.description
        },
        &meta.author,
        &meta.version,
        &meta.created,
    );
    // supports = versions every source claims (union would claim
    // versions some source never supported); empty intersection
    // (e.g. disjoint ranges) falls back to union, plan() warns.
    let mut inter: Vec<String> = mods
        .first()
        .map(|m| m.supports_game_versions.clone())
        .unwrap_or_default();
    for m in &mods[1.min(mods.len())..] {
        inter.retain(|v| m.supports_game_versions.contains(v));
    }
    if inter.is_empty() {
        for m in mods {
            for v in &m.supports_game_versions {
                if !out.supports_game_versions.contains(v) {
                    out.supports_game_versions.push(v.clone());
                }
            }
        }
    } else {
        out.supports_game_versions = inter;
    }
    for m in mods {
        out.modifies_level |= m.modifies_level;
    }
    out
}

/// Warnings about the source selection itself (empty mod,
/// self-merge, differing supported versions, level flag):
/// shown in the plan and recorded in the provenance dump.
fn source_warnings(mods: &[&ModData], r: &Run) -> Vec<String> {
    let mut warnings = Vec::new();
    // Empty means empty: no parsed pools, no inventoried
    // files, and nothing contributed loose. A Lua/.adb-only
    // mod used to warn "nothing to merge" on the same page
    // that listed its copied files.
    for (i, m) in mods.iter().enumerate() {
        let contributed = r.loose_contributed.get(i).copied().unwrap_or(0)
            + r.packed_contributed.get(i).copied().unwrap_or(0);
        if !m.has_any_content() && contributed == 0 {
            warnings.push(format!(
                "'{}' has no content (nothing to merge from it).",
                mod_label(m)
            ));
        }
    }
    {
        let mut seen: HashSet<&str> = HashSet::new();
        for m in mods {
            if !seen.insert(m.id.as_str()) {
                warnings.push(format!(
                    "'{}' is selected more than once (self-merge); duplicates merge as identical.",
                    mod_label(m)
                ));
            }
        }
        let sets: HashSet<&Vec<String>> = mods.iter().map(|m| &m.supports_game_versions).collect();
        if sets.len() > 1 {
            warnings.push("Source mods declare different supported game versions; the merged mod keeps only versions all of them claim (union if none overlap — check the manifest).".into());
        }
    }
    for m in mods {
        if m.modifies_level {
            warnings.push(format!(
                "'{}' modifies a level; the merged mod will be flagged the same way.",
                mod_label(m)
            ));
        }
    }
    // Pak sources of one mod share manifest flags; the
    // same warning once per pak is noise, not information.
    dedupe_warnings(&mut warnings);
    warnings
}

/// Drop duplicate warnings, first occurrence wins, order
/// preserved. Borrowed seen-set over keep flags: the
/// retain-with-clone idiom cloned every warning string
/// just to hash it.
fn dedupe_warnings(warnings: &mut Vec<String>) {
    let mut seen: HashSet<&str> = HashSet::with_capacity(warnings.len());
    let keep: Vec<bool> = warnings
        .iter()
        .map(|warning| seen.insert(warning.as_str()))
        .collect();
    let mut index = 0;
    warnings.retain(|_| {
        let keep = keep[index];
        index += 1;
        keep
    });
}

/// One provenance section: title with count, `- none` when
/// empty so the reader knows it was checked, else the lines.
fn provenance_section(out: &mut String, title: &str, lines: &[String]) {
    use std::fmt::Write as _;
    let _ = writeln!(out, "\n{title} ({}):", lines.len());
    if lines.is_empty() {
        let _ = writeln!(out, "  - none");
    }
    for line in lines {
        let _ = writeln!(out, "  - {line}");
    }
}

/// The detailed merge result written to
/// `merge-provenance.txt`: sources with their loaded counts,
/// result totals, every resolved conflict with its
/// candidates and pick, every duplicate-id group and its
/// outcome, every loose file copied/generated with its
/// source, identical loose files deduped, loose-file
/// collision handling, the detailed .adb/XML/Lua entries
/// (picked vs auto-took, real deletions listed, absences
/// counted), and every warning (skipped/dropped entries
/// included). Non-conflicting item/config/text/icon rows
/// are counted, not listed — their origin is the selection
/// list above, and listing thousands would bury the
/// decisions this file exists to audit.
fn provenance<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    meta: &MergeMeta,
    options: &MergeOptions,
    choices: &HashMap<ConflictKey, Choice, S>,
    out: &ModData,
    r: &Run,
    base_note: Option<&str>,
) -> String {
    use std::fmt::Write as _;
    let mut text = format!(
        "Merged by ModForge on {} into '{}' ({}).\nSelection order (candidate/load order):\n",
        meta.created, meta.name, meta.id
    );
    for (i, m) in mods.iter().enumerate() {
        let _ = writeln!(
            text,
            "{}. {} ({}) version {} — {} items, {} config, {} text, {} icons loaded; \
             inventory: {}; contributed {} loose file{}",
            i + 1,
            mod_label(m),
            m.id,
            m.mod_version,
            m.items.len(),
            m.config.len(),
            m.localizations
                .values()
                .map(indexmap::IndexMap::len)
                .sum::<usize>(),
            m.icons().len(),
            m.content.summary(),
            r.loose_contributed.get(i).copied().unwrap_or(0),
            if r.loose_contributed.get(i).copied().unwrap_or(0) == 1 {
                ""
            } else {
                "s"
            },
        );
        let packed = r.packed_contributed.get(i).copied().unwrap_or(0);
        if packed > 0 {
            // Append to the source line just written.
            text.pop();
            let _ = writeln!(
                text,
                ", contributed {packed} packed texture{}",
                if packed == 1 { "" } else { "s" }
            );
        }
    }
    if let Some(note) = base_note {
        let _ = writeln!(text, "{note}");
    }
    let _ = writeln!(
        text,
        "Result: {} items, {} config, {} text, {} icons, {} packed textures, {} loose files, {} identical duplicates, {} duplicate ids.",
        r.stats.items,
        r.stats.config,
        r.stats.localization,
        r.stats.icons,
        r.stats.packed,
        r.stats.files,
        r.stats.identical,
        r.stats.duplicate_ids
    );
    {
        let subsets: Vec<String> = [
            (r.stats.scripts, "scripts"),
            (r.stats.adb, "adb"),
            (r.stats.materials, "materials"),
            (r.stats.entities, "entities"),
            (r.stats.audio, "audio"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, label)| format!("{n} {label}"))
        .collect();
        if r.stats.auto_merged_items > 0 || !subsets.is_empty() {
            let _ = writeln!(
                text,
                "Of those: {} auto-merged items; loose files include {}.",
                r.stats.auto_merged_items,
                if subsets.is_empty() {
                    "no scripts/adb/materials/entities/audio".to_owned()
                } else {
                    subsets.join(", ")
                }
            );
        }
    }
    {
        let mut parts: Vec<String> = Vec::new();
        if !meta.version.trim().is_empty() {
            parts.push(format!("version {}", meta.version));
        }
        if !meta.author.trim().is_empty() {
            parts.push(format!("author {}", meta.author));
        }
        if !out.supports_game_versions.is_empty() {
            parts.push(format!(
                "supports game versions: {}",
                out.supports_game_versions.join(", ")
            ));
        }
        if out.modifies_level {
            parts.push("modifies a level".into());
        }
        if !parts.is_empty() {
            let _ = writeln!(text, "Merged mod: {}.", parts.join("; "));
        }
    }
    let _ = writeln!(
        text,
        "Loose-file strategy: {} (per-file picks override; DDS textures are always picked manually).",
        options.loose.name()
    );
    if options.loose_overrides_last {
        let _ = writeln!(
            text,
            "Pak priority: loose overrides load last ON — loose Data files export into \
             Data/zzz_{}_loose.pak instead of data.pak. That a zzz_ pak wins is a \
             lexicographic pak-order inference (Data paks open in filename order, last \
             copy of an inner path wins), unproven in game within a mod, against other \
             mods/mod_order.txt, and for patch tables; single-Data-pak export refuses \
             the combination.",
            meta.id
        );
    }
    if !options.loc_fallback.is_empty() {
        let _ = writeln!(
            text,
            "Localization fallback fill: ON, chain {} ({} key(s) filled; filled text is \
             copied from the chain language, not translated, and whether the game falls \
             back on its own for a missing key is unproven).",
            options
                .loc_fallback
                .iter()
                .map(Language::name)
                .collect::<Vec<_>>()
                .join(" -> "),
            r.stats.loc_filled
        );
    }
    let _ = writeln!(
        text,
        "Original mods were not modified. This file is ignored by the game."
    );

    if !r.bundle_notes.is_empty() {
        provenance_section(&mut text, "Bundle picks", &r.bundle_notes);
    }
    if !options.loc_fallback.is_empty() {
        provenance_section(
            &mut text,
            "Localization fallback-filled keys",
            &r.loc_fallback_notes,
        );
    }
    provenance_section(&mut text, "Conflicts resolved", &r.resolved);
    provenance_section(&mut text, "Duplicate ids", &r.duplicate_notes);
    provenance_section(&mut text, "Packed textures", &r.packed_copies);
    provenance_section(&mut text, "Loose files copied", &r.loose_copies);
    provenance_section(&mut text, "Identical files deduped", &r.identical_loose);
    provenance_section(
        &mut text,
        "Loose-file collisions and generated files",
        &r.loose_notes,
    );

    // Detailed .adb/XML/Lua merges: every differing entry,
    // picked vs auto-took; agreed entries counted, real
    // deletions listed, absences counted (listing ~1k
    // older-base absences would bury the decisions).
    let diffs: Vec<(&str, &AdbFileDiff)> = r
        .adb_diffs
        .iter()
        .map(|d| (".adb smart merge", d))
        .chain(r.xml_diffs.iter().map(|d| ("XML detailed merge", d)))
        .chain(r.lua_diffs.iter().map(|d| ("Lua detailed merge", d)))
        .collect();
    let _ = writeln!(
        text,
        "\nDetailed merges ({} file{}):",
        diffs.len(),
        if diffs.len() == 1 { "" } else { "s" }
    );
    if diffs.is_empty() {
        let _ = writeln!(text, "  - none");
    }
    for (kind, diff) in diffs {
        let absences = diff
            .deletions
            .iter()
            .filter(|d| matches!(d.kind, AdbDeletionKind::Absent { .. }))
            .count();
        let _ = writeln!(
            text,
            "  - {} ({kind}; {}; {} agreed entries not listed{}{})",
            diff.dest,
            if diff.vanilla_found {
                "vanilla copy found"
            } else {
                "no vanilla copy"
            },
            diff.agreed,
            if diff.identical_to_vanilla {
                "; merged result identical to vanilla"
            } else {
                ""
            },
            if absences > 0 {
                format!("; {absences} absence(s) counted, not listed")
            } else {
                String::new()
            }
        );
        for entry in &diff.entries {
            let outcome = match choices.get(&entry.key) {
                Some(Choice::Mod(want)) => format!("picked {}", mod_ref(mods, *want)),
                _ => match entry.status {
                    AdbEntryStatus::AutoTaken(winner) => {
                        format!("auto-took {}", mod_ref(mods, winner))
                    }
                    AdbEntryStatus::Conflict => "unresolved".into(),
                },
            };
            let sides: Vec<String> = entry
                .sides
                .iter()
                .map(|s| {
                    format!(
                        "{}: {} ({})",
                        mod_ref(mods, s.mod_index),
                        shown_plain(&s.summary),
                        s.change.name()
                    )
                })
                .collect();
            let _ = writeln!(
                text,
                "      - {outcome}: {} — {}{}",
                entry.title,
                sides.join("; "),
                match &entry.vanilla {
                    Some(v) => format!("; vanilla: {}", shown_plain(v)),
                    None if diff.vanilla_found => "; vanilla: absent".into(),
                    None => String::new(),
                }
            );
        }
        for deletion in &diff.deletions {
            if let AdbDeletionKind::AttributeRemoved { vanilla_value } = &deletion.kind {
                let _ = writeln!(
                    text,
                    "      - deleted: {} — attribute removed by {} (vanilla value {}); merged result {}",
                    deletion.title,
                    mod_ref(mods, deletion.mod_index),
                    shown(vanilla_value),
                    if deletion.merged_deleted {
                        "deletes it"
                    } else {
                        "keeps it"
                    }
                );
            }
        }
    }

    let mut warnings = r.warnings.clone();
    warnings.extend(source_warnings(mods, r));
    dedupe_warnings(&mut warnings);
    provenance_section(&mut text, "Warnings", &warnings);
    text
}

/// Full-load metadata-only sources (on clones; the
/// caller's mods are untouched) and refresh every
/// source's inventory from its folder, so counts,
/// conflicts and provenance never derive from an
/// unloaded pool or a stale inventory. The GUI loads
/// selected mods itself so its badges match; this is
/// the backstop for every other caller.
fn ensured_sources(
    mods: &[&ModData],
    game_dir: &str,
    progress: Option<&MergeProgressSink>,
) -> Result<Vec<ModData>, MergeCancelled> {
    let mut ensured = Vec::with_capacity(mods.len());
    for (index, m) in mods.iter().enumerate() {
        // Per source: full-loading one mod is the unit of
        // work, so cancel lands between mods, never inside
        // a half-loaded pool.
        if !checkpoint(progress, MergePhase::LoadingSources, index, mods.len()) {
            return Err(MergeCancelled);
        }
        ensured.push({
            let mut full = (*m).clone();
            full.ensure_content_loaded(crate::services::IconLoading::All);
            let folder = full
                .source_folder
                .clone()
                .filter(|f| f.is_dir())
                .or_else(|| {
                    let resolved = mod_folder(game_dir, &full.id);
                    resolved.is_dir().then_some(resolved)
                });
            // Icon top-up: a mod full-loaded with
            // fallback-only icons (the preview setting)
            // has an empty icon pool, so its icons merged
            // as anonymous loose files and provenance said
            // "0 icons loaded" over a 5-icon inventory.
            // Merge always loads every icon raw (no decode)
            // — from disk paks, loose icon files, and
            // in-memory carried entries alike.
            {
                let mut have: HashMap<String, Vec<u8>> = full
                    .icons()
                    .iter()
                    .map(|i| (i.path.inner().to_ascii_lowercase(), i.data.clone()))
                    .collect();
                let mut add_icon = |full: &mut ModData, icon: crate::model::Icon| {
                    let key = icon.path.inner().to_ascii_lowercase();
                    match have.get(&key) {
                        None => {
                            have.insert(key, icon.data.clone());
                            full.push_icon(icon);
                        }
                        // Same inner path, different bytes
                        // (two paks / loose vs pak): the game
                        // resolves one mount path, so the
                        // first wins — named, never silent.
                        Some(existing) if *existing != icon.data => {
                            let warning = format!(
                                "icon {} ships with different content in more than one place in mod {}; the first copy wins in the merge",
                                icon.path.inner(),
                                full.id
                            );
                            if !full.load_warnings.contains(&warning) {
                                full.load_warnings.push(warning);
                            }
                        }
                        Some(_) => {}
                    }
                };
                if let Some(folder) = &folder {
                    for dir in child_dirs_ci(folder, "Data") {
                        for icon in crate::services::load_mod_icons_mode(
                            &dir,
                            crate::services::IconLoading::All,
                        ) {
                            add_icon(&mut full, icon);
                        }
                        // Loose icon DDS under Libs/UI/Textures.
                        let mut files = Vec::new();
                        crate::pak::collect_files(&dir, &mut files);
                        files.sort();
                        for file in files {
                            let Ok(rel) = file.strip_prefix(&dir) else {
                                continue;
                            };
                            let rel_s = crate::util::slash_path(rel);
                            if rel_s
                                .get(.."libs/ui/textures".len())
                                .is_some_and(|p| p.eq_ignore_ascii_case("libs/ui/textures"))
                                && crate::util::ends_with_ignore_case(&rel_s, ".dds")
                                && let Ok(data) = std::fs::read(&file)
                            {
                                add_icon(
                                    &mut full,
                                    crate::model::Icon {
                                        path: ItemPath::new(None, &rel_s),
                                        data,
                                    },
                                );
                            }
                        }
                    }
                }
                // Carried icon entries (folder deleted after
                // a fallback-only load): bytes already held.
                let carried_icons: Vec<crate::model::Icon> = full
                    .carried
                    .iter()
                    .filter(|e| {
                        e.top() == "Data"
                            && e.inner()
                                .get(.."libs/ui/textures".len())
                                .is_some_and(|p| p.eq_ignore_ascii_case("libs/ui/textures"))
                            && crate::util::ends_with_ignore_case(e.inner(), ".dds")
                    })
                    .map(|e| crate::model::Icon {
                        path: ItemPath::new(
                            e.origin
                                .as_deref()
                                .map(|origin| origin.rsplit('/').next().unwrap_or(origin)),
                            e.inner(),
                        ),
                        data: e.data.to_vec(),
                    })
                    .collect();
                for icon in carried_icons {
                    add_icon(&mut full, icon);
                }
            }
            if let Some(folder) = folder {
                let inventory = crate::inventory::collect_mod_inventory(&folder);
                full.content = inventory.counts;
                for warning in inventory.warnings {
                    if !full.load_warnings.contains(&warning) {
                        full.load_warnings.push(warning);
                    }
                }
            }
            full
        });
    }
    if !checkpoint(progress, MergePhase::LoadingSources, mods.len(), mods.len()) {
        return Err(MergeCancelled);
    }
    Ok(ensured)
}

/// Analyze: what merges silently, what conflicts, what looks odd.
#[must_use]
pub fn plan(mods: &[&ModData], game_dir: &str) -> ModMergePlan {
    plan_with(mods, game_dir, LooseStrategy::default())
}

#[must_use]
pub fn plan_with(mods: &[&ModData], game_dir: &str, loose: LooseStrategy) -> ModMergePlan {
    // No sink: nothing can cancel this shape.
    plan_with_progress(mods, game_dir, loose, None).expect("no progress sink, cannot cancel")
}

/// [`plan_with`] with progress/cancel (see
/// [`MergeProgressSink`]): `Err(MergeCancelled)` means the
/// sink stopped the run and no plan exists — never a
/// partial plan presented as complete.
pub fn plan_with_progress(
    mods: &[&ModData],
    game_dir: &str,
    loose: LooseStrategy,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    plan_with_options_progress(mods, game_dir, &MergeOptions::with_loose(loose), progress)
}

/// [`plan_with_progress`] with the opt-in [`MergeOptions`]
/// (localization fallback fill).
pub fn plan_with_options_progress(
    mods: &[&ModData],
    game_dir: &str,
    options: &MergeOptions,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    let sources: Vec<MergeSource> = ensured_sources(mods, game_dir, progress)?
        .into_iter()
        .map(MergeSource::from_mod)
        .collect();
    plan_sources_with_options_progress(&sources, game_dir, options, None, progress)
}

/// Analyze merge sources (pak merge's entry point; mod
/// merge wraps mods as sources and lands here too).
/// `base` seeds config/localization pools that belong to
/// the whole output, not to any one source.
#[must_use]
pub fn plan_sources(
    sources: &[MergeSource],
    game_dir: &str,
    loose: LooseStrategy,
    base: Option<&ModData>,
) -> ModMergePlan {
    plan_sources_with_progress(sources, game_dir, loose, base, None)
        .expect("no progress sink, cannot cancel")
}

/// [`plan_sources`] with progress/cancel.
pub fn plan_sources_with_progress(
    sources: &[MergeSource],
    game_dir: &str,
    loose: LooseStrategy,
    base: Option<&ModData>,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    plan_sources_with_options_progress(
        sources,
        game_dir,
        &MergeOptions::with_loose(loose),
        base,
        progress,
    )
}

/// [`plan_sources_with_progress`] with [`MergeOptions`].
pub fn plan_sources_with_options_progress(
    sources: &[MergeSource],
    game_dir: &str,
    options: &MergeOptions,
    base: Option<&ModData>,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    let meta = MergeMeta {
        id: "merged".into(),
        name: "merged".into(),
        description: String::new(),
        author: String::new(),
        version: "1.0".into(),
        created: String::new(),
    };
    let mods: Vec<&ModData> = sources.iter().map(|s| &s.data).collect();
    let mut out = base_output(&mods, &meta);
    let (mut r, _) = run(
        sources,
        game_dir,
        &HashMap::new(),
        options,
        base,
        &mut out,
        progress,
    );
    if r.cancelled {
        return Err(MergeCancelled);
    }
    // source_warnings reads r before the take empties it.
    let source = source_warnings(&mods, &r);
    let mut warnings = std::mem::take(&mut r.warnings);
    warnings.extend(source);
    dedupe_warnings(&mut warnings);
    Ok(ModMergePlan {
        conflicts: r.conflicts,
        adb_diffs: r.adb_diffs,
        xml_diffs: r.xml_diffs,
        lua_diffs: r.lua_diffs,
        file_texts: r.file_texts,
        lua_path_warnings: r.lua_path_warnings,
        bundles: r.bundles,
        loc_fallback: r.loc_fallback,
        warnings,
        stats: r.stats,
    })
}

/// Build the merged mod. Fails while any conflict is unresolved.
pub fn build<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    meta: &MergeMeta,
) -> Result<MergeOutput, String> {
    build_with(mods, game_dir, choices, LooseStrategy::default(), meta)
}

pub fn build_with<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
) -> Result<MergeOutput, String> {
    match build_with_progress(mods, game_dir, choices, loose, meta, None) {
        Ok(out) => Ok(out),
        Err(MergeBuildError::Failed(message)) => Err(message),
        // No sink was passed, so this cannot happen; if it
        // ever did, an error beats a panic in the page.
        Err(MergeBuildError::Cancelled) => Err("merge cancelled".into()),
    }
}

/// [`build_with`] with progress/cancel. A cancelled build
/// writes nothing (build never writes; export does), so
/// cancelling leaves no partial output.
pub fn build_with_progress<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    build_with_options_progress(
        mods,
        game_dir,
        choices,
        &MergeOptions::with_loose(loose),
        meta,
        progress,
    )
}

/// [`build_with_progress`] with [`MergeOptions`].
pub fn build_with_options_progress<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: &MergeOptions,
    meta: &MergeMeta,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    if mods.len() < 2 {
        return Err("Select at least two mods to merge.".to_owned().into());
    }
    let sources: Vec<MergeSource> = ensured_sources(mods, game_dir, progress)?
        .into_iter()
        .map(MergeSource::from_mod)
        .collect();
    build_sources_with_options_progress(
        &sources, game_dir, choices, options, meta, None, None, progress,
    )
}

/// Folder-source sources: each mod full-loaded from its
/// own `source_folder` and rooted there, so candidates
/// never resolve through an installed mod with the same
/// id. A mod with no source folder gets no roots and a
/// named warning instead of silently merging pools only.
fn folder_sources(
    mods: &[&ModData],
    game_dir: &str,
    progress: Option<&MergeProgressSink>,
) -> Result<Vec<MergeSource>, MergeCancelled> {
    Ok(ensured_sources(mods, game_dir, progress)?
        .into_iter()
        .map(|data| {
            if let Some(folder) = data.source_folder.clone() {
                MergeSource::from_folder(data, folder)
            } else {
                let warning = format!(
                    "mod '{}' has no source folder; its loose files and pak entries cannot merge",
                    data.id
                );
                let mut warnings = data.load_warnings.clone();
                warnings.push(warning);
                MergeSource {
                    data,
                    roots: Vec::new(),
                    warnings,
                }
            }
        })
        .collect())
}

/// Analyze a folder-source merge (see
/// [`scan_folder_source`]): the ordinary mod merge, with
/// every source rooted at its uninstalled folder.
#[must_use]
pub fn plan_folder_mods(mods: &[&ModData], game_dir: &str, loose: LooseStrategy) -> ModMergePlan {
    plan_folder_mods_with_progress(mods, game_dir, loose, None)
        .expect("no progress sink, cannot cancel")
}

/// [`plan_folder_mods`] with progress/cancel.
pub fn plan_folder_mods_with_progress(
    mods: &[&ModData],
    game_dir: &str,
    loose: LooseStrategy,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    plan_folder_mods_with_options_progress(
        mods,
        game_dir,
        &MergeOptions::with_loose(loose),
        progress,
    )
}

/// [`plan_folder_mods_with_progress`] with [`MergeOptions`].
pub fn plan_folder_mods_with_options_progress(
    mods: &[&ModData],
    game_dir: &str,
    options: &MergeOptions,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    let sources = folder_sources(mods, game_dir, progress)?;
    plan_sources_with_options_progress(&sources, game_dir, options, None, progress)
}

/// Build a folder-source merge. Fails while any conflict
/// is unresolved, and when a source has no folder to read
/// loose files from (merging its pools alone would
/// silently drop them).
pub fn build_folder_mods<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
) -> Result<MergeOutput, String> {
    match build_folder_mods_with_progress(mods, game_dir, choices, loose, meta, None) {
        Ok(out) => Ok(out),
        Err(MergeBuildError::Failed(message)) => Err(message),
        // No sink was passed, so this cannot happen; if it
        // ever did, an error beats a panic in the page.
        Err(MergeBuildError::Cancelled) => Err("merge cancelled".into()),
    }
}

/// [`build_folder_mods`] with progress/cancel.
pub fn build_folder_mods_with_progress<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    build_folder_mods_with_options_progress(
        mods,
        game_dir,
        choices,
        &MergeOptions::with_loose(loose),
        meta,
        progress,
    )
}

/// [`build_folder_mods_with_progress`] with [`MergeOptions`].
pub fn build_folder_mods_with_options_progress<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: &MergeOptions,
    meta: &MergeMeta,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    if mods.len() < 2 {
        return Err("Select at least two mods to merge.".to_owned().into());
    }
    if let Some(m) = mods.iter().find(|m| m.source_folder.is_none()) {
        return Err(format!(
            "mod '{}' has no source folder; rescan the merge source folder and analyze again",
            m.id
        )
        .into());
    }
    let sources = folder_sources(mods, game_dir, progress)?;
    // Provenance header: where the sources lived, by
    // folder name only (no local paths leak, as with
    // installed sources' Mods/<folder>/… references).
    let root_name = mods
        .first()
        .and_then(|m| m.source_folder.as_deref())
        .and_then(|folder| folder.parent())
        .and_then(|root| root.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let note = root_name.map(|name| {
        format!(
            "Sources are uninstalled mod folders from {name:?} (folder-source merge); nothing was installed into the game to merge them."
        )
    });
    build_sources_with_options_progress(
        &sources,
        game_dir,
        choices,
        options,
        meta,
        None,
        note.as_deref(),
        progress,
    )
}

/// Build from merge sources (pak merge's entry point).
/// `base` seeds config/localization; `base_note` is
/// recorded in the provenance header.
pub fn build_sources<S: std::hash::BuildHasher>(
    sources: &[MergeSource],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
    base: Option<&ModData>,
    base_note: Option<&str>,
) -> Result<MergeOutput, String> {
    match build_sources_with_progress(
        sources, game_dir, choices, loose, meta, base, base_note, None,
    ) {
        Ok(out) => Ok(out),
        Err(MergeBuildError::Failed(message)) => Err(message),
        // No sink was passed, so this cannot happen; if it
        // ever did, an error beats a panic in the page.
        Err(MergeBuildError::Cancelled) => Err("merge cancelled".into()),
    }
}

/// [`build_sources`] with progress/cancel.
#[allow(
    clippy::too_many_arguments,
    reason = "one sink beside the existing build inputs"
)]
pub fn build_sources_with_progress<S: std::hash::BuildHasher>(
    sources: &[MergeSource],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
    base: Option<&ModData>,
    base_note: Option<&str>,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    build_sources_with_options_progress(
        sources,
        game_dir,
        choices,
        &MergeOptions::with_loose(loose),
        meta,
        base,
        base_note,
        progress,
    )
}

/// [`build_sources_with_progress`] with [`MergeOptions`].
#[allow(
    clippy::too_many_arguments,
    reason = "one sink beside the existing build inputs"
)]
pub fn build_sources_with_options_progress<S: std::hash::BuildHasher>(
    sources: &[MergeSource],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: &MergeOptions,
    meta: &MergeMeta,
    base: Option<&ModData>,
    base_note: Option<&str>,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    if sources.is_empty() {
        return Err("Nothing to merge.".to_owned().into());
    }
    let mods: Vec<&ModData> = sources.iter().map(|s| &s.data).collect();
    let mut out = base_output(&mods, meta);
    if let Some(base) = base {
        // Manifest fields belong to the original mod once.
        out.supports_game_versions
            .clone_from(&base.supports_game_versions);
        out.modifies_level = base.modifies_level;
    }
    let (mut r, mut copies) = run(
        sources, game_dir, choices, options, base, &mut out, progress,
    );
    if r.cancelled {
        return Err(MergeBuildError::Cancelled);
    }
    if let Some(e) = r.errors.first() {
        return Err(e.clone().into());
    }
    if !r.conflicts.is_empty() {
        return Err(format!("{} conflict(s) still unresolved.", r.conflicts.len()).into());
    }
    // Materialize every copy into memory: the merged mod
    // holds its content like a full load, so apply/export
    // survive the sources being deleted after the merge.
    // An unreadable copy source warns (never silent) and
    // keeps its disk kind, so apply still errors loudly.
    let copy_total = copies.len();
    for (index, copy) in copies.iter_mut().enumerate() {
        if !checkpoint(progress, MergePhase::Materializing, index, copy_total) {
            return Err(MergeBuildError::Cancelled);
        }
        let bytes = match &copy.kind {
            LooseCopyKind::File(src) => std::fs::read(src).ok(),
            LooseCopyKind::PakEntry(pak, inner) => {
                crate::pak::read_entry(pak, inner).ok().flatten()
            }
            LooseCopyKind::Generated(content) => Some(content.clone()),
            LooseCopyKind::Memory(data) => Some(data.to_vec()),
        };
        match bytes {
            Some(bytes) => {
                let data: std::sync::Arc<[u8]> = bytes.into();
                out.carried.push(crate::model::CarriedEntry {
                    dest: crate::util::slash_path(&copy.dest),
                    // Packed textures keep their pak origin
                    // so export groups them into the merged
                    // mod's Data pak, not data.pak.
                    origin: copy
                        .pack_into
                        .as_ref()
                        .map(crate::util::slash_path),
                    data: data.clone(),
                });
                copy.kind = LooseCopyKind::Memory(data);
            }
            None => r.warnings.push(format!(
                "merged file {} could not be read into memory; it stays a disk copy and will fail if its source is deleted before export",
                copy.dest.display()
            )),
        }
    }
    out.pak_bytes = out.carried_bytes() as u64;
    // The merged mod's inventory: what it ships, so its
    // badges/provenance are truthful before any rescan.
    for copy in &copies {
        out.content.add(crate::inventory::classify_content(
            &crate::util::slash_path(&copy.dest),
        ));
    }
    if !out.icons().is_empty() {
        out.content[crate::inventory::ContentKind::Icon] = out.icons().len();
    }
    if !checkpoint(progress, MergePhase::Provenance, 0, 1) {
        return Err(MergeBuildError::Cancelled);
    }
    let provenance = provenance(&mods, meta, options, choices, &out, &r, base_note);
    Ok(MergeOutput {
        data: out,
        loose_overrides_last: options.loose_overrides_last,
        copies,
        stats: r.stats,
        provenance,
    })
}

/// Copy merged files + provenance into the new mod folder:
/// loose copies land at their dest, packed texture copies
/// are written raw into their Data pak (merged with any
/// entries already there, packed copy wins its inner path).
/// Preflight first (every source readable, every dest inside
/// the folder); on any failure, files already copied by this
/// call are removed again so no half-merged output is left
/// behind (a pre-existing pak is only replaced atomically
/// by `write_pak`, after the loose copies succeed).
pub fn apply_copies(
    folder: &std::path::Path,
    copies: &[LooseCopy],
    provenance: &str,
) -> Result<(), String> {
    let read_copy = |copy: &LooseCopy| -> Result<Vec<u8>, String> {
        match &copy.kind {
            LooseCopyKind::Generated(content) => Ok(content.clone()),
            LooseCopyKind::Memory(data) => Ok(data.to_vec()),
            LooseCopyKind::File(src) => {
                std::fs::read(src).map_err(|e| format!("cannot read {}: {e}", src.display()))
            }
            LooseCopyKind::PakEntry(pak, inner) => crate::pak::read_entry(pak, inner)
                .map_err(|e| format!("cannot read {}:{inner}: {e}", pak.display()))?
                .ok_or_else(|| format!("missing pak entry {}:{inner}", pak.display())),
        }
    };
    // Packed entries grouped by destination pak, bytes read
    // up front so a bad source fails before anything writes.
    type PackedPak = (PathBuf, Vec<(String, Vec<u8>)>);
    let mut packed: Vec<PackedPak> = Vec::new();
    for copy in copies {
        for rel in [&copy.dest, copy.pack_into.as_ref().unwrap_or(&copy.dest)] {
            if rel.is_absolute()
                || rel
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(format!("unsafe merge destination: {}", rel.display()));
            }
        }
        match &copy.kind {
            LooseCopyKind::File(src) | LooseCopyKind::PakEntry(src, _) => {
                std::fs::metadata(src)
                    .map_err(|e| format!("cannot read {}: {e}", src.display()))?;
            }
            LooseCopyKind::Generated(_) | LooseCopyKind::Memory(_) => {}
        }
        if let Some(pak_rel) = &copy.pack_into {
            let inner = crate::util::slash_path(&copy.dest)
                .strip_prefix("Data/")
                .map_or_else(
                    || crate::util::slash_path(&copy.dest),
                    crate::paths::canonical_inner_path,
                );
            let bytes = read_copy(copy)?;
            match packed.iter_mut().find(|(rel, _)| rel == pak_rel) {
                Some((_, entries)) => {
                    match entries
                        .iter_mut()
                        .find(|(name, _)| name.eq_ignore_ascii_case(&inner))
                    {
                        Some((_, existing)) if *existing == bytes => {}
                        Some(_) => {
                            return Err(format!(
                                "packed merge destination collision: {}:{inner} has different content from two sources",
                                pak_rel.display()
                            ));
                        }
                        None => entries.push((inner, bytes)),
                    }
                }
                None => packed.push((pak_rel.clone(), vec![(inner, bytes)])),
            }
        }
    }
    let mut done: Vec<PathBuf> = Vec::new();
    let attempt = |done: &mut Vec<PathBuf>| -> Result<(), String> {
        for copy in copies.iter().filter(|c| c.pack_into.is_none()) {
            let dest = folder.join(&copy.dest);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            let tmp = dest.with_extension("merge-tmp");
            match &copy.kind {
                LooseCopyKind::Generated(content) => std::fs::write(&tmp, content)
                    .map_err(|e| format!("cannot write {}: {e}", dest.display()))?,
                LooseCopyKind::Memory(data) => std::fs::write(&tmp, data)
                    .map_err(|e| format!("cannot write {}: {e}", dest.display()))?,
                LooseCopyKind::File(src) => {
                    std::fs::copy(src, &tmp)
                        .map_err(|e| format!("cannot copy {}: {e}", src.display()))?;
                }
                LooseCopyKind::PakEntry(pak, inner) => {
                    let data = crate::pak::read_entry(pak, inner)
                        .map_err(|e| format!("cannot read {}:{inner}: {e}", pak.display()))?
                        .ok_or_else(|| format!("missing pak entry {}:{inner}", pak.display()))?;
                    std::fs::write(&tmp, &data)
                        .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
                }
            }
            std::fs::rename(&tmp, &dest)
                .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
            done.push(dest);
        }
        let prov = folder.join("merge-provenance.txt");
        crate::util::write_atomic(&prov, provenance.as_bytes())
            .map_err(|e| format!("cannot write provenance: {e}"))?;
        done.push(prov);
        // Packed paks last: write_pak replaces atomically,
        // so a failure here leaves any pre-existing pak
        // untouched and the loose rollback above applies.
        for (pak_rel, entries) in &packed {
            let dest = folder.join(pak_rel);
            let mut combined: Vec<(String, Vec<u8>)> = Vec::new();
            if dest.is_file() {
                let (existing, failures) =
                    crate::pak::read_entries_filtered_partial(&dest, |_| true, |_| None)
                        .map_err(|e| format!("cannot read {}: {e}", dest.display()))?;
                if let Some((name, detail)) = failures.first() {
                    return Err(format!(
                        "cannot read {}:{name} ({detail}); packed textures not written",
                        dest.display()
                    ));
                }
                for entry in existing {
                    let inner = entry.name.replace('\\', "/");
                    if !inner.is_empty() && !inner.ends_with('/') {
                        combined.push((inner, entry.data));
                    }
                }
            }
            for (inner, bytes) in entries {
                match combined
                    .iter_mut()
                    .find(|(name, _)| name.eq_ignore_ascii_case(inner))
                {
                    Some((name, existing)) => {
                        name.clone_from(inner);
                        existing.clone_from(bytes);
                    }
                    None => combined.push((inner.clone(), bytes.clone())),
                }
            }
            let existed = dest.is_file();
            crate::pak::write_pak(&dest, &combined)
                .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
            if !existed {
                done.push(dest);
            }
        }
        Ok(())
    };
    if let Err(e) = attempt(&mut done) {
        for f in done {
            let _ = std::fs::remove_file(f);
        }
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
