//! Files page core: index every file in a source (game Data,
//! a mod folder, a folder, or a single pak/file) by name + size
//! without decompressing, read one on demand, and clone/extract
//! it preserving its inner path. Also the generic XML document
//! the Files editor edits (any well-formed XML; registry roots
//! additionally report novel shapes).

use crate::error::{Error, Result};
use crate::xml::XmlNode;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Coarse file kind by extension, computed once at index
/// time. The label spellings are the stable external form:
/// the Files detail pane shows them and the type filter
/// matches them case-insensitively (`xml`, `Audio`,
/// `Texture/Image`, `Binary table`, …), so a filter typed
/// against an older build keeps matching. Inventory
/// (2026-12-31): these labels are the only file-kind
/// spellings crossing core/GUI/CLI boundaries — no kind
/// string is persisted (`userconfig.json` autoload toggles
/// are per-kind bools, the type-filter text is session-only),
/// and the neighbouring classifications are already enums
/// (`inventory::ContentKind`, `BrowserKind`, scan kinds).
/// `label`/`from_label` are the serde-compat pair if a kind
/// ever does get saved: save the label, read it back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Xml,
    Lua,
    Json,
    Text,
    TextureImage,
    Audio,
    Video,
    ScaleformMovie,
    Mesh,
    Animation,
    BinaryTable,
    Archive,
    Binary,
}

impl FileKind {
    /// Every kind, in label-table order.
    pub const ALL: [FileKind; 13] = [
        FileKind::Xml,
        FileKind::Lua,
        FileKind::Json,
        FileKind::Text,
        FileKind::TextureImage,
        FileKind::Audio,
        FileKind::Video,
        FileKind::ScaleformMovie,
        FileKind::Mesh,
        FileKind::Animation,
        FileKind::BinaryTable,
        FileKind::Archive,
        FileKind::Binary,
    ];

    /// Stable display/filter label (exact historical spelling).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            FileKind::Xml => "XML",
            FileKind::Lua => "Lua",
            FileKind::Json => "JSON",
            FileKind::Text => "Text",
            FileKind::TextureImage => "Texture/Image",
            FileKind::Audio => "Audio",
            FileKind::Video => "Video",
            FileKind::ScaleformMovie => "Scaleform movie",
            FileKind::Mesh => "Mesh",
            FileKind::Animation => "Animation",
            FileKind::BinaryTable => "Binary table",
            FileKind::Archive => "Archive",
            FileKind::Binary => "Binary",
        }
    }

    /// Read a saved/typed label back, case-insensitively —
    /// exactly the spellings the type filter has always
    /// accepted as a kind alternative. `None` = not a kind
    /// label (the filter then treats it as an extension).
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        FileKind::ALL
            .into_iter()
            .find(|kind| kind.label().eq_ignore_ascii_case(label))
    }
}

/// One indexed file: a pak entry or a loose file. Per-row
/// allocations are kept to `inner` (+ loose path): the pak
/// path and source label are shared `Arc`s per pak, kind is a
/// [`FileKind`] computed once, and there is no lowercased
/// search haystack copy — matching is alloc-free
/// case-insensitive contains over `inner`/`source`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    /// Pak the entry lives in; `None` for loose files.
    pub pak: Option<Arc<PathBuf>>,
    /// Display source: pak path relative to the indexed root
    /// (or its file name), `"loose"` for loose files.
    pub source: Arc<str>,
    /// Inner path (`Libs/Tables/rpg/perk.xml`), `/`-separated.
    /// Loose files under a mod/game `Data/` are relative to
    /// `Data/`, so clone targets line up with pak entries.
    pub inner: String,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Loose path on disk; `None` for pak entries.
    pub loose: Option<PathBuf>,
    /// Held bytes when the source is a full-loaded mod
    /// whose folder is gone (loose hold / carried pak
    /// entry): read fallback only, disk wins when present.
    pub held: Option<Arc<[u8]>>,
    kind: FileKind,
    /// Byte offset of the extension inside `inner`
    /// (`inner.len()` when none), computed once at index
    /// time: recomputing it per type-filter keystroke over
    /// ~1M rows (rsplit + `.dds.` scan) was the slow search.
    ext_start: u32,
    /// Split-DDS part (`x.dds.1`): extension reports `dds.*`.
    dds_part: bool,
}

impl IndexedFile {
    /// Build from a kind collector's parts (Materials/ADB/
    /// Audio/Scripts entries), so the kind detail's raw
    /// section renders the same file its list selected.
    #[must_use]
    pub fn from_parts(
        pak: Option<PathBuf>,
        source: String,
        inner: String,
        size: u64,
        loose: Option<PathBuf>,
    ) -> Self {
        Self::new(pak.map(Arc::new), Arc::from(source), inner, size, loose)
    }

    /// Build a held row (folder deleted after full load).
    #[must_use]
    pub fn from_held(source: String, inner: String, held: Arc<[u8]>) -> Self {
        let size = held.len() as u64;
        let mut file = Self::new(None, Arc::from(source), inner, size, None);
        file.held = Some(held);
        file
    }

    fn new(
        pak: Option<Arc<PathBuf>>,
        source: Arc<str>,
        inner: String,
        size: u64,
        loose: Option<PathBuf>,
    ) -> Self {
        let kind = kind_of(&inner);
        let (ext_start, dds_part) = extension_span(&inner);
        IndexedFile {
            pak,
            source,
            inner,
            size,
            loose,
            held: None,
            kind,
            ext_start,
            dds_part,
        }
    }

    /// `Data/Tables.pak:Libs/Tables/perk.xml` or the loose path.
    #[must_use]
    pub fn location(&self) -> String {
        match &self.loose {
            Some(path) => path.display().to_string(),
            None => format!("{}:{}", self.source, self.inner),
        }
    }

    /// Whether `location` equals [`Self::location`], without
    /// building it: detail/texture pending checks run per
    /// frame against a stored location string.
    #[must_use]
    pub fn location_eq(&self, location: &str) -> bool {
        match &self.loose {
            Some(path) => path
                .to_str()
                .map_or_else(|| path.display().to_string() == location, |s| s == location),
            None => {
                location.len() == self.source.len() + 1 + self.inner.len()
                    && location.starts_with(&*self.source)
                    && location.as_bytes()[self.source.len()] == b':'
                    && location.ends_with(&self.inner)
            }
        }
    }

    /// Same file as `other`, without building location
    /// strings: loose paths compare directly, pak entries by
    /// source + inner path.
    #[must_use]
    pub fn same_location(&self, other: &Self) -> bool {
        match (&self.loose, &other.loose) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.source == other.source && self.inner == other.inner,
            _ => false,
        }
    }

    /// Extension without the dot, as written ("" when none).
    /// Split-DDS parts (`x.dds.1`) report `dds.*`.
    #[must_use]
    pub fn extension(&self) -> &str {
        if self.dds_part {
            return "dds.*";
        }
        &self.inner[self.ext_start as usize..]
    }

    /// Coarse kind for the detail pane / type filter,
    /// precomputed at index time.
    #[must_use]
    pub const fn kind(&self) -> FileKind {
        self.kind
    }

    /// Extension suggests XML content worth structured editing.
    #[must_use]
    pub const fn is_xml_like(&self) -> bool {
        matches!(self.kind, FileKind::Xml)
    }

    /// Path filter match: case-insensitive substring over the
    /// inner path or the source label, no allocations.
    #[must_use]
    pub fn matches_path(&self, needle: &str) -> bool {
        needle.is_empty()
            || crate::util::contains_ignore_case(&self.inner, needle)
            || crate::util::contains_ignore_case(&self.source, needle)
    }
}

/// Parsed type filter: comma-separated extension/kind
/// alternatives, normalized once. Parsing per row (split +
/// trim + extension recompute) over ~1M rows made every
/// type-field keystroke scan at text-search prices without
/// text search's parallelism or subset caching; parse once,
/// match many, scan in parallel like the path search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeFilter {
    /// `(kind the alternative names, lowercased alternative)`:
    /// an alternative matches by kind label or by extension,
    /// and some spellings are both (`xml`, `lua`), so both
    /// checks survive — precomputed once, not per row.
    alts: Vec<(Option<FileKind>, String)>,
}

impl TypeFilter {
    #[must_use]
    pub fn parse(needle: &str) -> Self {
        TypeFilter {
            alts: needle
                .split(',')
                .map(|alt| alt.trim().to_ascii_lowercase())
                .filter(|alt| !alt.is_empty())
                .map(|alt| (FileKind::from_label(&alt), alt))
                .collect(),
        }
    }

    /// No alternatives: matches everything, like empty text.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.alts.is_empty()
    }

    /// Extension or kind match, case-insensitive; any
    /// alternative matching is enough (`lua,ent`, `dds,dds.*`
    /// for split textures — `dds.*` is a literal split-part
    /// token, not a glob/regex), and an all-blank needle
    /// matches everything like the empty one. Extensionless
    /// files match the explicit `(none)` token (alias
    /// `(no extension)`, the census spelling), combinable
    /// like any alternative (`(none),xml`); clearing the
    /// field still means allow-all, so the token never
    /// conflicts with it, and a real `.none` extension is
    /// matched by plain `none`, not the token.
    #[must_use]
    pub fn matches(&self, file: &IndexedFile) -> bool {
        self.alts.is_empty()
            || self.alts.iter().any(|(kind, alt)| {
                *kind == Some(file.kind)
                    || ((alt == "(none)" || alt == "(no extension)") && file.extension().is_empty())
                    || file.extension().eq_ignore_ascii_case(alt)
            })
    }
}

fn extension_of(inner: &str) -> &str {
    let (start, dds_part) = extension_span(inner);
    if dds_part {
        return "dds.*";
    }
    &inner[start as usize..]
}

/// (extension byte offset in `inner`, is split-DDS part).
fn extension_span(inner: &str) -> (u32, bool) {
    let file_start = inner.rfind('/').map_or(0, |i| i + 1);
    let file = &inner[file_start..];
    // A real split part only (`x.dds.1`/`.a`/`.12a`): the old
    // ".dds." substring test also claimed `x.dds.bak` and
    // `x.dds.1.png` as textures in the type filter/kind.
    if split_dds_base_ref(inner).is_some_and(|base| base.len() < inner.len()) {
        return (inner.len() as u32, true);
    }
    match file.rfind('.').filter(|&i| i > 0) {
        Some(i) => ((file_start + i + 1) as u32, false),
        None => (inner.len() as u32, false),
    }
}

fn kind_of(inner: &str) -> FileKind {
    // Lowercase the short extension into a stack buffer and
    // match once, instead of scanning option lists with
    // case-insensitive compares per row (~1M rows at load).
    let ext = extension_of(inner);
    let mut buf = [0u8; 16];
    if ext.len() > buf.len() {
        return FileKind::Binary;
    }
    for (dst, src) in buf.iter_mut().zip(ext.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    match std::str::from_utf8(&buf[..ext.len()]).unwrap_or("") {
        "xml" | "ent" | "mtl" | "adb" | "manifest" | "ui" | "bspace" | "comb" | "chrparams"
        | "cdf" | "animevents" | "xsd" | "node" => FileKind::Xml,
        "lua" => FileKind::Lua,
        "json" => FileKind::Json,
        "txt" | "cfg" | "md" | "properties" | "csv" | "ini" | "log" | "dtd" | "sln" | "py"
        | "widsh" => FileKind::Text,
        "dds" | "dds.*" | "png" | "jpg" | "jpeg" | "tga" | "bmp" | "webp" | "tif" | "tiff" => {
            FileKind::TextureImage
        }
        "ogg" | "wav" | "mp3" | "fsb" | "bank" => FileKind::Audio,
        "bk2" | "mp4" | "webm" | "usm" => FileKind::Video,
        "gfx" => FileKind::ScaleformMovie,
        "cgf" | "cgfm" | "cga" | "cgam" | "chr" | "skin" | "skina" | "skinm" | "mesh" => {
            FileKind::Mesh
        }
        "anm" | "caf" | "dba" | "img" => FileKind::Animation,
        "tbl" => FileKind::BinaryTable,
        "pak" | "zip" | "rar" | "7z" => FileKind::Archive,
        _ => FileKind::Binary,
    }
}

/// How ModForge itself handles one indexed file, for the
/// Files file-type census. Derived from the same
/// classifications the editors/previews dispatch on
/// (`inventory::classify_content_source`, `is_texture_file`,
/// `crch::is_crch_file`, `movie::is_movie_file`, and the
/// `FileKind` extension table above), so a new format
/// lands in a group by its kind instead of drifting in a
/// hand-kept list. The GUI test pins that every file with
/// a typed Browser editor is `Special`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileHandling {
    /// Parsed and specially handled: a dedicated Browser
    /// editor/preview/player or page owns it (DDS/TIF
    /// textures, playable audio, `.adb`/`.mtl`/`.ent`/Lua,
    /// table/STORM/localization XML, `.cdf` scenes, the
    /// `CrCh` chunk table, movie headers, `.cfg`, archives).
    Special,
    /// Parsed/read as a format, without a dedicated
    /// editor: generic XML tree, text/JSON, raster images
    /// the texture tools decode, binary `.tbl` structure.
    Parsed,
    /// Not parsed: listed, cloned/extracted and shown as
    /// hex only (unknown binary, `.bank`/`.fsb` containers
    /// whose events are not decoded, non-CrCh mesh/
    /// animation, video containers other than `.bk2`).
    NotParsed,
}

impl FileHandling {
    pub const ALL: [FileHandling; 3] = [
        FileHandling::Special,
        FileHandling::Parsed,
        FileHandling::NotParsed,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            FileHandling::Special => "Parsed + specially handled",
            FileHandling::Parsed => "Parsed",
            FileHandling::NotParsed => "Not parsed",
        }
    }

    /// One-line definition shown in the census popup, so
    /// the grouping never has to be guessed at.
    #[must_use]
    pub const fn definition(self) -> &'static str {
        match self {
            FileHandling::Special => {
                "a dedicated editor, preview, player or page owns the format"
            }
            FileHandling::Parsed => {
                "the format is read (XML tree, text, image decode, table structure) without a dedicated editor"
            }
            FileHandling::NotParsed => {
                "listed and clone/extract only; content shown as hex (containers like .bank are recognized, not decoded)"
            }
        }
    }
}

/// Handling of one index row, by inner path + source
/// (source decides localization-pak XML, as everywhere).
#[must_use]
pub fn handling_of(inner: &str, source: &str) -> FileHandling {
    use crate::inventory::ContentKind as Kind;
    let ext = extension_of(inner);
    let ext_is = |want: &str| ext.eq_ignore_ascii_case(want);
    // Chunk-table / movie-header previews own these names
    // whatever the coarse kind says (Mesh/Animation/Video).
    if crate::crch::is_crch_file(inner) || crate::movie::is_movie_file(inner) {
        return FileHandling::Special;
    }
    // Binary table structure is inspected (CLI/validate),
    // rows are not decoded: parsed, even under Libs/Tables
    // where inventory calls the shape TableXml.
    if ext_is("tbl") {
        return FileHandling::Parsed;
    }
    // Typed scene delta / mod editor / Config page /
    // Archive page own these names; inventory has no
    // content kind for them.
    if ext_is("cdf") || ext_is("manifest") || ext_is("cfg") || kind_of(inner) == FileKind::Archive {
        return FileHandling::Special;
    }
    match crate::inventory::classify_content_source(inner, source) {
        Kind::TableXml
        | Kind::Storm
        | Kind::Localization
        | Kind::Script
        | Kind::Entity
        | Kind::Adb
        | Kind::Material => FileHandling::Special,
        Kind::Texture | Kind::Icon => {
            if is_texture_file(inner) || is_raster_image_file(inner) {
                // DDS/TIF set preview and the raster big
                // image view (fit/zoom/checkerboard/channel)
                // own these in Files detail.
                FileHandling::Special
            } else {
                FileHandling::Parsed
            }
        }
        Kind::Audio => {
            if ext_is("ogg") || ext_is("wav") {
                FileHandling::Special
            } else {
                FileHandling::NotParsed
            }
        }
        Kind::Xml => FileHandling::Parsed,
        Kind::Other => match kind_of(inner) {
            // XML-like names inventory has no kind for
            // (.ui/.bspace/.xsd/…) still get the XML tree.
            FileKind::Xml | FileKind::Json | FileKind::Text => FileHandling::Parsed,
            _ => FileHandling::NotParsed,
        },
    }
}

/// Bounded text sniff for preview: decode (UTF-8/BOM/
/// UTF-16) and require the head to be printable — no NUL,
/// and control characters (tab/newline/CR/form-feed aside)
/// at most 1% of the first 8 KiB. Unknown extensions with
/// text content (a `.node`-style one-line XML under a
/// novel name, a licence file) preview as text; binary
/// stays hex. `None` = not provably text.
#[must_use]
pub fn sniff_text(bytes: &[u8]) -> Option<String> {
    let text = crate::xml::decode_bytes(bytes)?;
    if text.contains('\0') {
        return None;
    }
    let head: Vec<char> = text.chars().take(8192).collect();
    if head.is_empty() {
        return Some(text);
    }
    let controls = head
        .iter()
        .filter(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\u{c}'))
        .count();
    (controls * 100 <= head.len()).then_some(text)
}

/// Honest recognized-but-not-decoded binary note for the
/// Files detail (`.cax` geometry cache, `.bai` AI binary):
/// named, sized, never a fake parse. `None` otherwise.
#[must_use]
pub fn binary_note(inner: &str, bytes: &[u8], total_size: u64) -> Option<String> {
    if let Some(note) = crate::crch::geom_cache_note(inner, bytes) {
        return Some(note);
    }
    let ext = extension_of(inner);
    if ext.eq_ignore_ascii_case("bai") {
        return Some(format!(
            "AI binary (.bai) — {}, not decoded. Hex in the raw section.",
            crate::util::human_bytes(total_size)
        ));
    }
    None
}

/// Extension census of an indexed set, grouped by
/// handling: per group `(extension, count)` sorted by
/// count descending, then extension ascending (stable,
/// deterministic popup order). Extensions are lowercased;
/// split-DDS parts report `dds.*`; extensionless files
/// report `(no extension)`. The same extension can appear
/// in two groups when handling depends on location
/// (`xml` in a table folder vs generic XML) — counts are
/// per file, so the groups always sum to `total`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTypeCensus {
    pub total: usize,
    pub groups: [(FileHandling, Vec<(String, usize)>); 3],
}

impl FileTypeCensus {
    #[must_use]
    pub fn group_total(&self, handling: FileHandling) -> usize {
        self.groups
            .iter()
            .find(|(group, _)| *group == handling)
            .map_or(0, |(_, rows)| rows.iter().map(|(_, count)| count).sum())
    }
}

#[must_use]
pub fn file_type_census(entries: &[IndexedFile]) -> FileTypeCensus {
    let mut counts: [crate::util::FastMap<String, usize>; 3] = Default::default();
    for entry in entries {
        let group = match handling_of(&entry.inner, &entry.source) {
            FileHandling::Special => 0,
            FileHandling::Parsed => 1,
            FileHandling::NotParsed => 2,
        };
        let ext = entry.extension();
        let key = if ext.is_empty() {
            "(no extension)".to_owned()
        } else {
            ext.to_ascii_lowercase()
        };
        *counts[group].entry(key).or_insert(0) += 1;
    }
    let mut groups = FileHandling::ALL.map(|handling| (handling, Vec::new()));
    for (slot, map) in groups.iter_mut().zip(counts) {
        let mut rows: Vec<(String, usize)> = map.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        slot.1 = rows;
    }
    FileTypeCensus {
        total: entries.len(),
        groups,
    }
}

/// Index `root`: a single pak/file, or a directory tree (game
/// `Data/`, a mod folder, any folder). Pak entries are indexed
/// from the central directory only — nothing is decompressed.
/// Paks run in parallel across cores, largest first (the
/// Textures central directories alone are 65k entries).
/// Returns the index (loose files first, then paks by source,
/// entries sorted by inner path within each pak) and how many
/// paks were unreadable. Sorting per pak inside the workers
/// instead of one global sort over ~1M rows (with two
/// lowercased key strings allocated per row) was seconds of
/// the load.
pub fn collect_file_index(root: &Path) -> (Vec<IndexedFile>, usize) {
    if !root.exists() {
        // A typo'd path is one skipped source, not an empty index.
        return (Vec::new(), 1);
    }
    if root.is_file() {
        let root_name = root.to_string_lossy();
        if crate::util::ends_with_ignore_case(&root_name, ".pak")
            || crate::util::ends_with_ignore_case(&root_name, ".zip")
        {
            let source = crate::util::os_string(root.file_name());
            let (entries, skipped) = index_pak(root, &source);
            return (entries, skipped);
        }
        let size = std::fs::metadata(root).map_or(0, |m| m.len());
        let inner = crate::util::os_string(root.file_name());
        return (
            vec![IndexedFile::new(
                None,
                Arc::from("loose"),
                inner,
                size,
                Some(root.to_path_buf()),
            )],
            0,
        );
    }
    // Mod/game root (has Data/): loose files under Data/ are
    // inner-relative to Data/; other loose files (mod.manifest…)
    // keep their root-relative path. Case-variant Data folders
    // all count (a mod shipping `data/` on Linux had its loose
    // files indexed as `data/…`, so clones landed in
    // `Data/data/…`).
    let data_dirs = if root
        .file_name()
        .is_none_or(|n| !n.eq_ignore_ascii_case("Data"))
    {
        crate::paths::child_dirs_ci(root, "Data")
    } else {
        Vec::new()
    };
    let mut files = Vec::new();
    crate::pak::collect_files(root, &mut files);
    files.sort();
    let mut out: Vec<IndexedFile> = Vec::new();
    let mut paks: Vec<(u64, PathBuf, String)> = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if crate::util::ends_with_ignore_case(&rel, ".pak") {
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            paks.push((size, path, rel));
        } else {
            let inner = data_dirs
                .iter()
                .find_map(|dir| path.strip_prefix(dir).ok())
                .map_or(rel, crate::util::slash_path);
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            out.push(IndexedFile::new(
                None,
                Arc::from("loose"),
                inner,
                size,
                Some(path),
            ));
        }
    }
    // Process largest first, but emit in source order: slot
    // indices keep the output deterministic without a global
    // sort over every row.
    let mut order: Vec<usize> = (0..paks.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(paks[i].0));
    let results =
        crate::util::parallel_slots(&order, usize::MAX, crate::util::PanicPolicy::Skip, |slot| {
            let (_, pak, source) = &paks[slot];
            index_pak(pak, source)
        });
    // Slots left empty are paks a panicking worker never
    // finished: count them skipped, never silently partial.
    let mut skipped = results.iter().filter(|r| r.is_none()).count();
    // `files` was sorted, so paks are already in source order.
    for (entries, pak_skipped) in results.into_iter().flatten() {
        out.extend(entries);
        skipped += pak_skipped;
    }
    (out, skipped)
}

fn index_pak(pak: &Path, source: &str) -> (Vec<IndexedFile>, usize) {
    match crate::pak::entry_index(pak) {
        Ok(entries) => {
            // Shared per pak, not cloned per row.
            let pak = Arc::new(pak.to_path_buf());
            let source: Arc<str> = Arc::from(source);
            let mut entries: Vec<IndexedFile> = entries
                .into_iter()
                .map(|(inner, size)| {
                    IndexedFile::new(
                        Some(Arc::clone(&pak)),
                        Arc::clone(&source),
                        inner,
                        size,
                        None,
                    )
                })
                .collect();
            // Alloc-free case-insensitive sort, in the worker:
            // central-directory order is usually sorted already,
            // so this is near-linear in practice.
            entries.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner));
            (entries, 0)
        }
        Err(_) => (Vec::new(), 1),
    }
}

/// Read one indexed file's bytes (loose read, or the single
/// pak entry). Oversized/missing entries are an error, never
/// a silent empty file.
pub fn read_indexed(file: &IndexedFile) -> Result<Vec<u8>> {
    if let Some(held) = &file.held
        && file.loose.as_ref().is_none_or(|path| !path.is_file())
        && file.pak.as_ref().is_none_or(|path| !path.is_file())
    {
        return Ok(held.to_vec());
    }
    if file.loose.is_none() && file.pak.is_none() {
        return Err(Error::msg(format!("no source for {}", file.inner)));
    }
    crate::pak::read_collected_bytes(
        file.loose.as_deref(),
        file.pak.as_deref().map(PathBuf::as_path),
        &file.inner,
    )?
    .ok_or_else(|| {
        Error::msg(format!(
            "{} not readable in {} (missing or over the size cap)",
            file.inner, file.source
        ))
    })
}

/// First `limit` bytes of one indexed file (hex preview
/// paging without reading the whole file).
pub fn read_indexed_prefix(file: &IndexedFile, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read as _;
    if let Some(held) = &file.held
        && file.loose.as_ref().is_none_or(|path| !path.is_file())
        && file.pak.as_ref().is_none_or(|path| !path.is_file())
    {
        let take = usize::try_from(limit).unwrap_or(usize::MAX).min(held.len());
        return Ok(held[..take].to_vec());
    }
    if let Some(path) = &file.loose {
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(limit)
            .read_to_end(&mut data)?;
        return Ok(data);
    }
    let Some(pak) = &file.pak else {
        return Err(Error::msg(format!("no source for {}", file.inner)));
    };
    crate::pak::read_entry_prefix(pak, &file.inner, limit)?.ok_or_else(|| {
        Error::msg(format!(
            "{} not readable in {} (missing or over the size cap)",
            file.inner, file.source
        ))
    })
}

/// Base inner path of a split-DDS set member: `x.dds`,
/// `x.dds.1`, `x.dds.a`, `x.dds.12a` all map to `x.dds`
/// (original casing kept). `None` for non-DDS files.
/// Borrowed: clone_set runs this over every same-source entry
/// and the owned form allocated a String per entry just to
/// compare it. The one home for split-DDS membership —
/// extension/kind classification, merge units and the GUI
/// editor jump all derive from it.
#[must_use]
pub fn split_dds_base_ref(inner: &str) -> Option<&str> {
    if crate::util::ends_with_ignore_case(inner, ".dds") {
        return Some(inner);
    }
    // Parse the part suffix from the end (`.a`, `.12`, `.12a`):
    // O(suffix), not a scan of the whole path, and ASCII-only
    // slicing cannot mis-slice a length-changing lowercase.
    let bytes = inner.as_bytes();
    let mut end = bytes.len();
    let alpha = end > 0 && matches!(bytes[end - 1], b'a' | b'A');
    if alpha {
        end -= 1;
    }
    let digits_end = end;
    while end > 0 && bytes[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if digits_end == end && !alpha {
        return None;
    }
    if end < 5 || !bytes[end - 5..end].eq_ignore_ascii_case(b".dds.") {
        return None;
    }
    Some(&inner[..end - 1])
}

/// Whether `inner` is a split-DDS set member (main or part).
#[must_use]
pub fn is_split_dds_member(inner: &str) -> bool {
    split_dds_base_ref(inner).is_some()
}

/// Textures-kind file: split-DDS member or a raster
/// texture (.tif/.tiff — material sources ship as TIFF).
#[must_use]
pub fn is_texture_file(inner: &str) -> bool {
    is_split_dds_member(inner)
        || crate::util::ends_with_ignore_case(inner, ".tif")
        || crate::util::ends_with_ignore_case(inner, ".tiff")
}

/// Raster image the big preview decodes directly
/// (png/jpg/jpeg/tga/bmp/webp; `.tif`/`.tiff` ride the
/// texture path in [`is_texture_file`]). Same format set
/// the `image` decoder is built with — no extension here
/// that decode would refuse.
#[must_use]
pub fn is_raster_image_file(inner: &str) -> bool {
    let ext = extension_of(inner);
    ["png", "jpg", "jpeg", "tga", "bmp", "webp"]
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// Textures-kind file: DDS/TIF texture or a raster image
/// — both get the big preview (fit/zoom/checkerboard/
/// channel) in the Textures detail, so the kind's preset
/// filter lists both families.
#[must_use]
pub fn is_textures_kind_file(inner: &str) -> bool {
    is_texture_file(inner) || is_raster_image_file(inner)
}

/// The Textures kind's preset type filter: every
/// [`is_textures_kind_file`] extension. One home so the
/// first-visit preset, goto preset and source-reset
/// preset cannot drift apart.
pub const TEXTURES_TYPE_FILTER: &str = "dds,dds.*,tif,tiff,png,jpg,jpeg,tga,bmp,webp";

/// Files a clone/extract of `selected` must carry: a split
/// DDS is one texture, so cloning any part clones the whole
/// set from the same source (same pak, or same loose folder);
/// anything else clones alone. Main `.dds` first.
#[must_use]
pub fn clone_set(entries: &[IndexedFile], selected: &IndexedFile) -> Vec<IndexedFile> {
    let Some(base) = split_dds_base_ref(&selected.inner) else {
        return vec![selected.clone()];
    };
    let same_source = |e: &IndexedFile| match (&e.pak, &selected.pak) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (None, None) => {
            e.loose.as_ref().and_then(|p| p.parent())
                == selected.loose.as_ref().and_then(|p| p.parent())
        }
        _ => false,
    };
    let mut set: Vec<IndexedFile> = entries
        .iter()
        .filter(|e| {
            same_source(e)
                && split_dds_base_ref(&e.inner).is_some_and(|b| b.eq_ignore_ascii_case(base))
        })
        .cloned()
        .collect();
    if set.is_empty() {
        return vec![selected.clone()];
    }
    set.sort_by_key(|e| e.inner.len());
    set
}

/// One Textures-list row: a whole split set (or a lone
/// raster texture) collapsed from its member rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureSetRow {
    /// Index into the entry list of the representative
    /// member (main `.dds` preferred, then alpha main,
    /// then the smallest part): selecting the row opens
    /// this entry, whose detail carries the whole set.
    pub representative: usize,
    /// Summed size of the members present in the input.
    pub total_size: u64,
    /// Members present in the input.
    pub parts: u32,
}

/// Collapse filtered index rows to one row per split-DDS
/// set, preserving first-occurrence order. Grouping matches
/// [`clone_set`]'s same-source rule (same pak, or same
/// loose folder) plus the set base, case-insensitively, so
/// the same inner path in two paks stays two rows. Raster
/// textures and non-DDS rows are their own row. Runs once
/// per filter change (the GUI caches it); a search that
/// matches only one part still yields its set's row, with
/// that part as representative when no main matched.
#[must_use]
pub fn texture_set_rows(entries: &[IndexedFile], indices: &[usize]) -> Vec<TextureSetRow> {
    use std::collections::HashMap;
    let mut rows: Vec<TextureSetRow> = Vec::new();
    let mut ranks: Vec<(u8, u32)> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    // Index order groups a set's members adjacently (sorted
    // inners per source), so the previous row is the common
    // case: no key allocation or hash for it. Measured
    // 2026-12-30, synthetic 64k rows / 16k sets:
    // 27.9 ms hash-only -> 15.6 ms with this fast path.
    let mut prev: Option<(usize, usize)> = None; // (entry, row)
    for &idx in indices {
        let entry = &entries[idx];
        if let Some((prev_idx, row)) = prev
            && same_texture_set(&entries[prev_idx], entry)
        {
            let rank =
                crate::tex::set::part_kind(&entry.inner).map_or((5, 0), |(_, kind)| kind.rank());
            rows[row].total_size += entry.size;
            rows[row].parts += 1;
            if rank < ranks[row] {
                ranks[row] = rank;
                rows[row].representative = idx;
            }
            prev = Some((idx, row));
            continue;
        }
        let (key, rank) = match crate::tex::set::part_kind(&entry.inner) {
            Some((base, kind)) => {
                let origin = match (&entry.pak, &entry.loose) {
                    (Some(pak), _) => format!("pak:{}", pak.display()),
                    (None, Some(loose)) => format!(
                        "loose:{}",
                        loose
                            .parent()
                            .map_or_else(String::new, |p| p.display().to_string())
                    ),
                    (None, None) => format!("source:{}", entry.source),
                };
                (
                    format!("{origin}\0{}", base.to_ascii_lowercase()),
                    kind.rank(),
                )
            }
            None => (
                format!(
                    "file:{}\0{}",
                    entry.source,
                    entry.inner.to_ascii_lowercase()
                ),
                (5, 0),
            ),
        };
        if let Some(&row) = by_key.get(&key) {
            rows[row].total_size += entry.size;
            rows[row].parts += 1;
            if rank < ranks[row] {
                ranks[row] = rank;
                rows[row].representative = idx;
            }
            prev = Some((idx, row));
        } else {
            by_key.insert(key, rows.len());
            rows.push(TextureSetRow {
                representative: idx,
                total_size: entry.size,
                parts: 1,
            });
            ranks.push(rank);
            prev = Some((idx, rows.len() - 1));
        }
    }
    rows
}

/// Stem of a texture inner path for cross-source matching:
/// `tex/x.dds.1`/`tex/x.tif` -> `tex/x`.
fn texture_stem(inner: &str) -> &str {
    if let Some((base, _)) = crate::tex::set::part_kind(inner) {
        return &base[..base.len() - 4]; // ".dds", any casing
    }
    for ext in [
        ".tiff", ".tif", ".png", ".jpg", ".jpeg", ".tga", ".bmp", ".webp",
    ] {
        if crate::util::ends_with_ignore_case(inner, ext) {
            return &inner[..inner.len() - ext.len()];
        }
    }
    inner
}

/// Find the texture set for `base_inner` (`tex/x.dds`) in
/// another source's index (compare vanilla vs mod): same
/// stem case-insensitively, loose main preferred over pak
/// mains (a loose override is what the game loads), then
/// the last pak main (lexicographic pak order, last wins),
/// then alpha-only/raster. Empty when absent — never a
/// same-stem texture from another folder.
#[must_use]
pub fn find_texture_set(entries: &[IndexedFile], base_inner: &str) -> Vec<IndexedFile> {
    use crate::tex::set::PartKind;
    let stem = texture_stem(base_inner);
    let mut best: Option<(u8, usize)> = None;
    for (index, entry) in entries.iter().enumerate() {
        if !(is_texture_file(&entry.inner) || is_raster_image_file(&entry.inner))
            || !texture_stem(&entry.inner).eq_ignore_ascii_case(stem)
        {
            continue;
        }
        let rank = match crate::tex::set::part_kind(&entry.inner) {
            Some((_, PartKind::Main)) if entry.loose.is_some() => 0,
            Some((_, PartKind::Main)) => 1,
            Some((_, PartKind::AlphaMain)) => 2,
            Some(_) => 3,
            None => 4, // raster (.tif/.png/.jpg/…)
        };
        // Lower rank wins; within a rank the later entry
        // wins (pak load order).
        if best.is_none_or(|(best_rank, _)| rank <= best_rank) {
            best = Some((rank, index));
        }
    }
    match best {
        Some((_, index)) => clone_set(entries, &entries[index]),
        None => Vec::new(),
    }
}

/// Group filtered index rows into whole texture sets, one
/// pass: members of a set (same source + base, as
/// [`texture_set_rows`]) stay together in first-occurrence
/// order, raster textures are singletons. Bulk export
/// groups once instead of `clone_set`-scanning the index
/// per set. Members absent from `indices` are absent from
/// the set (a search that filtered parts out yields a
/// partial set, which export then reports, never pads).
#[must_use]
pub fn texture_sets(entries: &[IndexedFile], indices: &[usize]) -> Vec<Vec<IndexedFile>> {
    use std::collections::HashMap;
    let mut sets: Vec<Vec<IndexedFile>> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for &idx in indices {
        let entry = &entries[idx];
        let key = match crate::tex::set::part_kind(&entry.inner) {
            Some((base, _)) => {
                let origin = match (&entry.pak, &entry.loose) {
                    (Some(pak), _) => format!("pak:{}", pak.display()),
                    (None, Some(loose)) => format!(
                        "loose:{}",
                        loose
                            .parent()
                            .map_or_else(String::new, |p| p.display().to_string())
                    ),
                    (None, None) => format!("source:{}", entry.source),
                };
                format!("{origin}\0{}", base.to_ascii_lowercase())
            }
            None => format!(
                "file:{}\0{}",
                entry.source,
                entry.inner.to_ascii_lowercase()
            ),
        };
        if let Some(&row) = by_key.get(&key) {
            sets[row].push(entry.clone());
        } else {
            by_key.insert(key, sets.len());
            sets.push(vec![entry.clone()]);
        }
    }
    sets
}

/// Whether two indexed files are members of the same
/// split-DDS set (same source, same base) — the row
/// highlight mapping when selection landed on a part.
#[must_use]
pub fn same_texture_set(a: &IndexedFile, b: &IndexedFile) -> bool {
    let (Some((base_a, _)), Some((base_b, _))) = (
        crate::tex::set::part_kind(&a.inner),
        crate::tex::set::part_kind(&b.inner),
    ) else {
        return a.same_location(b);
    };
    if !base_a.eq_ignore_ascii_case(base_b) {
        return false;
    }
    match (&a.pak, &b.pak) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y) || x == y,
        (None, None) => {
            a.loose.as_ref().and_then(|p| p.parent()) == b.loose.as_ref().and_then(|p| p.parent())
        }
        _ => false,
    }
}

/// Write `bytes` to `base/<inner>` preserving the inner path
/// (known KCD2 segments in canonical casing), creating
/// directories. Returns `Ok(false)` without writing when the
/// target exists and `overwrite` is false (the GUI confirms,
/// then retries with `overwrite`).
pub fn write_preserving(base: &Path, inner: &str, bytes: &[u8], overwrite: bool) -> Result<bool> {
    crate::pak::write_file_under(
        base,
        &crate::paths::canonical_inner_path(inner),
        bytes,
        overwrite,
    )
}

/// Write a set (split-DDS clone/extract) preserving inner
/// paths: every target is preflighted before the first write,
/// so a member blocked by a folder/file/symlink fails the set
/// with nothing written. `Ok(false)` = a target exists and
/// `overwrite` is false (nothing written; GUI confirms first).
pub fn write_preserving_set(
    base: &Path,
    files: &[(String, Vec<u8>)],
    overwrite: bool,
) -> Result<bool> {
    for (inner, _) in files {
        let target =
            crate::pak::check_write_under(base, &crate::paths::canonical_inner_path(inner))?;
        if !overwrite && target.exists() {
            return Ok(false);
        }
    }
    for (inner, bytes) in files {
        write_preserving(base, inner, bytes, overwrite)?;
    }
    Ok(true)
}

/// Generic XML document for the Files editor: any
/// well-formed XML, verbatim attributes, unknown elements
/// preserved.
///
/// Round-trip stage 2: when the trivia tree accepts the
/// document (and its projection matches the semantic
/// model), an edited save patches only the form/text edits
/// into the original bytes — comments, mixed text,
/// interleaved unknowns, layout, declaration encoding,
/// BOM, CRLF and UTF-16 all survive in position, and
/// `lossy` is empty. Shapes only the forgiving loader
/// accepts (invalid `--` in a comment, `]]>` in text, …)
/// fall back to the canonical serializer with the full
/// lossy-shape warnings, exactly as before.
#[derive(Debug, Clone)]
pub struct GenericXml {
    pub has_declaration: bool,
    pub root: XmlNode,
    /// Lossy shapes an edited save drops/moves, as warning
    /// strings; empty when the trivia tree carries the
    /// document (see [`Self::preserves_trivia`]).
    pub lossy: Vec<String>,
    /// Original document as a trivia tree; `None` on
    /// fallback.
    trivia: Option<crate::xml::trivia::TriviaDoc>,
    /// Baseline projection (built lazily on the first
    /// edited serialize, so opening a file does not pay
    /// for a second model clone) and the last trivia
    /// render, keyed by exact root equality: serialize is
    /// called per edit and per dirty-check frame, and
    /// patching a large document each time would jank the
    /// editor. Interior mutability because serialize takes
    /// `&self` everywhere.
    render_state: std::cell::RefCell<RenderState>,
}

#[derive(Debug, Clone, Default)]
struct RenderState {
    baseline: Option<XmlNode>,
    cached: Option<CachedRender>,
}

#[derive(Debug, Clone)]
struct CachedRender {
    root: XmlNode,
    text: String,
    bytes: Vec<u8>,
}

/// Semantic equality: same declaration presence and same
/// projection. Original layout/trivia is not identity —
/// an edited document equals its reparse.
impl PartialEq for GenericXml {
    fn eq(&self, other: &Self) -> bool {
        self.has_declaration == other.has_declaration && self.root == other.root
    }
}

impl GenericXml {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let root = crate::xml::parse_str(&text)?;
        // Trivia from the original bytes, so UTF-16/BOM
        // render back exactly.
        let trivia = crate::xml::trivia::TriviaDoc::parse_bytes(bytes).ok();
        let mut doc = Self::from_parts(&text, root, trivia, None);
        if doc.trivia.is_none() {
            // Warnings from the original bytes, so
            // BOM/UTF-16/CRLF count even though the decoded
            // text no longer shows them.
            doc.lossy = crate::xml::lossy_warnings(bytes);
        }
        Some(doc)
    }

    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let root = crate::xml::parse_str(text)?;
        let trivia = crate::xml::trivia::TriviaDoc::parse_str(text).ok();
        Some(Self::from_parts(text, root, trivia, None))
    }

    /// Text-editor parse: detailed errors (line/column)
    /// instead of the loader's bare `None`.
    pub fn parse_str_detailed(text: &str) -> std::result::Result<Self, crate::xml::XmlParseError> {
        let (root, shapes) = crate::xml::parse_str_detailed_lossy(text)?;
        let trivia = crate::xml::trivia::TriviaDoc::parse_str(text).ok();
        Ok(Self::from_parts(text, root, trivia, Some(&shapes)))
    }

    fn from_parts(
        text: &str,
        root: XmlNode,
        trivia: Option<crate::xml::trivia::TriviaDoc>,
        shapes: Option<&[crate::xml::LossyShape]>,
    ) -> Self {
        let root = crate::xml::clean_node_owned(root);
        // Trivia carries the document only when it parses
        // and projects to exactly this model; anything else
        // keeps the old serializer + warnings (no silent
        // behaviour change for forgiving-loader shapes).
        let trivia = trivia.filter(|doc| {
            doc.root()
                .is_some_and(|trivia_root| trivia_root.projection_eq(&root))
        });
        let lossy = if trivia.is_some() {
            Vec::new()
        } else {
            match shapes {
                Some(shapes) => shapes
                    .iter()
                    .filter(|shape| {
                        !matches!(
                            shape,
                            crate::xml::LossyShape::Bom | crate::xml::LossyShape::Crlf
                        )
                    })
                    .map(crate::xml::LossyShape::describe)
                    .collect(),
                None => crate::xml::lossy_warnings(text.as_bytes()),
            }
        };
        GenericXml {
            has_declaration: crate::xml::has_declaration(text),
            root,
            lossy,
            trivia,
            render_state: std::cell::RefCell::new(RenderState::default()),
        }
    }

    /// Whether an edited save preserves the original
    /// document's trivia (comments/layout/encoding) instead
    /// of reserializing canonically.
    #[must_use]
    pub const fn preserves_trivia(&self) -> bool {
        self.trivia.is_some()
    }

    #[must_use]
    pub fn serialize(&self) -> String {
        match &self.trivia {
            Some(_) => {
                self.ensure_render_cache();
                self.render_state
                    .borrow()
                    .cached
                    .as_ref()
                    .expect("cache filled")
                    .text
                    .clone()
            }
            None => crate::formats::serialize_root(&self.root, self.has_declaration),
        }
    }

    /// Bytes an edited save/clone writes: the trivia render
    /// in the original encoding/BOM, or the canonical
    /// serializer's UTF-8 on fallback.
    #[must_use]
    pub fn serialize_bytes(&self) -> Vec<u8> {
        match &self.trivia {
            Some(_) => {
                self.ensure_render_cache();
                self.render_state
                    .borrow()
                    .cached
                    .as_ref()
                    .expect("cache filled")
                    .bytes
                    .clone()
            }
            None => self.serialize().into_bytes(),
        }
    }

    fn ensure_render_cache(&self) {
        {
            let state = self.render_state.borrow();
            if state
                .cached
                .as_ref()
                .is_some_and(|cached| cached.root == self.root)
            {
                return;
            }
        }
        let doc = self.trivia.as_ref().expect("trivia checked by caller");
        let unedited = doc
            .root()
            .is_some_and(|root| root.projection_eq(&self.root));
        let (text, bytes) = if unedited {
            let text = doc.render();
            let bytes = doc.encode_rendered(&text);
            (text, bytes)
        } else {
            let mut state = self.render_state.borrow_mut();
            let baseline = state.baseline.get_or_insert_with(|| {
                doc.root()
                    .map(crate::xml::trivia::TriviaElement::to_xml_node)
                    .unwrap_or_default()
            });
            let mut patched = doc.clone();
            patched.sync_from_projection(baseline, &self.root);
            drop(state);
            let text = patched.render();
            let bytes = patched.encode_rendered(&text);
            (text, bytes)
        };
        self.render_state.borrow_mut().cached = Some(CachedRender {
            root: self.root.clone(),
            text,
            bytes,
        });
    }

    /// Novel shapes vs the known-shape registry; empty for
    /// registry-conforming roots, a note for unknown roots
    /// (still editable — the registry is findings, not a gate).
    #[must_use]
    pub fn novel_shapes(&self) -> Vec<String> {
        match crate::formats::GameXml::from_root(&self.root, self.has_declaration) {
            Some(doc) => doc.novel_shapes(),
            None => vec![format!(
                "root <{}> not in the known-shape registry",
                self.root.tag
            )],
        }
    }
}

#[cfg(test)]
mod tests;
