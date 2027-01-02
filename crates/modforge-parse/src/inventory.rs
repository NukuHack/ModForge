//! Mod content inventory: what kinds of files a mod folder
//! ships, counted from loose files and pak central
//! directories only (no decompression). This is the one
//! classification home the metadata mod scan, merge
//! provenance/badges and the Browser editor jump derive
//! from, so a Lua/.adb-only mod is visibly non-empty even
//! though its parsed item/text/icon pools are empty.
//!
//! Destinations are mod-relative slash paths: `Data/...`,
//! `Localization/...`, or a root file (`mod.xml`). The same
//! destination shipped loose and in a pak (or in two paks)
//! counts once — the game resolves one file there — and a
//! split-DDS set counts as one texture/icon unit.

use crate::files::{is_texture_file, split_dds_base_ref};
use crate::paths::{child_dirs_ci, is_stage_inner};
use crate::util::{contains_ignore_case, ends_with_ignore_case, FastMap};
use std::path::{Path, PathBuf};

/// What one shipped file is, by destination shape. Table
/// XML and localization XML are the kinds the parsed pools
/// represent; everything else is carried as files and was
/// previously invisible to load/merge accounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    /// `Libs/Tables/**/*.xml` — item/table rows.
    TableXml,
    /// STORM documents (path mentions storm).
    Storm,
    /// Localization tables (under `Localization/` or a
    /// `lang/` folder).
    Localization,
    /// Lua script.
    Script,
    /// `.ent` entity definition.
    Entity,
    /// `.adb` Mannequin animation database.
    Adb,
    /// `.mtl` material.
    Material,
    /// Texture (split-DDS set = one unit).
    Texture,
    /// UI texture under `Libs/UI/Textures` (the icon pool).
    Icon,
    /// Audio (ogg/wav/bank/fsb/mp3/flac).
    Audio,
    /// XML that is none of table/storm/localization
    /// (root `mod.xml`, UI, profiles, …).
    Xml,
    /// Anything else (txt, cfg, unknown binary, …).
    Other,
}

impl ContentKind {
    /// Badge/provenance label for a count of this kind.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            ContentKind::TableXml => "table files",
            ContentKind::Storm => "storm files",
            ContentKind::Localization => "localization files",
            ContentKind::Script => "scripts",
            ContentKind::Entity => "entities",
            ContentKind::Adb => "adb",
            ContentKind::Material => "materials",
            ContentKind::Texture => "textures",
            ContentKind::Icon => "icons",
            ContentKind::Audio => "audio",
            ContentKind::Xml => "xml files",
            ContentKind::Other => "other files",
        }
    }

    /// Every kind, in declaration (count-array) order.
    pub const ALL: [ContentKind; 12] = [
        ContentKind::TableXml,
        ContentKind::Storm,
        ContentKind::Localization,
        ContentKind::Script,
        ContentKind::Entity,
        ContentKind::Adb,
        ContentKind::Material,
        ContentKind::Texture,
        ContentKind::Icon,
        ContentKind::Audio,
        ContentKind::Xml,
        ContentKind::Other,
    ];

    /// Stable machine key (CLI JSON field name).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            ContentKind::TableXml => "table_files",
            ContentKind::Storm => "storm_files",
            ContentKind::Localization => "localization_files",
            ContentKind::Script => "scripts",
            ContentKind::Entity => "entities",
            ContentKind::Adb => "adb",
            ContentKind::Material => "materials",
            ContentKind::Texture => "textures",
            ContentKind::Icon => "icons",
            ContentKind::Audio => "audio",
            ContentKind::Xml => "xml_files",
            ContentKind::Other => "other_files",
        }
    }
}

/// Per-kind file counts for one mod, indexed by
/// [`ContentKind`] (`counts[ContentKind::Script]`). `Copy`:
/// it rides on `ModData` and into merge rows without
/// allocation. Array order is `ContentKind::ALL` order,
/// which is declaration order, so `kind as usize` indexes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModContentCounts {
    counts: [usize; 12],
}

impl std::ops::Index<ContentKind> for ModContentCounts {
    type Output = usize;
    fn index(&self, kind: ContentKind) -> &usize {
        &self.counts[kind as usize]
    }
}

impl std::ops::IndexMut<ContentKind> for ModContentCounts {
    fn index_mut(&mut self, kind: ContentKind) -> &mut usize {
        &mut self.counts[kind as usize]
    }
}

impl ModContentCounts {
    pub const fn add(&mut self, kind: ContentKind) {
        self.counts[kind as usize] += 1;
    }

    #[must_use]
    pub const fn total(&self) -> usize {
        let mut total = 0;
        let mut i = 0;
        while i < self.counts.len() {
            total += self.counts[i];
            i += 1;
        }
        total
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Nonzero kinds as `(count, label)` in a stable order,
    /// for badges and provenance lines.
    #[must_use]
    pub fn nonzero(&self) -> Vec<(usize, &'static str)> {
        ContentKind::ALL
            .into_iter()
            .filter(|kind| self[*kind] > 0)
            .map(|kind| (self[kind], kind.label()))
            .collect()
    }

    /// `"2 scripts, 4 adb"`; `"no files"` when empty.
    #[must_use]
    pub fn summary(&self) -> String {
        let parts: Vec<String> = self
            .nonzero()
            .into_iter()
            .map(|(n, label)| format!("{n} {label}"))
            .collect();
        if parts.is_empty() {
            "no files".to_owned()
        } else {
            parts.join(", ")
        }
    }
}

/// The inventory of one mod folder: counts plus every pak
/// that could not be read (its entries are not counted —
/// never silently: the caller surfaces `warnings`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModInventory {
    pub counts: ModContentCounts,
    pub unreadable_paks: usize,
    pub warnings: Vec<String>,
    /// Sum of the mod's pak file sizes (bytes, from file
    /// metadata — no decompression): the size-guard input
    /// for full loads, which hold pak content in RAM.
    pub pak_bytes: u64,
    /// Largest single pak `(filename, bytes)`, when any.
    pub largest_pak: Option<(String, u64)>,
    /// Sum of loose (non-pak) file sizes a full load holds
    /// (`Data/`/`Localization/` trees + root files,
    /// manifest/config excluded): with `pak_bytes`, the
    /// size-guard input.
    pub loose_bytes: u64,
    /// Largest single loose file `(dest, bytes)`, when any.
    pub largest_loose: Option<(String, u64)>,
}

/// Strip a leading `Data/` (any casing/separator) so inner
/// rules see the same shape for a destination and for a
/// bare pak inner path.
fn inner_of(dest: &str) -> &str {
    let bytes = dest.as_bytes();
    if bytes.len() > 5
        && bytes[..4].eq_ignore_ascii_case(b"data")
        && matches!(bytes[4], b'/' | b'\\')
    {
        &dest[5..]
    } else {
        dest
    }
}

fn starts_with_path_ci(path: &str, prefix: &str) -> bool {
    path.len() >= prefix.len()
        && path.as_bytes()[..prefix.len()]
            .iter()
            .zip(prefix.as_bytes())
            .all(|(&a, &b)| {
                let a = if a == b'\\' { b'/' } else { a };
                a.eq_ignore_ascii_case(&b)
            })
}

/// Classify one mod-relative destination (`Data/...`,
/// `Localization/...`, root file) or a bare inner path.
/// Alloc-free: the Browser editor jump runs this per click
/// over paths, merge over every emitted file.
#[must_use]
pub fn classify_content(dest: &str) -> ContentKind {
    let context = if starts_with_path_ci(dest, "localization/") {
        ClassifyContext::LocalizationDest
    } else {
        ClassifyContext::Inner
    };
    classify_impl(inner_of(dest), context)
}

/// Classify a Browser index row by inner path + source
/// label: a bare inner `text_ui.xml` inside
/// `Localization/english_xml.pak` (any casing) is
/// localization, though the inner path alone has no
/// folder to judge by. The one home for that source
/// rule — the Browser editor jump and the Files
/// file-type census both derive from it.
#[must_use]
pub fn classify_content_source(inner: &str, source: &str) -> ContentKind {
    if !ends_with_ignore_case(inner, ".xml") {
        return classify_content(inner);
    }
    let source_file = source.rsplit(['/', '\\']).next().unwrap_or(source);
    let stem = strip_suffix_ci(source_file, ".pak").unwrap_or(source_file);
    let stem = strip_suffix_ci(stem, "_xml").unwrap_or(stem);
    let in_localization_pak = source
        .split(['/', '\\'])
        .next()
        .is_some_and(|top| top.eq_ignore_ascii_case("Localization"))
        || crate::language::Language::from_any(stem).is_some();
    if in_localization_pak {
        // `Localization/<inner>` without joining: the
        // context blocks the libs/... rules, localization
        // is given.
        classify_impl(inner, ClassifyContext::LocalizationInner)
    } else {
        classify_content(inner)
    }
}

/// Case-insensitive suffix strip keeping the remainder's
/// casing; `None` when the suffix is absent or would
/// empty the string.
fn strip_suffix_ci<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    (text.len() > suffix.len()
        && text.as_bytes()[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes()))
    .then(|| &text[..text.len() - suffix.len()])
}

/// Classify `top/rel` without building the joined string
/// (inventory's per-file path). Only the two real tops take
/// the alloc-free path; any other top falls back to the
/// joined destination so semantics stay exact for all input.
fn classify_parts(top: &str, rel: &str) -> ContentKind {
    if top.eq_ignore_ascii_case("data") {
        classify_impl(rel, ClassifyContext::Inner)
    } else if top.eq_ignore_ascii_case("localization") {
        // Inner is `Localization/<rel>`: the `libs/...`
        // prefix rules cannot fire, and the destination
        // is under `localization/` by construction.
        classify_impl(rel, ClassifyContext::LocalizationInner)
    } else {
        classify_content(&format!("{top}/{rel}"))
    }
}

/// Where the classified path sits, the three shapes the
/// callers actually produce (the fourth bool combination,
/// prefixed-but-not-localization, never occurs): a bare
/// inner or `Data/` destination, a `Localization/`
/// destination with its prefix still in the path, or an
/// inner already under the `Localization/` top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClassifyContext {
    /// Bare inner / `Data/` dest: `libs/...` rules apply.
    Inner,
    /// Destination under `Localization/`, prefix present.
    LocalizationDest,
    /// Inner under `Localization/` (prefix stripped):
    /// `libs/...` rules blocked, localization given.
    LocalizationInner,
}

fn classify_impl(inner: &str, context: ClassifyContext) -> ContentKind {
    let ext_is = |ext: &str| ends_with_ignore_case(inner, ext);
    if ext_is(".ogg")
        || ext_is(".wav")
        || ext_is(".bank")
        || ext_is(".fsb")
        || ext_is(".mp3")
        || ext_is(".flac")
    {
        return ContentKind::Audio;
    }
    if ext_is(".lua") {
        return ContentKind::Script;
    }
    if ext_is(".ent") {
        return ContentKind::Entity;
    }
    if ext_is(".adb") {
        return ContentKind::Adb;
    }
    if ext_is(".mtl") {
        return ContentKind::Material;
    }
    if is_texture_file(inner)
        || ext_is(".png")
        || ext_is(".jpg")
        || ext_is(".jpeg")
        || ext_is(".tga")
        || ext_is(".bmp")
        || ext_is(".webp")
    {
        return if context != ClassifyContext::LocalizationInner
            && starts_with_path_ci(inner, "libs/ui/textures")
        {
            ContentKind::Icon
        } else {
            ContentKind::Texture
        };
    }
    if ext_is(".xml") || ext_is(".tbl") {
        if context != ClassifyContext::LocalizationInner
            && starts_with_path_ci(inner, "libs/tables/")
        {
            return ContentKind::TableXml;
        }
        // Folder context (any casing/separator), a leading
        // `lang/` folder, or the patch-table filename shape
        // itself — a bare pak inner `TEXT__My_Mod.XML` has
        // no folder to judge by, and the name is the
        // identity the game loads it by.
        let file = inner.rsplit(['/', '\\']).next().unwrap_or(inner);
        if context != ClassifyContext::Inner
            || contains_ignore_case(inner, "localization/")
            || contains_ignore_case(inner, "localization\\")
            || starts_with_path_ci(inner, "lang/")
            || contains_ignore_case(inner, "/lang/")
            || contains_ignore_case(inner, "\\lang\\")
            || (ext_is(".xml")
                && (starts_with_path_ci(file, "text__") || contains_ignore_case(file, "_xml__")))
        {
            return ContentKind::Localization;
        }
        if contains_ignore_case(inner, "storm") {
            return ContentKind::Storm;
        }
        return ContentKind::Xml;
    }
    ContentKind::Other
}

/// Whether a pak entry is represented by the parsed pools
/// (table/STORM rows, localization text), so merge/export
/// must not also carry it as a loose file. Only true when
/// the owning mod is fully loaded — the caller gates on
/// that; with an empty pool nothing is represented.
/// `dest` is the mod-relative destination.
#[must_use]
pub fn is_pool_represented(dest: &str) -> bool {
    // Exactly the shapes the pool loaders read: table/
    // STORM XML under Data/Libs/{Tables,Storm}, and
    // localization XML under the Localization top. A
    // storm-named XML elsewhere, or localization XML
    // inside a Data pak, is not in any pool and must
    // carry as a file.
    if !ends_with_ignore_case(dest, ".xml") {
        return false;
    }
    starts_with_path_ci(dest, "localization/")
        || starts_with_path_ci(dest, "data/libs/tables/")
        || starts_with_path_ci(dest, "data/libs/storm/")
}

/// Root files that are mod bookkeeping, not content.
const fn is_bookkeeping_root(name: &str) -> bool {
    name.eq_ignore_ascii_case("mod.manifest")
        || name.eq_ignore_ascii_case("mod.cfg")
        || name.eq_ignore_ascii_case("merge-provenance.txt")
}

/// Dedupe key for one destination: case-insensitive, and a
/// split-DDS set collapses to its base so the set is one
/// texture/icon unit however many parts ship.
/// Fold `s` into `out` (cleared first): `\\` -> `/`, then
/// Unicode lowercase, char-wise into the reused scratch.
/// `str::to_lowercase` differs from char-wise only for
/// Greek final sigma (context-sensitive), so a `Σ` takes
/// the allocating whole-string path to keep dedupe exact.
fn fold_into(out: &mut String, s: &str) {
    out.clear();
    if s.contains('Σ') {
        out.push_str(&s.replace('\\', "/").to_lowercase());
        return;
    }
    for ch in s.chars() {
        if ch == '\\' {
            out.push('/');
        } else {
            out.extend(ch.to_lowercase());
        }
    }
}

fn unit_key_into(out: &mut String, dest: &str) {
    fold_into(out, split_dds_base_ref(dest).unwrap_or(dest));
}

/// `unit_key_into` for `top/rel` without joining first.
/// Sigma context: the char before `rel` is `/` (not cased),
/// so folding `rel` as its own string matches folding the
/// joined destination.
fn unit_key_parts_into(out: &mut String, top: &str, rel: &str) {
    let base = split_dds_base_ref(rel).unwrap_or(rel);
    if base.contains('Σ') {
        fold_into(out, top);
        out.push('/');
        out.push_str(&base.replace('\\', "/").to_lowercase());
        return;
    }
    fold_into(out, top);
    out.push('/');
    for ch in base.chars() {
        if ch == '\\' {
            out.push('/');
        } else {
            out.extend(ch.to_lowercase());
        }
    }
}

struct Collector {
    /// unit key -> kind; loose wins over pak for the same
    /// destination (kind can differ only by casing games,
    /// but the loose file is what the game reads first).
    units: FastMap<String, (ContentKind, bool)>,
    /// Reused dedupe-key buffer: the key is cloned only
    /// when a unit is first inserted.
    scratch: String,
    unreadable_paks: usize,
    warnings: Vec<String>,
    pak_bytes: u64,
    largest_pak: Option<(String, u64)>,
    loose_bytes: u64,
    largest_loose: Option<(String, u64)>,
}

impl Collector {
    fn add(&mut self, dest: &str, loose: bool) {
        unit_key_into(&mut self.scratch, dest);
        self.add_keyed(loose, || classify_content(dest));
    }

    fn add_parts(&mut self, top: &str, rel: &str, loose: bool) {
        unit_key_parts_into(&mut self.scratch, top, rel);
        self.add_keyed(loose, || classify_parts(top, rel));
    }

    /// Insert/upgrade the unit whose key is in `scratch`;
    /// `classify` runs only when the kind is actually needed
    /// (first sight, or a loose file upgrading a pak entry).
    fn add_keyed(&mut self, loose: bool, classify: impl FnOnce() -> ContentKind) {
        if let Some((kind, was_loose)) = self.units.get_mut(self.scratch.as_str()) {
            if loose && !*was_loose {
                *kind = classify();
                *was_loose = true;
            }
            return;
        }
        let key = self.scratch.clone();
        self.units.insert(key, (classify(), loose));
    }

    /// Root files of `dir` (top level only, sorted):
    /// bookkeeping skipped; paks count as Data when
    /// `paks_as_data`, else skipped (loose source: paks are
    /// their own merge sources).
    fn note_loose(&mut self, dest: String, size: u64) {
        self.loose_bytes += size;
        if self
            .largest_loose
            .as_ref()
            .is_none_or(|(_, largest)| size > *largest)
        {
            self.largest_loose = Some((dest, size));
        }
    }

    fn add_root(&mut self, dir: &Path, paks_as_data: bool) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for file in files {
            if file.file_name().is_none() {
                continue;
            }
            let name = crate::util::os_string(file.file_name());
            if name.eq_ignore_ascii_case("mod.manifest") || name.eq_ignore_ascii_case("mod.cfg") {
                continue;
            }
            if ends_with_ignore_case(&name, ".pak") {
                if paks_as_data {
                    self.add_pak(&file, "Data");
                }
            } else {
                let size = std::fs::metadata(&file).map_or(0, |m| m.len());
                self.note_loose(name.clone(), size);
                if !is_bookkeeping_root(&name) {
                    self.add(&name, true);
                }
            }
        }
    }

    fn add_pak(&mut self, pak: &Path, top: &str) {
        let size = std::fs::metadata(pak).map_or(0, |m| m.len());
        self.pak_bytes += size;
        if self
            .largest_pak
            .as_ref()
            .is_none_or(|(_, largest)| size > *largest)
        {
            self.largest_pak = Some((crate::util::os_string(pak.file_name()), size));
        }
        match crate::pak::entry_index(pak) {
            Ok(entries) => {
                for (name, _size) in entries {
                    // entry_index already normalizes `\\`;
                    // only pay the replace when one survived.
                    let inner = if name.contains('\\') {
                        name.replace('\\', "/")
                    } else {
                        name
                    };
                    if top == "Data" && is_stage_inner(&inner) {
                        continue;
                    }
                    self.add_parts(top, &inner, false);
                }
            }
            Err(e) => {
                self.unreadable_paks += 1;
                self.warnings.push(format!(
                    "pak {} could not be read ({e}); its entries are not counted \
                     in the content inventory",
                    pak.display()
                ));
            }
        }
    }

    fn add_loose_tree(&mut self, dir: &Path, top: &str) {
        self.add_loose_tree_paks(dir, top, true);
    }

    /// Loose tree walk; `expand_paks` false counts only the
    /// loose files (pak merge's loose source: the paks are
    /// their own sources, counting them here too would
    /// double-count every entry).
    fn add_loose_tree_paks(&mut self, dir: &Path, top: &str, expand_paks: bool) {
        let mut files = Vec::new();
        crate::pak::collect_files(dir, &mut files);
        files.sort();
        for file in files {
            let Ok(rel) = file.strip_prefix(dir) else {
                continue;
            };
            let rel = rel.to_string_lossy();
            let rel: std::borrow::Cow<'_, str> = if rel.contains('\\') {
                std::borrow::Cow::Owned(rel.replace('\\', "/"))
            } else {
                rel
            };
            if top == "Data" && is_stage_inner(&rel) {
                continue;
            }
            if ends_with_ignore_case(&rel, ".pak") {
                if expand_paks {
                    self.add_pak(&file, top);
                }
            } else {
                let size = std::fs::metadata(&file).map_or(0, |m| m.len());
                self.note_loose(format!("{top}/{rel}"), size);
                self.add_parts(top, &rel, true);
            }
        }
    }
}

impl Collector {
    fn new() -> Self {
        Self {
            units: FastMap::default(),
            scratch: String::new(),
            unreadable_paks: 0,
            warnings: Vec::new(),
            pak_bytes: 0,
            largest_pak: None,
            loose_bytes: 0,
            largest_loose: None,
        }
    }

    // Counts only: hash iteration order cannot leak into
    // the result (per-kind totals, no ordering).
    #[allow(
        clippy::iter_over_hash_type,
        reason = "per-kind totals only; hash order cannot leak"
    )]
    fn finish(self) -> ModInventory {
        let mut counts = ModContentCounts::default();
        for (kind, _loose) in self.units.values() {
            counts.add(*kind);
        }
        ModInventory {
            counts,
            unreadable_paks: self.unreadable_paks,
            warnings: self.warnings,
            pak_bytes: self.pak_bytes,
            largest_pak: self.largest_pak,
            loose_bytes: self.loose_bytes,
            largest_loose: self.largest_loose,
        }
    }
}

/// Inventory of one pak's entries under `top` (`Data` for a
/// mod Data pak): pak merge's per-source counts. An
/// unreadable pak warns and counts as skipped, never silent.
#[must_use]
pub fn collect_pak_inventory(pak: &Path, top: &str) -> ModInventory {
    let mut collector = Collector::new();
    collector.add_pak(pak, top);
    collector.finish()
}

/// Inventory of loose files under `(dir, top)` roots.
/// `Data` paks are excluded (they are separate sources in
/// pak merge); paks under other tops (Localization) count
/// their entries, as they ride along with the loose
/// source. Bookkeeping root files excluded when `top`
/// is empty. `Data/_stage` excluded as everywhere.
#[must_use]
pub fn collect_loose_inventory(roots: &[(PathBuf, String)]) -> ModInventory {
    let mut collector = Collector::new();
    for (dir, top) in roots {
        if top.is_empty() {
            collector.add_root(dir, false);
        } else {
            collector.add_loose_tree_paks(dir, top, top != "Data");
        }
    }
    collector.finish()
}

/// Inventory a mod folder, mirroring merge discovery:
/// `Data/` and `Localization/` trees (loose recursive +
/// pak entries), root loose files (top level only) and
/// root paks (counted as Data). Case-variant `data/` /
/// `localization/` dirs merge. `mod.manifest`, `mod.cfg`
/// and `merge-provenance.txt` are bookkeeping, not
/// content; `Data/_stage` is export staging, excluded.
#[must_use]
pub fn collect_mod_inventory(mod_path: &Path) -> ModInventory {
    let mut collector = Collector::new();
    for dir in child_dirs_ci(mod_path, "Data") {
        collector.add_loose_tree(&dir, "Data");
    }
    for dir in child_dirs_ci(mod_path, "Localization") {
        collector.add_loose_tree(&dir, "Localization");
    }
    // Root: top-level loose files + root paks as Data.
    collector.add_root(mod_path, true);
    collector.finish()
}

#[cfg(test)]
mod tests;
