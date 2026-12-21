//! Merge several loaded mods into one new mod.
//!
//! Git-style, without a base: everything that appears in only one mod or is
//! identical across mods merges silently; the rest becomes a [`Conflict`]
//! the user resolves by picking one mod's value (or typing a custom value
//! for plain text / number fields). Conflicts are granular: config keys,
//! localization keys, single item *attributes*, icons and loose files, so a
//! "3 vs 4" on one attribute does not drag in the rest of the item.

use crate::language::Language;
use crate::model::{AttrValue, Attribute, ItemBody, ItemPath, ModData, ModItem};
use crate::paths::{is_stage_inner, mod_data_dir, mod_folder, mod_local_dir};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConflictKey {
    /// lowercased cvar name
    Config(String),
    /// language pak stem, key
    Loc(String, String),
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    Config,
    Localization,
    Icon,
    ItemAttribute,
    ItemBody,
    DuplicateId,
    File,
    Adb,
}

impl ConflictKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            ConflictKind::Config => "Config",
            ConflictKind::Localization => "Text",
            ConflictKind::Icon => "Icon",
            ConflictKind::ItemAttribute => "Item attribute",
            ConflictKind::ItemBody => "Item",
            ConflictKind::DuplicateId => "Duplicate id",
            ConflictKind::File => "File",
            ConflictKind::Adb => "Animation DB",
        }
    }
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
}

impl Conflict {
    /// Derived from the key (was a stored field that could
    /// disagree with it).
    #[must_use]
    pub const fn kind(&self) -> ConflictKind {
        match &self.key {
            ConflictKey::Config(_) => ConflictKind::Config,
            ConflictKey::Loc(..) => ConflictKind::Localization,
            ConflictKey::Icon(_) => ConflictKind::Icon,
            ConflictKey::ItemAttr(..) => ConflictKind::ItemAttribute,
            ConflictKey::ItemBody(_) => ConflictKind::ItemBody,
            ConflictKey::DuplicateId(_) => ConflictKind::DuplicateId,
            ConflictKey::File(_) => ConflictKind::File,
            ConflictKey::Adb(_) => ConflictKind::Adb,
        }
    }
}

/// How one mod's `.adb` entry compares to the vanilla
/// (base-game) entry with the same key, for the side-by-side
/// 3-way merge view. `Unknown` when no vanilla file was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdbChange {
    Unchanged,
    Changed,
    /// Not in vanilla, present in this mod.
    Added,
    /// In vanilla, absent (or attribute removed) in this mod.
    Removed,
    Unknown,
}

impl AdbChange {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            AdbChange::Unchanged => "= vanilla",
            AdbChange::Changed => "changed",
            AdbChange::Added => "added",
            AdbChange::Removed => "removed",
            AdbChange::Unknown => "no vanilla",
        }
    }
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
}

/// Automated handling for loose files several mods ship at the
/// same path with different content. `Manual` (default) is the
/// existing behaviour: a conflict the user picks per file, never
/// a silent drop. The others apply to every loose collision
/// unless a per-file [`Choice`] overrides them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LooseStrategy {
    #[default]
    Manual,
    /// Last mod in merge order wins (load-order intuition:
    /// later overrides earlier), the rest are overwritten.
    Whatever,
    /// Keep every version, renamed `name__<modid>.ext`.
    /// Renamed game files no longer load under the original
    /// path — good for licences/docs, not for game data.
    KeepAll,
    /// One combined file at the original path: header plus a
    /// section per mod. Text files only; binary falls back to
    /// [`LooseStrategy::KeepAll`] with a warning. Documentation
    /// value; the game will not parse the combined form.
    SumBy,
}

impl LooseStrategy {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            LooseStrategy::Manual => "Manual pick",
            LooseStrategy::Whatever => "Whatever (last wins)",
            LooseStrategy::KeepAll => "Keep all (rename)",
            LooseStrategy::SumBy => "Sum by (combine text)",
        }
    }
}

/// One loose file to write into the merged folder.
#[derive(Debug, Clone)]
pub struct LooseCopy {
    pub dest: PathBuf,
    pub kind: LooseCopyKind,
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
}

impl LooseCopy {
    const fn copy(source: PathBuf, dest: PathBuf) -> Self {
        Self {
            dest,
            kind: LooseCopyKind::File(source),
        }
    }
    const fn pak(pak: PathBuf, inner: String, dest: PathBuf) -> Self {
        Self {
            dest,
            kind: LooseCopyKind::PakEntry(pak, inner),
        }
    }
    const fn generated(dest: PathBuf, content: Vec<u8>) -> Self {
        Self {
            dest,
            kind: LooseCopyKind::Generated(content),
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
        }
    }
    /// Streamed content hash (never holds a large file in
    /// RAM), `None` when the source cannot be read whole.
    /// Unreadable must never hash as empty: two different
    /// unreadable files of one size grouped as "identical"
    /// and one was silently dropped from the merge.
    fn content_hash(&self) -> Option<u64> {
        match &self.kind {
            // util::hash_file is (len, hash); pak hash_entry
            // below is (hash, size) — mind the order.
            FileSrcKind::Loose(p) => {
                let (len, hash) = crate::util::hash_file(p).ok()?;
                (len == self.size).then_some(hash)
            }
            FileSrcKind::Pak(p, inner) => match crate::pak::hash_entry(p, inner) {
                Ok(Some((hash, size))) if size == self.size => Some(hash),
                _ => None,
            },
        }
    }
    fn to_copy(&self, dest: PathBuf) -> LooseCopy {
        match &self.kind {
            FileSrcKind::Loose(p) => LooseCopy::copy(p.clone(), dest),
            FileSrcKind::Pak(p, inner) => LooseCopy::pak(p.clone(), inner.clone(), dest),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MergeStats {
    pub items: usize,
    pub config: usize,
    pub localization: usize,
    pub icons: usize,
    pub files: usize,
    /// subset of `files`: textures (.dds incl. split parts, .png, …)
    pub textures: usize,
    /// subset of `files`: audio (.ogg/.wav/.bank/…)
    pub audio: usize,
    /// entries present in several mods with identical content
    pub identical: usize,
    /// items present in several mods that merged without a conflict
    pub auto_merged_items: usize,
    /// same class+id under several paths (kept, or awaiting a pick)
    pub duplicate_ids: usize,
}

#[derive(Debug, Default, Clone)]
pub struct ModMergePlan {
    pub conflicts: Vec<Conflict>,
    /// Side-by-side 3-way diffs for smart-merged `.adb` files.
    pub adb_diffs: Vec<AdbFileDiff>,
    pub warnings: Vec<String>,
    pub stats: MergeStats,
}

#[derive(Debug, Clone)]
pub struct MergeMeta {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub created: String,
}

#[derive(Debug)]
pub struct MergeOutput {
    pub data: ModData,
    /// loose files to write into the new mod folder
    pub copies: Vec<LooseCopy>,
    pub stats: MergeStats,
    /// human-readable provenance for `merge-provenance.txt` in the
    /// merged folder (ignored by the game; the editor does not need it)
    pub provenance: String,
}

#[derive(Default)]
struct Run {
    conflicts: Vec<Conflict>,
    adb_diffs: Vec<AdbFileDiff>,
    warnings: Vec<String>,
    errors: Vec<String>,
    stats: MergeStats,
    /// loose-file strategy mapping lines for the provenance file
    loose_notes: Vec<String>,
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

/// Resolve a text-like field. Identical values pass; differing ones need a
/// choice, otherwise a conflict is recorded and the first value stands in.
fn pick_text<S: std::hash::BuildHasher>(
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
    match choices.get(&key) {
        Some(Choice::Custom(s)) => return s.clone(),
        Some(Choice::Mod(i)) => {
            if let Some((_, v)) = vals.iter().find(|(m, _)| m == i) {
                return v.clone();
            }
        }
        None | Some(Choice::KeepBoth | Choice::Loose(_)) => {}
    }
    r.conflicts.push(Conflict {
        key,
        title: title.to_owned(),
        context: context.to_owned(),
        candidates: dedupe_candidates(
            vals.iter()
                .map(|(m, v)| Candidate {
                    mod_index: *m,
                    value: v.clone(),
                })
                .collect(),
        ),
        editable: true,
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
    let path = dest.to_string_lossy().replace('\\', "/");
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

fn count_file(stats: &mut MergeStats, dest: &std::path::Path) {
    stats.files += 1;
    let name = dest
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().to_ascii_lowercase());
    if dds_part_suffix(dest).is_some()
        || [".png", ".jpg", ".jpeg", ".tga", ".bmp", ".tif", ".tiff"]
            .iter()
            .any(|e| name.ends_with(e))
    {
        stats.textures += 1;
    } else if [".ogg", ".wav", ".bank", ".mp3", ".flac"]
        .iter()
        .any(|e| name.ends_with(e))
    {
        stats.audio += 1;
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
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    out: &mut ModData,
) -> (Run, Vec<LooseCopy>) {
    let mut r = Run::default();
    let ctx = MergeCtx { mods, choices };
    merge_config(&ctx, &mut r, out);
    merge_localization(&ctx, &mut r, out);
    merge_icons(&ctx, &mut r, out);
    let by_id = merge_items(&ctx, &mut r, out);
    resolve_duplicate_ids(&ctx, &mut r, out, &by_id);
    let copies = merge_loose_files(mods, game_dir, choices, loose, &mut r);
    (r, copies)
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

/// Icons phase: identical icons dedupe, differing ones conflict.
fn merge_icons<S: std::hash::BuildHasher>(ctx: &MergeCtx<'_, S>, r: &mut Run, out: &mut ModData) {
    let mut icon_order: Vec<ItemPath> = Vec::new();
    let mut icons: HashMap<ItemPath, Vec<(usize, usize)>> = HashMap::new();
    for (mi, m) in ctx.mods.iter().enumerate() {
        for (ii, icon) in m.icons().iter().enumerate() {
            if !icons.contains_key(&icon.path) {
                icon_order.push(icon.path);
            }
            icons.entry(icon.path).or_default().push((mi, ii));
        }
    }
    for path in &icon_order {
        let Some(refs) = icons.get(path) else {
            continue;
        };
        let (fm, fi) = refs[0];
        let first = &ctx.mods[fm].icons()[fi];
        let fp = fingerprint(&first.data);
        let same = refs
            .iter()
            .all(|(m, i)| fingerprint(&ctx.mods[*m].icons()[*i].data) == fp);
        let chosen = if same {
            if refs.len() > 1 {
                r.stats.identical += 1;
            }
            first
        } else {
            let key = ConflictKey::Icon(path.to_string());
            match ctx.choices.get(&key) {
                Some(Choice::Mod(want)) if refs.iter().any(|(m, _)| m == want) => {
                    let (m, i) = refs
                        .iter()
                        .find(|(m, _)| m == want)
                        .copied()
                        .unwrap_or((fm, fi));
                    &ctx.mods[m].icons()[i]
                }
                _ => {
                    r.conflicts.push(Conflict {
                        key,
                        title: path.to_string(),
                        context: "icon".into(),
                        candidates: dedupe_candidates(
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
                        ),
                        editable: false,
                    });
                    first
                }
            }
        };
        out.push_icon(chosen.clone());
        r.stats.icons += 1;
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
    for (mi, m) in ctx.mods.iter().enumerate() {
        for (ii, item) in m.items.iter().enumerate() {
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
    for key in &item_order {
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
    if let Some((m, rows)) = picked {
        push_item_rows(mods, out, &mut r.stats, *m, rows);
    } else {
        r.conflicts.push(Conflict {
            key: ckey,
            title: key.1.to_owned(),
            context: format!(
                "{} · {} · id shared by several rows; pick one mod's set",
                key.0, key.2
            ),
            candidates: per_mod
                .iter()
                .map(|(m, rows)| Candidate {
                    mod_index: *m,
                    value: format!("{} row(s) with this id", rows.len()),
                })
                .collect(),
            editable: false,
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
    r.stats.items += 1;
    if let Some((m, i)) = picked {
        out.items.push(mods[m].items[i].clone());
    } else {
        r.conflicts.push(Conflict {
            key: ckey,
            title: key.1.to_owned(),
            context: format!("{} · {}", key.0, key.2),
            candidates: dedupe_candidates(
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
            ),
            editable: false,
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
        let resolved = match choices.get(&ckey) {
            Some(Choice::Mod(want)) => have
                .iter()
                .find(|(m, _)| m == want)
                .map(|(_, a)| (*a).clone()),
            Some(Choice::Custom(text)) if editable => match &fa.value {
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
            },
            _ => None,
        };
        if let Some(a) = resolved {
            merged.push(a);
        } else {
            r.conflicts.push(Conflict {
                key: ckey,
                title: format!("{} · {name}", key.1),
                context: format!("{} · {}", key.0, key.2),
                candidates: dedupe_candidates(
                    have.iter()
                        .map(|(m, a)| Candidate {
                            mod_index: *m,
                            value: a.display_value(),
                        })
                        .collect(),
                ),
                editable,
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
    for (class, id) in dup_keys {
        let list = &by_id[&(class, id)];
        let Some(idxs) = out_by_id.get(&(class, id)) else {
            continue;
        };
        if idxs.len() < 2 {
            continue;
        }
        r.stats.duplicate_ids += 1;
        let first_body = &out.items[idxs[0]].body;
        if idxs.iter().all(|i| &out.items[*i].body == first_body) {
            // identical under several paths: one copy is enough
            r.stats.identical += 1;
            drop.extend(idxs[1..].iter().copied());
            continue;
        }
        let ckey = ConflictKey::DuplicateId(format!("{class}|{id}"));
        match ctx.choices.get(&ckey) {
            Some(Choice::KeepBoth) => {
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
                drop.extend(
                    idxs.iter()
                        .filter(|i| !keep_paths.contains(&out.items[**i].path))
                        .copied(),
                );
            }
            _ => {
                let mut cands: Vec<Candidate> = Vec::new();
                for (m, path) in list {
                    if !cands
                        .iter()
                        .any(|c: &Candidate| c.mod_index == *m && c.value == path.to_string())
                    {
                        cands.push(Candidate {
                            mod_index: *m,
                            value: path.to_string(),
                        });
                    }
                }
                r.conflicts.push(Conflict {
                    key: ckey,
                    title: id.to_owned(),
                    context: format!(
                        "{class} · same id under {} paths; keep both or one mod's",
                        idxs.len()
                    ),
                    candidates: cands,
                    editable: false,
                });
            }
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

/// (mod, top, rel, kind, size) loose-file candidate before
/// classification; `top` is "Data", "Localization" or "" (mod root).
type LooseCandidate = (usize, &'static str, String, FileSrcKind, u64);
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
fn merge_loose_files<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    r: &mut Run,
) -> Vec<LooseCopy> {
    let mut copies: Vec<LooseCopy> = Vec::new();
    if game_dir.trim().is_empty() {
        return copies;
    }
    let candidates = collect_loose_candidates(mods, game_dir, r);
    let (file_order, files) = classify_loose_candidates(mods, r, candidates);
    let (unit_order, units) = group_loose_units(&file_order, &files);
    // every dest name that exists, so keep-all renames never
    // collide with a real file or each other
    let reserved: HashSet<String> = file_order.iter().cloned().collect();
    let mut merge = LooseMerge {
        mods,
        game_dir,
        choices,
        loose,
        reserved,
        vanilla_cache: HashMap::new(),
        n_whatever: 0,
        n_keep_all: 0,
        n_sum_by: 0,
    };
    merge.resolve_units(r, &mut copies, &unit_order, &units);
    copies
}

/// Walk each mod's Data/, Localization/ and root, listing loose
/// files and `.pak` entries as candidates (unreadable paks warn
/// and are skipped whole; their entries never reach classification).
fn collect_loose_candidates(mods: &[&ModData], game_dir: &str, r: &mut Run) -> Vec<LooseCandidate> {
    // (mod, top, rel, kind, size) candidates before classification
    let mut candidates: Vec<LooseCandidate> = Vec::new();
    for (mi, m) in mods.iter().enumerate() {
        let folder = mod_folder(game_dir, &m.id);
        let roots = [
            (mod_data_dir(game_dir, &m.id), "Data"),
            (mod_local_dir(game_dir, &m.id), "Localization"),
            (folder, ""),
        ];
        for (root, top) in roots {
            let mut list = Vec::new();
            crate::pak::collect_files(&root, &mut list);
            list.sort();
            for f in list {
                let Ok(rel) = f.strip_prefix(&root) else {
                    continue;
                };
                let rel_s = rel.to_string_lossy().replace('\\', "/");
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
                    match crate::pak::entry_index(&f) {
                    Ok(entries) => {
                        for (inner, size) in entries {
                            let inner = inner.replace('\\', "/");
                            if inner.is_empty() || inner.ends_with('/') {
                                continue;
                            }
                            candidates.push((
                                mi,
                                if top.is_empty() { "Data" } else { top },
                                inner.clone(),
                                FileSrcKind::Pak(f.clone(), inner),
                                size,
                            ));
                        }
                    }
                    Err(e) => r.warnings.push(format!(
                        "'{}' ships {top}/{rel_s} but it cannot be read ({e}); its entries are skipped.",
                        mod_label(m)
                    )),
                }
                    continue;
                }
                let size = std::fs::metadata(&f).map_or(0, |md| md.len());
                candidates.push((mi, top, rel_s, FileSrcKind::Loose(f), size));
            }
        }
    }
    candidates
}

/// Classify candidates into mergeable dest files, in first-seen
/// order: unsafe paths, staging, generated localization tables,
/// already-represented pak content and crash-causing `.tbl`
/// entries are dropped (warned where the user must know).
fn classify_loose_candidates(
    mods: &[&ModData],
    r: &mut Run,
    candidates: Vec<LooseCandidate>,
) -> (Vec<String>, HashMap<String, Vec<FileSrc>>) {
    let mut file_order: Vec<String> = Vec::new();
    let mut files: HashMap<String, Vec<FileSrc>> = HashMap::new();
    for (mi, top, rel_s, kind, size) in candidates {
        let m = mods[mi];
        let low = rel_s.to_ascii_lowercase();
        let is_pak = matches!(kind, FileSrcKind::Pak(..));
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
        // generated localization tables: merged text regenerates them
        if top == "Localization"
            && (file_name.starts_with("text__") || file_name.contains("_xml__"))
            && crate::util::ends_with_ignore_case(&low, ".xml")
        {
            continue;
        }
        if is_pak {
            // already represented in ModData: table/storm XML
            // parsed into items, localization text into text,
            // loaded icons into icons — merging those again as
            // loose files would duplicate them on export.
            let represented = (top == "Data"
                && (low.starts_with("libs/tables/") || low.starts_with("libs/storm/"))
                && crate::util::ends_with_ignore_case(&low, ".xml"))
                || (top == "Localization" && crate::util::ends_with_ignore_case(&low, ".xml"))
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
        let dest = if top.is_empty() {
            PathBuf::from(&rel_s)
        } else {
            PathBuf::from(top).join(&rel_s)
        };
        let key = dest
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !files.contains_key(&key) {
            file_order.push(key.clone());
        }
        files.entry(key).or_default().push(FileSrc {
            mod_index: mi,
            dest,
            size,
            kind,
        });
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
                        .to_ascii_lowercase(),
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

/// Emit one variant's parts as copies (renamed under
/// `rename_base` for keep-all, part suffixes following the base).
fn emit_parts(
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
        count_file(&mut r.stats, &dest);
        copies.push(src.to_copy(dest));
    }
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
}

impl LooseUnit<'_> {
    /// Parts of the first (merge-order) distinct variant.
    fn first_parts(&self) -> &[(String, FileSrc)] {
        &self.groups[0].1[0].1
    }
}

/// Cross-unit state for resolving loose-file units: the reserved
/// dest names keep-all must not reuse, the vanilla `.adb` cache
/// (game paks are not rescanned for every unit) and the strategy
/// collision counters the summary warnings report.
struct LooseMerge<'a, S: std::hash::BuildHasher> {
    mods: &'a [&'a ModData],
    game_dir: &'a str,
    choices: &'a HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    reserved: HashSet<String>,
    vanilla_cache: HashMap<String, Option<AnimDb>>,
    n_whatever: usize,
    n_keep_all: usize,
    n_sum_by: usize,
}

impl<S: std::hash::BuildHasher> LooseMerge<'_, S> {
    /// Resolve every unit in first-seen order, then report the
    /// strategy collision totals.
    fn resolve_units(
        &mut self,
        r: &mut Run,
        copies: &mut Vec<LooseCopy>,
        unit_order: &[String],
        units: &HashMap<String, Vec<LooseVariant>>,
    ) {
        for unit_key in unit_order {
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
        let dest_s = base_dest.to_string_lossy().replace('\\', "/");
        let is_dds_set = first_variant.len() > 1
            || variants.iter().any(|(_, parts)| parts.len() > 1)
            || dds_part_suffix(&first_variant[0].1.dest).is_some_and(|suf| !suf.is_empty());
        let unit = LooseUnit {
            key: unit_key,
            variants,
            groups,
            base_dest,
            dest_s,
            is_dds_set,
        };
        if unit.groups.len() == 1 {
            self.emit_identical_unit(r, copies, &unit);
            return;
        }
        let ckey = ConflictKey::File(unit.key.to_owned());
        let strategy = match self.choices.get(&ckey) {
            Some(Choice::Loose(s)) => *s,
            _ => self.loose,
        };
        if let Some(Choice::Mod(want)) = self.choices.get(&ckey)
            && let Some((_, parts)) = unit.variants.iter().find(|(m, _)| m == want)
        {
            emit_parts(r, copies, parts, None);
            return;
        }
        if self.try_smart_adb_merge(r, copies, &unit, strategy) {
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
                });
            }
        }
        emit_parts(r, copies, unit.first_parts(), None);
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
        r.adb_diffs.push(diff);
        r.loose_notes.push(format!(
        "adb smart merge: {dest_s} <- {} ({n_groups} groups, {n_fragments} fragments, {n_blends} blends, {auto} auto-merged vs vanilla, {conflicted} conflict(s), {picked} picked, {n_deletions} deletion(s)/absence(s))",
        dbs.iter()
            .map(|(mi, _)| self.mods[*mi].id.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    ));
        count_file(&mut r.stats, &unit.base_dest);
        copies.push(LooseCopy::generated(
            unit.base_dest.clone(),
            merged.serialize().into_bytes(),
        ));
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
        match strategy {
            LooseStrategy::Manual => {
                r.conflicts.push(Conflict {
                    key: ckey,
                    title: dest_s.clone(),
                    context: if is_dds_set {
                        "split-DDS texture (whole set)".into()
                    } else {
                        "loose file".into()
                    },
                    candidates: groups
                        .iter()
                        .map(|g| Candidate {
                            mod_index: g.1[0].0,
                            value: variant_label(&g.1[0].1),
                        })
                        .collect(),
                    editable: false,
                });
                emit_parts(r, copies, unit.first_parts(), None);
            }
            LooseStrategy::Whatever => {
                let winner = &groups.last().expect("groups non-empty").1[0];
                self.n_whatever += 1;
                r.loose_notes.push(format!(
                    "whatever: {dest_s} <- {} (last in merge order; {} version(s) overwritten)",
                    self.mods[winner.0].id,
                    groups.len() - 1
                ));
                emit_parts(r, copies, &winner.1, None);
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
            count_file(&mut r.stats, &unit.base_dest);
            copies.push(LooseCopy::generated(
                unit.base_dest.clone(),
                sum_by_content(&unit.base_dest, &parts),
            ));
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
            let base =
                unique_keep_all_base(&unit.base_dest, &self.mods[*mi].id, parts, &self.reserved);
            for (suffix, _) in parts {
                self.reserved.insert(
                    format!("{}{}", base.to_string_lossy().replace('\\', "/"), suffix)
                        .to_ascii_lowercase(),
                );
            }
            r.loose_notes.push(format!(
                "keep-all: {dest_s} ({}) -> {}{}",
                self.mods[*mi].id,
                base.to_string_lossy().replace('\\', "/"),
                if parts.len() > 1 {
                    format!(" (+{} parts)", parts.len() - 1)
                } else {
                    String::new()
                }
            ));
            emit_parts(r, copies, parts, Some(&base));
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
    reserved: &HashSet<String>,
) -> PathBuf {
    let mut base = keep_all_dest(base_dest, modid);
    let mut n = 2;
    let collides = |base: &PathBuf, reserved: &HashSet<String>| {
        parts.iter().any(|(suffix, _)| {
            reserved.contains(
                &format!("{}{}", base.to_string_lossy().replace('\\', "/"), suffix)
                    .to_ascii_lowercase(),
            )
        })
    };
    while collides(&base, reserved) {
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

/// Vanilla (base-game) copy of a merged `.adb` destination,
/// for the 3-way merge: loose file under `<game>/Data/` first,
/// then the game paks (animation-named paks first, so the
/// common case does not scan every pak's directory). `None`
/// when the game folder/Data is unknown or the file is not in
/// vanilla — the merge then degrades to the 2-way pick.
fn vanilla_adb(game_dir: &str, dest_s: &str) -> Option<AnimDb> {
    if game_dir.trim().is_empty() {
        return None;
    }
    // Only Data/ destinations have a vanilla counterpart;
    // a mod-root or Localization .adb must not false-match
    // a same-named Data entry.
    let inner = dest_s
        .strip_prefix("Data/")
        .or_else(|| dest_s.strip_prefix("data/"))?;
    let data = crate::paths::data_dir(game_dir);
    if let Ok(bytes) = std::fs::read(data.join(inner))
        && let Some(db) = AnimDb::parse(&bytes)
    {
        return Some(db);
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
        (!name.contains("anim"), name)
    });
    for pak in paks {
        if let Ok(Some(bytes)) = crate::pak::read_entry(&pak, inner)
            && let Some(db) = AnimDb::parse(&bytes)
        {
            return Some(db);
        }
    }
    None
}

// ── Smart .adb merge ─────────────────────────────────────────────────────
//
// Several mods shipping the same Mannequin database (the common
// case: each tweaked a few fragments of the vanilla file) used
// to be one whole-file conflict. Instead merge keyed: fragment
// groups by id, fragments by GUID, blends by (from, to),
// variants by (from, to, fromFrag), SubADBs by File, attributes
// by name. Identical entries dedupe, entries only one mod has
// union in, differing entries with the same key become
// per-entry conflicts — never a silent drop. Unknown sections
// and children union (identical deduped, differing kept both).
// An unparseable .adb falls back to the whole-file conflict.

use crate::adb::{
    AnimDb, AnimDbSection, BlendVariant, Fragment, FragmentBlend, FragmentGroup,
    FragmentGroupChild, Layer, SubAdb,
};

/// Attribute sets per source mod: (mod index, attrs).
type AttrSets = Vec<(usize, Vec<(String, Option<String>)>)>;
/// Entries of one kind per source mod: (mod index, entries).
type PerMod<'a, T> = Vec<(usize, Vec<&'a T>)>;

/// Vanilla participates in the merge as a pseudo-mod with
/// this index: it is the base every side is compared against,
/// never a candidate. Entries only vanilla has union in (the
/// merged file is vanilla + the mods' real changes), entries
/// identical to vanilla never conflict, a change only one mod
/// made auto-takes, and distinct changes from several mods
/// conflict. Absence in a mod is *not* a deletion — mods are
/// often full copies based on an older game version, so a
/// fragment one mod lacks and another kept unchanged stays.
const VANILLA: usize = usize::MAX;

struct AdbMerge<'a, S: std::hash::BuildHasher> {
    dest_key: &'a str,
    dest_s: &'a str,
    choices: &'a HashMap<ConflictKey, Choice, S>,
    conflicts: Vec<Conflict>,
    entries: Vec<AdbEntryDiff>,
    deletions: Vec<AdbDeletion>,
    /// Mods shipping this file (absence scope for whole
    /// groups/blends/SubADBs).
    file_mods: Vec<usize>,
    /// Mods that have the current fragment container
    /// (absence scope while `merge_fragments` picks).
    absent_scope: Vec<usize>,
    agreed: usize,
    vanilla_found: bool,
}

impl<S: std::hash::BuildHasher> AdbMerge<'_, S> {
    /// Record every mod in `scope` that lacks `title`
    /// (present in `present`, vanilla included as
    /// [`VANILLA`]) as an explicit absence with reason.
    fn note_absent(&mut self, title: &str, present: &[usize], scope: &[usize]) {
        let in_vanilla = present.contains(&VANILLA);
        let present_in: Vec<usize> = present
            .iter()
            .copied()
            .filter(|mi| *mi != VANILLA)
            .collect();
        for mi in scope {
            if !present.contains(mi) {
                self.deletions.push(AdbDeletion {
                    title: title.to_owned(),
                    mod_index: *mi,
                    kind: AdbDeletionKind::Absent {
                        in_vanilla,
                        present_in: present_in.clone(),
                    },
                    merged_deleted: false,
                });
            }
        }
    }

    /// 3-way pick over `vals` (mod, value, summary), where a
    /// [`VANILLA`] side, when present, is the base: identical
    /// values pass, a recorded choice wins, one distinct
    /// change vs vanilla auto-takes, several distinct changes
    /// (or no vanilla) conflict and the first mod value stands
    /// in (build refuses while conflicts remain). Differing
    /// entries are recorded for the side-by-side diff view.
    fn pick<T: Clone + PartialEq>(
        &mut self,
        subkey: &str,
        title: &str,
        vals: &[(usize, T, String)],
    ) -> T {
        let mods: Vec<&(usize, T, String)> =
            vals.iter().filter(|(m, _, _)| *m != VANILLA).collect();
        let vanilla = vals.iter().find(|(m, _, _)| *m == VANILLA);
        // Explicit absence records for container mods that
        // lack this entry, even when present mods agree.
        if !self.absent_scope.is_empty() {
            let present: Vec<usize> = vals.iter().map(|(m, _, _)| *m).collect();
            let scope = self.absent_scope.clone();
            self.note_absent(title, &present, &scope);
        }
        let first = mods
            .first()
            .map_or_else(|| vals[0].1.clone(), |v| v.1.clone());
        if mods.iter().all(|(_, v, _)| *v == first) {
            self.agreed += 1;
            return first;
        }
        let key = ConflictKey::Adb(format!("{}|{subkey}", self.dest_key));
        let sides: Vec<AdbSide> = mods
            .iter()
            .map(|(m, v, summary)| AdbSide {
                mod_index: *m,
                summary: summary.clone(),
                change: match vanilla {
                    None if !self.vanilla_found => AdbChange::Unknown,
                    None => AdbChange::Added,
                    Some((_, base, _)) if *v == *base => AdbChange::Unchanged,
                    Some(_) => AdbChange::Changed,
                },
            })
            .collect();
        let record = |status: AdbEntryStatus| AdbEntryDiff {
            key: key.clone(),
            title: title.to_owned(),
            status,
            vanilla: vanilla.map(|(_, _, summary)| summary.clone()),
            sides: sides.clone(),
        };
        if let Some(Choice::Mod(want)) = self.choices.get(&key)
            && let Some((_, v, _)) = mods.iter().find(|(m, _, _)| m == want)
        {
            self.entries.push(record(AdbEntryStatus::AutoTaken(*want)));
            return v.clone();
        }
        // Distinct values that differ from vanilla: exactly
        // one means a single real change to auto-take, however
        // many mods carry it or kept the vanilla entry.
        if let Some((_, base, _)) = vanilla {
            let mut changed: Vec<&(usize, T, String)> = Vec::new();
            for v in &mods {
                if v.1 != *base && !changed.iter().any(|c| c.1 == v.1) {
                    changed.push(v);
                }
            }
            if changed.len() == 1 {
                let (winner, value, _) = changed[0];
                self.entries
                    .push(record(AdbEntryStatus::AutoTaken(*winner)));
                return value.clone();
            }
        }
        self.entries.push(record(AdbEntryStatus::Conflict));
        self.conflicts.push(Conflict {
            key,
            title: title.to_owned(),
            context: format!("{} (smart .adb merge)", self.dest_s),
            candidates: mods
                .iter()
                .map(|(m, _, summary)| Candidate {
                    mod_index: *m,
                    value: summary.clone(),
                })
                .collect(),
            editable: false,
        });
        first
    }

    /// Merge attribute sets by name, 3-way like [`Self::pick`]:
    /// absence is a value here (an attribute one mod removed
    /// and another kept at the vanilla value auto-removes;
    /// without vanilla, absence unions in as before).
    fn attrs(
        &mut self,
        subkey: &str,
        title: &str,
        per_mod: &AttrSets,
    ) -> Vec<(String, Option<String>)> {
        let mut order: Vec<String> = Vec::new();
        for (_, attrs) in per_mod {
            for (name, _) in attrs {
                if !order.contains(name) {
                    order.push(name.clone());
                }
            }
        }
        // One row per source (vanilla included), first wins
        // when a mod carries the parent entry twice.
        let mut sources: Vec<usize> = Vec::new();
        for (mi, _) in per_mod {
            if !sources.contains(mi) {
                sources.push(*mi);
            }
        }
        let has_vanilla = sources.contains(&VANILLA);
        let mut out = Vec::new();
        for name in order {
            let vals: Vec<(usize, Option<String>, String)> = sources
                .iter()
                .map(|mi| {
                    let value = per_mod
                        .iter()
                        .find(|(m, _)| m == mi)
                        .and_then(|(_, attrs)| {
                            attrs
                                .iter()
                                .find(|(n, _)| *n == name)
                                .map(|(_, v)| v.clone())
                        })
                        .flatten();
                    let summary = value.clone().unwrap_or_else(|| "(absent)".to_owned());
                    (*mi, value, summary)
                })
                .collect();
            let present: Vec<&(usize, Option<String>, String)> = vals
                .iter()
                .filter(|(m, v, _)| *m != VANILLA && v.is_some())
                .collect();
            let value = if present.len() <= 1 && !has_vanilla {
                // No vanilla base: union, as before.
                present.first().and_then(|v| v.1.clone())
            } else {
                // Mark removals in the diff sides.
                let picked = self.pick(
                    &format!("{subkey}@{name}"),
                    &format!("{title} @{name}"),
                    &vals,
                );
                if let Some(entry) = self.entries.last_mut()
                    && entry.title == format!("{title} @{name}")
                {
                    for side in &mut entry.sides {
                        if side.summary == "(absent)" && side.change == AdbChange::Changed {
                            side.change = AdbChange::Removed;
                        }
                    }
                }
                picked
            };
            // Every attribute deletion/absence explicit:
            // removed vs vanilla, or absent while another
            // mod (or vanilla) carries it.
            let vanilla_value = vals
                .iter()
                .find(|(m, _, _)| *m == VANILLA)
                .and_then(|(_, v, _)| v.clone());
            let present_in: Vec<usize> = present.iter().map(|(m, _, _)| *m).collect();
            for (mi, v, _) in &vals {
                if *mi == VANILLA || v.is_some() {
                    continue;
                }
                let kind = match &vanilla_value {
                    Some(vanilla_value) => AdbDeletionKind::AttributeRemoved {
                        vanilla_value: vanilla_value.clone(),
                    },
                    None if !present_in.is_empty() => AdbDeletionKind::Absent {
                        in_vanilla: false,
                        present_in: present_in.clone(),
                    },
                    None => continue,
                };
                self.deletions.push(AdbDeletion {
                    title: format!("{title} @{name}"),
                    mod_index: *mi,
                    merged_deleted: matches!(kind, AdbDeletionKind::AttributeRemoved { .. })
                        && value.is_none(),
                    kind,
                });
            }
            out.push((name, value));
        }
        out
    }
}

fn attr_set(
    known: &[(&str, &Option<String>)],
    extra: &[(String, String)],
) -> Vec<(String, Option<String>)> {
    known
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_ref()
                .map(|v| ((*name).to_owned(), Some(v.clone())))
        })
        .chain(extra.iter().map(|(n, v)| (n.clone(), Some(v.clone()))))
        .collect()
}

/// Split a merged attribute set back into known slots + extras.
fn split_attrs(
    merged: Vec<(String, Option<String>)>,
    known: &mut [(&str, &mut Option<String>)],
    extra: &mut Vec<(String, String)>,
) {
    for (name, value) in merged {
        match known.iter_mut().find(|(known_name, _)| *known_name == name) {
            Some((_, slot)) => **slot = value,
            None => {
                if let Some(value) = value {
                    extra.push((name, value));
                }
            }
        }
    }
}

fn fragment_key(fragment: &Fragment) -> String {
    match &fragment.guid {
        Some(guid) if !guid.trim().is_empty() => format!("guid:{}", guid.trim()),
        _ => format!(
            "noguid:{}|{}",
            fragment.tags.as_deref().unwrap_or_default(),
            fragment.frag_tags.as_deref().unwrap_or_default()
        ),
    }
}

/// Token summary of a fragment for conflict candidates and
/// the side-by-side diff (` · `-joined; the UI highlights
/// tokens that differ from vanilla). Capped so a huge
/// fragment cannot flood the merge page.
fn fragment_summary(fragment: &Fragment) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut attr = |name: &str, value: &Option<String>| {
        if let Some(value) = value {
            parts.push(format!("{name}={value}"));
        }
    };
    attr("Tags", &fragment.tags);
    attr("FragTags", &fragment.frag_tags);
    attr("BlendOutDuration", &fragment.blend_out_duration);
    attr("selectTime", &fragment.select_time);
    attr("startTime", &fragment.start_time);
    attr("enterTime", &fragment.enter_time);
    for (name, value) in &fragment.extra_attrs {
        parts.push(format!("{name}={value}"));
    }
    for layer in &fragment.layers {
        match layer {
            Layer::Anim(layer) => {
                for entry in &layer.entries {
                    match entry {
                        crate::adb::AnimEntry::Animation(animation) => {
                            let mut token = animation.name.clone();
                            if let Some(flags) = &animation.flags {
                                token.push_str(" flags=");
                                token.push_str(flags);
                            }
                            for (name, value) in &animation.extra_attrs {
                                token.push(' ');
                                token.push_str(name);
                                token.push('=');
                                token.push_str(value);
                            }
                            parts.push(token);
                        }
                        crate::adb::AnimEntry::Blend(blend) => {
                            parts.push(blend_summary(blend));
                        }
                        crate::adb::AnimEntry::Unknown(_) => {}
                    }
                }
            }
            Layer::Proc(layer) => {
                for entry in &layer.entries {
                    match entry {
                        crate::adb::ProcEntry::Procedural(procedural)
                            if !procedural.kind.is_empty() =>
                        {
                            let params: Vec<String> = procedural
                                .params
                                .iter()
                                .map(|param| {
                                    param.value.as_ref().map_or_else(
                                        || param.name.clone(),
                                        |v| format!("{}={v}", param.name),
                                    )
                                })
                                .collect();
                            if params.is_empty() {
                                parts.push(format!("proc:{}", procedural.kind));
                            } else {
                                parts.push(format!(
                                    "proc:{}({})",
                                    procedural.kind,
                                    params.join(", ")
                                ));
                            }
                        }
                        crate::adb::ProcEntry::Blend(blend) => {
                            parts.push(blend_summary(blend));
                        }
                        _ => {}
                    }
                }
            }
            Layer::Unknown(_) => {}
        }
    }
    if parts.is_empty() {
        return "(empty fragment)".to_owned();
    }
    const MAX_TOKENS: usize = 14;
    if parts.len() > MAX_TOKENS {
        let extra = parts.len() - MAX_TOKENS;
        parts.truncate(MAX_TOKENS);
        parts.push(format!("+{extra} more"));
    }
    parts.join(" · ")
}

fn blend_summary(blend: &crate::adb::BlendTiming) -> String {
    let mut token = "blend".to_owned();
    for (name, value) in [
        ("ExitTime", &blend.exit_time),
        ("StartTime", &blend.start_time),
        ("Duration", &blend.duration),
        ("terminal", &blend.terminal),
    ] {
        if let Some(value) = value {
            token.push(' ');
            token.push_str(name);
            token.push('=');
            token.push_str(value);
        }
    }
    token
}

/// Keyed fragment merge for one container (group or variant).
/// Duplicate keys within one mod keep occurrence order
/// (`key#1`, `key#2`, …) so nothing is dropped.
fn merge_fragments<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    subkey: &str,
    title: &str,
    per_mod: &PerMod<'_, Fragment>,
) -> Vec<Fragment> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, Vec<(usize, Fragment, String)>> = HashMap::new();
    for (mi, fragments) in per_mod {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for fragment in fragments {
            let base = fragment_key(fragment);
            let occurrence = seen.entry(base.clone()).or_default();
            let key = if *occurrence == 0 {
                base
            } else {
                format!("{base}#{occurrence}")
            };
            *occurrence += 1;
            if !by_key.contains_key(&key) {
                order.push(key.clone());
            }
            by_key.entry(key).or_default().push((
                *mi,
                (*fragment).clone(),
                fragment_summary(fragment),
            ));
        }
    }
    // Absence scope: mods that have this container at all.
    // A mod lacking the whole group/blend is recorded once
    // at that level instead of per fragment.
    ctx.absent_scope = per_mod
        .iter()
        .map(|(mi, _)| *mi)
        .filter(|mi| *mi != VANILLA)
        .collect();
    let out = order
        .into_iter()
        .map(|key| {
            let vals = by_key.remove(&key).expect("key from order");
            ctx.pick(
                &format!("{subkey}|{key}"),
                &format!("{title} fragment {key}"),
                &vals,
            )
        })
        .collect();
    ctx.absent_scope.clear();
    out
}

fn union_unknown(
    per_mod: impl Iterator<Item = Vec<crate::xml::XmlNode>>,
) -> Vec<crate::xml::XmlNode> {
    let mut out: Vec<crate::xml::XmlNode> = Vec::new();
    for nodes in per_mod {
        for node in nodes {
            if !out.contains(&node) {
                out.push(node);
            }
        }
    }
    out
}

fn merge_group<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    id: &str,
    per_mod: &PerMod<'_, FragmentGroup>,
) -> FragmentGroup {
    let attr_sets: AttrSets = per_mod
        .iter()
        .flat_map(|(mi, groups)| {
            groups
                .iter()
                .map(move |g| (*mi, attr_set(&[], &g.extra_attrs)))
        })
        .collect();
    let merged_attrs = ctx.attrs(&format!("group:{id}"), &format!("Group {id}"), &attr_sets);
    let fragments: PerMod<'_, Fragment> = per_mod
        .iter()
        .map(|(mi, groups)| {
            (
                *mi,
                groups
                    .iter()
                    .flat_map(|g| &g.children)
                    .filter_map(|child| match child {
                        FragmentGroupChild::Fragment(fragment) => Some(fragment),
                        FragmentGroupChild::Unknown(_) => None,
                    })
                    .collect(),
            )
        })
        .collect();
    let mut children: Vec<FragmentGroupChild> = merge_fragments(
        ctx,
        &format!("group:{id}"),
        &format!("Group {id}"),
        &fragments,
    )
    .into_iter()
    .map(FragmentGroupChild::Fragment)
    .collect();
    children.extend(
        union_unknown(per_mod.iter().map(|(_, groups)| {
            groups
                .iter()
                .flat_map(|g| &g.children)
                .filter_map(|child| match child {
                    FragmentGroupChild::Unknown(node) => Some(node.clone()),
                    FragmentGroupChild::Fragment(_) => None,
                })
                .collect()
        }))
        .into_iter()
        .map(FragmentGroupChild::Unknown),
    );
    let mut group = FragmentGroup {
        id: id.to_owned(),
        extra_attrs: Vec::new(),
        children,
    };
    split_attrs(merged_attrs, &mut [], &mut group.extra_attrs);
    group
}

fn merge_variant<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    subkey: &str,
    title: &str,
    per_mod: &PerMod<'_, BlendVariant>,
) -> BlendVariant {
    let first = per_mod[0].1[0];
    let attr_sets: AttrSets = per_mod
        .iter()
        .flat_map(|(mi, variants)| {
            variants
                .iter()
                .map(move |v| (*mi, attr_set(&[], &v.extra_attrs)))
        })
        .collect();
    let merged_attrs = ctx.attrs(subkey, title, &attr_sets);
    let fragments: PerMod<'_, Fragment> = per_mod
        .iter()
        .map(|(mi, variants)| (*mi, variants.iter().flat_map(|v| &v.fragments).collect()))
        .collect();
    let mut variant = BlendVariant {
        from: first.from.clone(),
        to: first.to.clone(),
        from_frag: first.from_frag.clone(),
        extra_attrs: Vec::new(),
        fragments: merge_fragments(ctx, subkey, title, &fragments),
        extra_children: union_unknown(per_mod.iter().map(|(_, variants)| {
            variants
                .iter()
                .flat_map(|v| &v.extra_children)
                .cloned()
                .collect()
        })),
    };
    split_attrs(merged_attrs, &mut [], &mut variant.extra_attrs);
    variant
}

fn merge_blend<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    per_mod: &PerMod<'_, FragmentBlend>,
) -> FragmentBlend {
    let first = per_mod[0].1[0];
    let subkey = format!("blend:{}>{}", first.from, first.to);
    let title = format!("Blend {} → {}", first.from, first.to);
    let attr_sets: AttrSets = per_mod
        .iter()
        .flat_map(|(mi, blends)| {
            blends
                .iter()
                .map(move |b| (*mi, attr_set(&[], &b.extra_attrs)))
        })
        .collect();
    let merged_attrs = ctx.attrs(&subkey, &title, &attr_sets);
    // Variants keyed (from, to, fromFrag), occurrence-suffixed
    // within one mod like fragments.
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, PerMod<'_, BlendVariant>> = HashMap::new();
    for (mi, blends) in per_mod {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for variant in blends.iter().flat_map(|b| &b.variants) {
            let base = format!(
                "{}>{}>{}",
                variant.from,
                variant.to,
                variant.from_frag.as_deref().unwrap_or_default()
            );
            let occurrence = seen.entry(base.clone()).or_default();
            let key = if *occurrence == 0 {
                base
            } else {
                format!("{base}#{occurrence}")
            };
            *occurrence += 1;
            if !by_key.contains_key(&key) {
                order.push(key.clone());
            }
            let entry = by_key.entry(key).or_default();
            match entry.iter_mut().find(|(m, _)| m == mi) {
                Some((_, variants)) => variants.push(variant),
                None => entry.push((*mi, vec![variant])),
            }
        }
    }
    let blend_scope: Vec<usize> = per_mod
        .iter()
        .map(|(mi, _)| *mi)
        .filter(|mi| *mi != VANILLA)
        .collect();
    let variants = order
        .into_iter()
        .map(|key| {
            let vals = by_key.remove(&key).expect("key from order");
            let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
            ctx.note_absent(&format!("{title} variant {key}"), &present, &blend_scope);
            merge_variant(
                ctx,
                &format!("{subkey}|variant:{key}"),
                &format!("{title} variant {key}"),
                &vals,
            )
        })
        .collect();
    let mut blend = FragmentBlend {
        from: first.from.clone(),
        to: first.to.clone(),
        extra_attrs: Vec::new(),
        variants,
        extra_children: union_unknown(per_mod.iter().map(|(_, blends)| {
            blends
                .iter()
                .flat_map(|b| &b.extra_children)
                .cloned()
                .collect()
        })),
    };
    split_attrs(merged_attrs, &mut [], &mut blend.extra_attrs);
    blend
}

fn merge_sub_adb<S: std::hash::BuildHasher>(
    ctx: &mut AdbMerge<'_, S>,
    per_mod: &PerMod<'_, SubAdb>,
) -> SubAdb {
    let first = per_mod[0].1[0];
    let file = first.file.clone().unwrap_or_default();
    let attr_sets: AttrSets = per_mod
        .iter()
        .flat_map(|(mi, subs)| {
            subs.iter().map(move |sub| {
                (
                    *mi,
                    attr_set(&[("Optional", &sub.optional)], &sub.extra_attrs),
                )
            })
        })
        .collect();
    let merged_attrs = ctx.attrs(
        &format!("subadb:{file}"),
        &format!("SubADB {file}"),
        &attr_sets,
    );
    let mut fragment_ids: Vec<String> = Vec::new();
    for (_, subs) in per_mod {
        for id in subs.iter().flat_map(|sub| &sub.fragment_ids) {
            if !fragment_ids.contains(id) {
                fragment_ids.push(id.clone());
            }
        }
    }
    let mut sub = SubAdb {
        file: first.file.clone(),
        optional: None,
        extra_attrs: Vec::new(),
        fragment_ids,
        extra_children: union_unknown(per_mod.iter().map(|(_, subs)| {
            subs.iter()
                .flat_map(|sub| &sub.extra_children)
                .cloned()
                .collect()
        })),
    };
    split_attrs(
        merged_attrs,
        &mut [("Optional", &mut sub.optional)],
        &mut sub.extra_attrs,
    );
    sub
}

/// Merge parsed databases; returns the merged document plus
/// (groups, fragments, blends) counts for the provenance note.
fn merge_adb<S: std::hash::BuildHasher>(
    dest_key: &str,
    dest_s: &str,
    dbs: &[(usize, AnimDb)],
    vanilla: Option<&AnimDb>,
    choices: &HashMap<ConflictKey, Choice, S>,
    conflicts: &mut Vec<Conflict>,
) -> (AnimDb, usize, usize, usize, AdbFileDiff) {
    // Vanilla first, as the base pseudo-mod (see VANILLA):
    // section/group order follows vanilla, mod additions
    // append, vanilla-only entries union in.
    let mut all_dbs: Vec<(usize, &AnimDb)> = Vec::with_capacity(dbs.len() + 1);
    if let Some(vanilla) = vanilla {
        all_dbs.push((VANILLA, vanilla));
    }
    all_dbs.extend(dbs.iter().map(|(mi, db)| (*mi, db)));
    let dbs = &all_dbs;
    let mut ctx = AdbMerge {
        dest_key,
        dest_s,
        choices,
        conflicts: Vec::new(),
        entries: Vec::new(),
        deletions: Vec::new(),
        file_mods: dbs
            .iter()
            .map(|(mi, _)| *mi)
            .filter(|mi| *mi != VANILLA)
            .collect(),
        absent_scope: Vec::new(),
        agreed: 0,
        vanilla_found: vanilla.is_some(),
    };
    // Root attributes.
    let root_sets: AttrSets = dbs
        .iter()
        .map(|(mi, db)| {
            (
                *mi,
                attr_set(
                    &[("FragDef", &db.frag_def), ("TagDef", &db.tag_def)],
                    &db.extra_attrs,
                ),
            )
        })
        .collect();
    let root_attrs = ctx.attrs("root", "AnimDB", &root_sets);
    let mut out = AnimDb::default();
    split_attrs(
        root_attrs,
        &mut [("FragDef", &mut out.frag_def), ("TagDef", &mut out.tag_def)],
        &mut out.extra_attrs,
    );

    // Section slots in first-appearance order; unknown
    // sections dedupe when identical, differing ones each
    // keep their slot (never dropped).
    #[derive(PartialEq)]
    enum Slot {
        Fragments,
        Blends,
        Subs,
        Unknown(crate::xml::XmlNode),
    }
    let mut slots: Vec<Slot> = Vec::new();
    for (_, db) in dbs {
        for section in &db.sections {
            let slot = match section {
                AnimDbSection::FragmentList(_) => Slot::Fragments,
                AnimDbSection::FragmentBlendList(_) => Slot::Blends,
                AnimDbSection::SubAdbs(_) => Slot::Subs,
                AnimDbSection::Unknown(node) => Slot::Unknown(node.clone()),
            };
            if !slots.contains(&slot) {
                slots.push(slot);
            }
        }
    }

    let (mut n_groups, mut n_fragments, mut n_blends) = (0usize, 0usize, 0usize);
    for slot in slots {
        match slot {
            Slot::Unknown(node) => out.sections.push(AnimDbSection::Unknown(node)),
            Slot::Fragments => {
                let lists: Vec<(usize, Vec<&crate::adb::FragmentList>)> = dbs
                    .iter()
                    .map(|(mi, db)| {
                        (
                            *mi,
                            db.sections
                                .iter()
                                .filter_map(|section| match section {
                                    AnimDbSection::FragmentList(list) => Some(list),
                                    _ => None,
                                })
                                .collect(),
                        )
                    })
                    .collect();
                let attr_sets: AttrSets = lists
                    .iter()
                    .flat_map(|(mi, lists)| {
                        lists
                            .iter()
                            .map(move |list| (*mi, attr_set(&[], &list.extra_attrs)))
                    })
                    .collect();
                let merged_attrs = ctx.attrs("fragmentlist", "FragmentList", &attr_sets);
                let mut order: Vec<String> = Vec::new();
                let mut by_id: HashMap<String, PerMod<'_, FragmentGroup>> = HashMap::new();
                for (mi, lists) in &lists {
                    for group in lists.iter().flat_map(|list| &list.groups) {
                        if !by_id.contains_key(&group.id) {
                            order.push(group.id.clone());
                        }
                        let entry = by_id.entry(group.id.clone()).or_default();
                        match entry.iter_mut().find(|(m, _)| m == mi) {
                            Some((_, groups)) => groups.push(group),
                            None => entry.push((*mi, vec![group])),
                        }
                    }
                }
                let mut list = crate::adb::FragmentList::default();
                split_attrs(merged_attrs, &mut [], &mut list.extra_attrs);
                for id in order {
                    let vals = by_id.remove(&id).expect("id from order");
                    let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
                    let scope = ctx.file_mods.clone();
                    ctx.note_absent(&format!("Group {id}"), &present, &scope);
                    let group = merge_group(&mut ctx, &id, &vals);
                    n_groups += 1;
                    n_fragments += group
                        .children
                        .iter()
                        .filter(|child| matches!(child, FragmentGroupChild::Fragment(_)))
                        .count();
                    list.groups.push(group);
                }
                out.sections.push(AnimDbSection::FragmentList(list));
            }
            Slot::Blends => {
                let lists: Vec<(usize, Vec<&crate::adb::FragmentBlendList>)> = dbs
                    .iter()
                    .map(|(mi, db)| {
                        (
                            *mi,
                            db.sections
                                .iter()
                                .filter_map(|section| match section {
                                    AnimDbSection::FragmentBlendList(list) => Some(list),
                                    _ => None,
                                })
                                .collect(),
                        )
                    })
                    .collect();
                let attr_sets: AttrSets = lists
                    .iter()
                    .flat_map(|(mi, lists)| {
                        lists
                            .iter()
                            .map(move |list| (*mi, attr_set(&[], &list.extra_attrs)))
                    })
                    .collect();
                let merged_attrs = ctx.attrs("fragmentblendlist", "FragmentBlendList", &attr_sets);
                let mut order: Vec<String> = Vec::new();
                let mut by_key: HashMap<String, PerMod<'_, FragmentBlend>> = HashMap::new();
                for (mi, lists) in &lists {
                    let mut seen: HashMap<String, usize> = HashMap::new();
                    for blend in lists.iter().flat_map(|list| &list.blends) {
                        let base = format!("{}>{}", blend.from, blend.to);
                        let occurrence = seen.entry(base.clone()).or_default();
                        let key = if *occurrence == 0 {
                            base
                        } else {
                            format!("{base}#{occurrence}")
                        };
                        *occurrence += 1;
                        if !by_key.contains_key(&key) {
                            order.push(key.clone());
                        }
                        let entry = by_key.entry(key).or_default();
                        match entry.iter_mut().find(|(m, _)| m == mi) {
                            Some((_, blends)) => blends.push(blend),
                            None => entry.push((*mi, vec![blend])),
                        }
                    }
                }
                let mut list = crate::adb::FragmentBlendList::default();
                split_attrs(merged_attrs, &mut [], &mut list.extra_attrs);
                for key in order {
                    let vals = by_key.remove(&key).expect("key from order");
                    let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
                    let scope = ctx.file_mods.clone();
                    let first = vals[0].1[0];
                    ctx.note_absent(
                        &format!("Blend {} \u{2192} {}", first.from, first.to),
                        &present,
                        &scope,
                    );
                    let blend = merge_blend(&mut ctx, &vals);
                    n_blends += 1;
                    n_fragments += blend
                        .variants
                        .iter()
                        .map(|variant| variant.fragments.len())
                        .sum::<usize>();
                    list.blends.push(blend);
                }
                list.extra_children = union_unknown(lists.iter().map(|(_, lists)| {
                    lists
                        .iter()
                        .flat_map(|list| &list.extra_children)
                        .cloned()
                        .collect()
                }));
                out.sections.push(AnimDbSection::FragmentBlendList(list));
            }
            Slot::Subs => {
                let lists: Vec<(usize, Vec<&crate::adb::SubAdbs>)> = dbs
                    .iter()
                    .map(|(mi, db)| {
                        (
                            *mi,
                            db.sections
                                .iter()
                                .filter_map(|section| match section {
                                    AnimDbSection::SubAdbs(list) => Some(list),
                                    _ => None,
                                })
                                .collect(),
                        )
                    })
                    .collect();
                let attr_sets: AttrSets = lists
                    .iter()
                    .flat_map(|(mi, lists)| {
                        lists
                            .iter()
                            .map(move |list| (*mi, attr_set(&[], &list.extra_attrs)))
                    })
                    .collect();
                let merged_attrs = ctx.attrs("subadbs", "SubADBs", &attr_sets);
                let mut order: Vec<String> = Vec::new();
                let mut by_file: HashMap<String, PerMod<'_, SubAdb>> = HashMap::new();
                for (mi, lists) in &lists {
                    for sub in lists.iter().flat_map(|list| &list.sub_dbs) {
                        let key = sub.file.clone().unwrap_or_default();
                        if !by_file.contains_key(&key) {
                            order.push(key.clone());
                        }
                        let entry = by_file.entry(key).or_default();
                        match entry.iter_mut().find(|(m, _)| m == mi) {
                            Some((_, subs)) => subs.push(sub),
                            None => entry.push((*mi, vec![sub])),
                        }
                    }
                }
                let mut list = crate::adb::SubAdbs::default();
                split_attrs(merged_attrs, &mut [], &mut list.extra_attrs);
                for key in order {
                    let vals = by_file.remove(&key).expect("key from order");
                    let present: Vec<usize> = vals.iter().map(|(mi, _)| *mi).collect();
                    let scope = ctx.file_mods.clone();
                    ctx.note_absent(&format!("SubADB {key}"), &present, &scope);
                    list.sub_dbs.push(merge_sub_adb(&mut ctx, &vals));
                }
                list.extra_children = union_unknown(lists.iter().map(|(_, lists)| {
                    lists
                        .iter()
                        .flat_map(|list| &list.extra_children)
                        .cloned()
                        .collect()
                }));
                out.sections.push(AnimDbSection::SubAdbs(list));
            }
        }
    }
    conflicts.append(&mut ctx.conflicts);
    // Duplicate parents (same group twice in one mod) can
    // record the same absence twice; list each once.
    let mut seen_deletions: HashSet<String> = HashSet::new();
    ctx.deletions.retain(|d| {
        seen_deletions.insert(format!(
            "{}|{}|{}|{:?}",
            d.title, d.mod_index, d.merged_deleted, d.kind
        ))
    });
    let diff = AdbFileDiff {
        dest: dest_s.to_owned(),
        vanilla_found: vanilla.is_some(),
        entries: ctx.entries,
        deletions: ctx.deletions,
        agreed: ctx.agreed,
        identical_to_vanilla: vanilla.is_some_and(|v| *v == out),
    };
    (out, n_groups, n_fragments, n_blends, diff)
}

fn base_output(mods: &[&ModData], meta: &MergeMeta) -> ModData {
    let names: Vec<String> = mods.iter().map(|m| mod_label(m)).collect();
    let mut out = ModData::new(
        &meta.id,
        &meta.name,
        &format!("Merged from: {}", names.join(", ")),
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

/// Analyze: what merges silently, what conflicts, what looks odd.
#[must_use]
pub fn plan(mods: &[&ModData], game_dir: &str) -> ModMergePlan {
    plan_with(mods, game_dir, LooseStrategy::default())
}

#[must_use]
pub fn plan_with(mods: &[&ModData], game_dir: &str, loose: LooseStrategy) -> ModMergePlan {
    let meta = MergeMeta {
        id: "merged".into(),
        name: "merged".into(),
        author: String::new(),
        version: "1.0".into(),
        created: String::new(),
    };
    let mut out = base_output(mods, &meta);
    let (r, _) = run(mods, game_dir, &HashMap::new(), loose, &mut out);
    let mut warnings = r.warnings;
    for m in mods.iter().filter(|m| {
        m.items.is_empty()
            && m.config.is_empty()
            && m.localizations.is_empty()
            && m.icons().is_empty()
    }) {
        warnings.push(format!(
            "'{}' has no loaded content (nothing to merge from it).",
            mod_label(m)
        ));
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
    ModMergePlan {
        conflicts: r.conflicts,
        adb_diffs: r.adb_diffs,
        warnings,
        stats: r.stats,
    }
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
    if mods.len() < 2 {
        return Err("Select at least two mods to merge.".into());
    }
    let mut out = base_output(mods, meta);
    let (r, copies) = run(mods, game_dir, choices, loose, &mut out);
    if let Some(e) = r.errors.first() {
        return Err(e.clone());
    }
    if !r.conflicts.is_empty() {
        return Err(format!(
            "{} conflict(s) still unresolved.",
            r.conflicts.len()
        ));
    }
    let mut provenance = format!(
        "Merged by ModForge on {} into '{}' ({}).\nSelection order (candidate/load order):\n",
        meta.created, meta.name, meta.id
    );
    for (i, m) in mods.iter().enumerate() {
        use std::fmt::Write as _;
        let _ = writeln!(
            provenance,
            "{}. {} ({}) version {}",
            i + 1,
            mod_label(m),
            m.id,
            m.mod_version
        );
    }
    {
        use std::fmt::Write as _;
        let _ = write!(
            provenance,
        "Result: {} items, {} config, {} text, {} icons, {} loose files, {} identical duplicates, {} duplicate ids.\n\
         Original mods were not modified. This file is ignored by the game.\n",
        r.stats.items,
        r.stats.config,
        r.stats.localization,
        r.stats.icons,
        r.stats.files,
        r.stats.identical,
            r.stats.duplicate_ids
        );
    }
    if loose != LooseStrategy::Manual || !r.loose_notes.is_empty() {
        use std::fmt::Write as _;
        let _ = writeln!(
            provenance,
            "Loose-file strategy: {} (per-file picks override).",
            loose.label()
        );
        for note in &r.loose_notes {
            let _ = writeln!(provenance, "  {note}");
        }
    }
    Ok(MergeOutput {
        data: out,
        copies,
        stats: r.stats,
        provenance,
    })
}

/// Copy merged loose files + provenance into the new mod folder.
/// Preflight first (every source readable, every dest inside the
/// folder); on any failure, files already copied by this call are
/// removed again so no half-merged output is left behind.
pub fn apply_copies(
    folder: &std::path::Path,
    copies: &[LooseCopy],
    provenance: &str,
) -> Result<(), String> {
    for copy in copies {
        let rel = &copy.dest;
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("unsafe merge destination: {}", rel.display()));
        }
        match &copy.kind {
            LooseCopyKind::File(src) | LooseCopyKind::PakEntry(src, _) => {
                std::fs::metadata(src)
                    .map_err(|e| format!("cannot read {}: {e}", src.display()))?;
            }
            LooseCopyKind::Generated(_) => {}
        }
    }
    let mut done: Vec<PathBuf> = Vec::new();
    let attempt = |done: &mut Vec<PathBuf>| -> Result<(), String> {
        for copy in copies {
            let dest = folder.join(&copy.dest);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            let tmp = dest.with_extension("merge-tmp");
            match &copy.kind {
                LooseCopyKind::Generated(content) => std::fs::write(&tmp, content)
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
