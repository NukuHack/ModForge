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

/// One indexed file: a pak entry or a loose file. Per-row
/// allocations are kept to `inner` (+ loose path): the pak
/// path and source label are shared `Arc`s per pak, kind is a
/// `&'static str` computed once, and there is no lowercased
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
    kind: &'static str,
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
    pub const fn kind(&self) -> &'static str {
        self.kind
    }

    /// Extension suggests XML content worth structured editing.
    #[must_use]
    pub fn is_xml_like(&self) -> bool {
        self.kind == "XML"
    }

    /// Path filter match: case-insensitive substring over the
    /// inner path or the source label, no allocations.
    #[must_use]
    pub fn matches_path(&self, needle: &str) -> bool {
        needle.is_empty()
            || crate::util::contains_ignore_case(&self.inner, needle)
            || crate::util::contains_ignore_case(&self.source, needle)
    }

    /// Type filter match: extension or kind, case-insensitive.
    /// Comma-separated alternatives match any of them (`lua,ent`
    /// for the Browser Scripts preset, `dds,dds.*` for split
    /// textures); blank alternatives are ignored, so an all-blank
    /// needle matches everything like the empty one.
    #[must_use]
    pub fn matches_type(&self, needle: &str) -> bool {
        TypeFilter::parse(needle).matches(self)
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
    alts: Vec<String>,
}

impl TypeFilter {
    #[must_use]
    pub fn parse(needle: &str) -> Self {
        TypeFilter {
            alts: needle
                .split(',')
                .map(|alt| alt.trim().to_ascii_lowercase())
                .filter(|alt| !alt.is_empty())
                .collect(),
        }
    }

    /// No alternatives: matches everything, like empty text.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.alts.is_empty()
    }

    #[must_use]
    pub fn matches(&self, file: &IndexedFile) -> bool {
        self.alts.is_empty()
            || self.alts.iter().any(|alt| {
                file.extension().eq_ignore_ascii_case(alt) || file.kind.eq_ignore_ascii_case(alt)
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

fn kind_of(inner: &str) -> &'static str {
    // Lowercase the short extension into a stack buffer and
    // match once, instead of scanning option lists with
    // case-insensitive compares per row (~1M rows at load).
    let ext = extension_of(inner);
    let mut buf = [0u8; 16];
    if ext.len() > buf.len() {
        return "Binary";
    }
    for (dst, src) in buf.iter_mut().zip(ext.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    match std::str::from_utf8(&buf[..ext.len()]).unwrap_or("") {
        "xml" | "ent" | "mtl" | "adb" | "manifest" | "ui" | "bspace" | "comb" | "chrparams"
        | "cdf" | "animevents" | "xsd" => "XML",
        "lua" => "Lua",
        "json" => "JSON",
        "txt" | "cfg" | "md" | "properties" | "csv" | "ini" | "log" => "Text",
        "dds" | "dds.*" | "png" | "jpg" | "jpeg" | "tga" | "bmp" | "tif" | "tiff" => {
            "Texture/Image"
        }
        "ogg" | "wav" | "mp3" | "fsb" | "bank" => "Audio",
        "bk2" | "mp4" | "webm" | "usm" => "Video",
        "cgf" | "cgfm" | "cga" | "cax" | "chr" | "skin" | "mesh" => "Mesh",
        "anm" | "caf" | "dba" => "Animation",
        "tbl" => "Binary table",
        "pak" | "zip" | "rar" | "7z" => "Archive",
        _ => "Binary",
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
        if crate::util::ends_with_ignore_case(&root.to_string_lossy(), ".pak")
            || crate::util::ends_with_ignore_case(&root.to_string_lossy(), ".zip")
        {
            let source = root
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let (entries, skipped) = index_pak(root, &source);
            return (entries, skipped);
        }
        let size = std::fs::metadata(root).map_or(0, |m| m.len());
        let inner = root
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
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
                .map_or(rel, |r| r.to_string_lossy().replace('\\', "/"));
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
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(paks.len().max(1));
    let mut results: Vec<Option<(Vec<IndexedFile>, usize)>> =
        (0..paks.len()).map(|_| None).collect();
    let partials: Vec<Vec<(usize, Vec<IndexedFile>, usize)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let pos = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&slot) = order.get(pos) else {
                            break;
                        };
                        let (_, pak, source) = &paks[slot];
                        let (entries, skipped) = index_pak(pak, source);
                        mine.push((slot, entries, skipped));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for (slot, entries, pak_skipped) in partials.into_iter().flatten() {
        results[slot] = Some((entries, pak_skipped));
    }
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

/// Owned [`split_dds_base_ref`].
#[must_use]
pub fn split_dds_base(inner: &str) -> Option<String> {
    split_dds_base_ref(inner).map(str::to_owned)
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

/// Where cloning `inner` into a mod lands:
/// `<mod>/Data/<inner>` (existing `data/` spelling kept,
/// known inner segments canonicalized), path-safety checked.
#[must_use]
pub fn clone_target(mod_folder: &Path, inner: &str) -> Option<PathBuf> {
    crate::pak::safe_join(
        &crate::paths::existing_child_ci(mod_folder, "Data"),
        &crate::paths::canonical_inner_path(inner),
    )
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

/// Generic XML document for the Files editor: any well-formed
/// XML, verbatim attributes, unknown elements preserved.
/// Round-trip is semantic; `lossy` names what an edited save
/// drops/moves (comments, mixed text, …) so it is never
/// silent. An unedited save-as/clone writes raw bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct GenericXml {
    pub has_declaration: bool,
    pub root: XmlNode,
    /// Lossy shapes of the original bytes (see
    /// [`crate::xml::lossy_shapes`]), as warning strings.
    pub lossy: Vec<String>,
}

impl GenericXml {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        let mut doc = Self::parse_str(&text)?;
        // From the original bytes, so BOM/UTF-16/CRLF count
        // even though the decoded text no longer shows them.
        doc.lossy = crate::xml::lossy_warnings(bytes);
        Some(doc)
    }

    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let root = crate::xml::parse_str(text)?;
        Some(GenericXml {
            has_declaration: text
                .trim_start_matches('\u{feff}')
                .trim_start()
                .starts_with("<?xml"),
            root: crate::xml::clean_node(&root),
            lossy: crate::xml::lossy_warnings(text.as_bytes()),
        })
    }

    #[must_use]
    pub fn serialize(&self) -> String {
        crate::formats::serialize_root(&self.root, self.has_declaration)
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
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("modforge-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn index_pak_and_loose_without_decompressing() {
        let dir = fixture("index");
        let data = dir.join("Data");
        std::fs::create_dir_all(data.join("Libs/Tables")).unwrap();
        crate::pak::write_pak(
            &data.join("Tables.pak"),
            &[
                (
                    "Libs/Tables/rpg/perk.xml".to_owned(),
                    b"<database/>".to_vec(),
                ),
                ("Libs/Tables/rpg/perk.tbl".to_owned(), vec![0u8; 3]),
            ],
        )
        .unwrap();
        std::fs::write(data.join("Libs/Tables/loose.xml"), b"<x/>").unwrap();
        std::fs::write(dir.join("mod.manifest"), b"<kcd_mod/>").unwrap();

        // Mod root: loose under Data/ is Data-relative.
        let (index, skipped) = collect_file_index(&dir);
        assert_eq!(skipped, 0);
        let inners: Vec<&str> = index.iter().map(|f| f.inner.as_str()).collect();
        assert!(inners.contains(&"Libs/Tables/rpg/perk.xml"), "{inners:?}");
        assert!(inners.contains(&"Libs/Tables/loose.xml"), "{inners:?}");
        assert!(inners.contains(&"mod.manifest"), "{inners:?}");
        let perk = index
            .iter()
            .find(|f| f.inner.ends_with("/perk.xml"))
            .unwrap();
        assert_eq!(&*perk.source, "Data/Tables.pak");
        assert_eq!(perk.size, 11);
        assert_eq!(perk.kind(), "XML");
        assert_eq!(read_indexed(perk).unwrap(), b"<database/>");
        let tbl = index.iter().find(|f| f.extension() == "tbl").unwrap();
        assert_eq!(tbl.kind(), "Binary table");

        // Lowercase data/ mod folder: loose inner is still
        // Data-relative, not `data/…`.
        let lower = fixture("index-lower");
        std::fs::create_dir_all(lower.join("data/Libs")).unwrap();
        std::fs::write(lower.join("data/Libs/loose.xml"), b"<x/>").unwrap();
        let (index, _) = collect_file_index(&lower);
        assert!(
            index.iter().any(|f| f.inner == "Libs/loose.xml"),
            "{:?}",
            index.iter().map(|f| &f.inner).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&lower);

        // Nonexistent root: skipped, not an empty index.
        let (none, skipped) = collect_file_index(&dir.join("no-such-place"));
        assert_eq!((none.len(), skipped), (0, 1));

        // Data root directly.
        let (index, _) = collect_file_index(&data);
        assert!(index
            .iter()
            .any(|f| &*f.source == "Tables.pak" && f.inner == "Libs/Tables/rpg/perk.xml"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clone_and_extract_preserve_paths_and_respect_overwrite() {
        let dir = fixture("clone");
        let mod_folder = dir.join("my_mod");
        let target = clone_target(&mod_folder, "Libs/Tables/rpg/perk.xml").unwrap();
        assert_eq!(target, mod_folder.join("Data/Libs/Tables/rpg/perk.xml"));
        assert!(clone_target(&mod_folder, "../escape.xml").is_none());
        let data = mod_folder.join("Data");
        assert!(write_preserving(&data, "Libs/Tables/rpg/perk.xml", b"one", false).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        // Existing file + no overwrite = no write.
        assert!(!write_preserving(&data, "Libs/Tables/rpg/perk.xml", b"two", false).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        assert!(write_preserving(&data, "Libs/Tables/rpg/perk.xml", b"two", true).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        write_preserving(&data, "../escape.xml", b"x", true).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_set_preflight_blocks_half_written_clone() {
        // Fault injection: second set member's target is a
        // folder. The set must fail before the first member
        // lands (half-cloned split-DDS), and a folder target is
        // an error even without overwrite (not an overwrite
        // prompt that then fails).
        let dir = fixture("write-set");
        let base = dir.join("Data");
        std::fs::create_dir_all(base.join("tex/x.dds.1")).unwrap();
        let set = vec![
            ("tex/x.dds".to_owned(), b"main".to_vec()),
            ("tex/x.dds.1".to_owned(), b"part".to_vec()),
        ];
        let err = write_preserving_set(&base, &set, true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("folder is in the way"), "{err}");
        assert!(
            !base.join("tex/x.dds").exists(),
            "first member must not land when a later one is blocked"
        );
        // Parent component is a file: same preflight.
        std::fs::write(base.join("blocker"), b"file").unwrap();
        let err = write_preserving_set(
            &base,
            &[("blocker/inner.xml".to_owned(), b"x".to_vec())],
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("not a folder"), "{err}");
        // Single write onto a folder errors, never Ok(false).
        write_preserving(&base, "tex/x.dds.1", b"x", false).unwrap_err();
        // Existing member + no overwrite: nothing written.
        std::fs::write(base.join("tex/exists.dds"), b"old").unwrap();
        let set = vec![
            ("tex/new.dds".to_owned(), b"new".to_vec()),
            ("tex/exists.dds".to_owned(), b"clobber".to_vec()),
        ];
        assert!(!write_preserving_set(&base, &set, false).unwrap());
        assert!(!base.join("tex/new.dds").exists());
        assert_eq!(std::fs::read(base.join("tex/exists.dds")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matches_type_accepts_comma_alternatives() {
        let file = |inner: &str| IndexedFile::new(None, "loose".into(), inner.to_owned(), 1, None);
        // Browser generic-view presets.
        assert!(file("Scripts/a.lua").matches_type("lua,ent"));
        assert!(file("Entities/b.ent").matches_type("lua,ent"));
        assert!(!file("Libs/c.xml").matches_type("lua,ent"));
        assert!(file("Objects/tex.dds").matches_type("dds,dds.*"));
        assert!(file("Objects/tex.dds.1").matches_type("dds,dds.*"));
        assert!(file("Objects/tex.dds.a").matches_type("dds,dds.*"));
        assert!(!file("Objects/tex.png").matches_type("dds,dds.*"));
        // Not split parts: real extension/kind win (the old
        // ".dds." substring test claimed these as textures).
        assert!(!file("Objects/tex.dds.bak").matches_type("dds,dds.*"));
        assert_eq!(file("Objects/tex.dds.bak").extension(), "bak");
        assert_eq!(file("Objects/tex.dds.1.png").extension(), "png");
        // Single needle, kind match, blanks, case: unchanged.
        assert!(file("Libs/c.mtl").matches_type("xml"));
        assert!(file("Dialog/d.ogg").matches_type("Audio"));
        assert!(file("Libs/c.xml").matches_type(""));
        assert!(file("Libs/c.xml").matches_type(" , "));
        assert!(file("Scripts/a.lua").matches_type(" LUA , ent "));
    }

    /// Synthetic base-game-scale filter benchmark (1M rows):
    /// `cargo test --release -p modforge-core bench_type_filter -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark, run manually in release"]
    fn bench_type_filter() {
        let exts = ["dds", "dds.1", "xml", "lua", "cgf", "ogg", "mtl", "adb"];
        let entries: Vec<IndexedFile> = (0..1_000_000)
            .map(|i| {
                IndexedFile::new(
                    None,
                    "Data/Textures.pak".into(),
                    format!("Objects/area{}/tex_{i}.{}", i % 97, exts[i % exts.len()]),
                    1024,
                    None,
                )
            })
            .collect();
        // Pre-optimization algorithm, replicated for the
        // before/after comparison: split+trim the needle and
        // recompute the extension for every row.
        let old_matches = |e: &IndexedFile, needle: &str| {
            let mut any = false;
            for alt in needle.split(',') {
                let alt = alt.trim();
                if alt.is_empty() {
                    continue;
                }
                any = true;
                if extension_of(&e.inner).eq_ignore_ascii_case(alt)
                    || e.kind.eq_ignore_ascii_case(alt)
                {
                    return true;
                }
            }
            !any
        };
        for needle in ["dds,dds.*", "xml", "lua,ent", "audio"] {
            let start = std::time::Instant::now();
            let mut hits = 0usize;
            for _ in 0..5 {
                hits = entries.iter().filter(|e| old_matches(e, needle)).count();
            }
            eprintln!(
                "old matches_type {needle:?}: {:?}/scan, {hits} hits",
                start.elapsed() / 5
            );
            let start = std::time::Instant::now();
            let mut hits = 0usize;
            let filter = TypeFilter::parse(needle);
            for _ in 0..5 {
                hits = entries.iter().filter(|e| filter.matches(e)).count();
            }
            eprintln!(
                "matches_type {needle:?}: {:?}/scan, {hits} hits",
                start.elapsed() / 5
            );
        }
        let start = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..5 {
            hits = entries
                .iter()
                .filter(|e| e.matches_path("tex_9999"))
                .count();
        }
        eprintln!("matches_path: {:?}/scan, {hits} hits", start.elapsed() / 5);
        // Pre-optimization contains_ignore_case replica
        // (every window compared) vs the candidate scan.
        let old_contains = |h: &str, n: &str| {
            h.as_bytes()
                .windows(n.len())
                .any(|w| w.eq_ignore_ascii_case(n.as_bytes()))
        };
        for needle in ["tex_9999", "area42", "zzz_no_match"] {
            let start = std::time::Instant::now();
            let mut hits = 0usize;
            for _ in 0..5 {
                hits = entries
                    .iter()
                    .filter(|e| old_contains(&e.inner, needle))
                    .count();
            }
            eprintln!(
                "old contains {needle:?}: {:?}/scan, {hits} hits",
                start.elapsed() / 5
            );
            let start = std::time::Instant::now();
            for _ in 0..5 {
                hits = entries
                    .iter()
                    .filter(|e| crate::util::contains_ignore_case(&e.inner, needle))
                    .count();
            }
            eprintln!(
                "contains {needle:?}: {:?}/scan, {hits} hits",
                start.elapsed() / 5
            );
        }
    }

    #[test]
    fn clone_set_carries_whole_split_dds() {
        let dir = fixture("clone-set");
        let data = dir.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        crate::pak::write_pak(
            &data.join("Textures.pak"),
            &[
                ("Objects/tex.dds".into(), b"main".to_vec()),
                ("Objects/tex.dds.1".into(), b"mip".to_vec()),
                ("Objects/tex.dds.a".into(), b"alpha".to_vec()),
                ("Objects/tex.dds.1a".into(), b"alpha-mip".to_vec()),
                ("Objects/other.dds".into(), b"other".to_vec()),
                ("Objects/readme.txt".into(), b"hi".to_vec()),
            ],
        )
        .unwrap();
        let (index, skipped) = collect_file_index(&data);
        assert_eq!(skipped, 0);
        // Cloning a part clones the set, main first.
        let part = index
            .iter()
            .find(|f| f.inner == "Objects/tex.dds.1")
            .unwrap();
        let set = clone_set(&index, part);
        let names: Vec<&str> = set.iter().map(|f| f.inner.as_str()).collect();
        assert_eq!(
            names,
            [
                "Objects/tex.dds",
                "Objects/tex.dds.1",
                "Objects/tex.dds.a",
                "Objects/tex.dds.1a"
            ]
        );
        // Non-DDS clones alone; canonical clone target.
        let readme = index
            .iter()
            .find(|f| f.inner.ends_with("readme.txt"))
            .unwrap();
        assert_eq!(clone_set(&index, readme).len(), 1);
        assert_eq!(
            clone_target(&dir.join("my_mod"), "libs/ui/textures/icons/a.dds").unwrap(),
            dir.join("my_mod/Data/Libs/UI/Textures/Icons/a.dds")
        );
        assert_eq!(split_dds_base("x.dds.12a").as_deref(), Some("x.dds"));
        assert_eq!(split_dds_base_ref("x.dds.a"), Some("x.dds"));
        assert_eq!(split_dds_base_ref("x.dds.1aa"), None);
        assert_eq!(split_dds_base_ref("x.ddsa"), None);
        assert_eq!(split_dds_base_ref("x.dds."), None);
        assert_eq!(split_dds_base_ref("a.dds.1/b.png"), None);
        assert_eq!(split_dds_base("x.dds.bak"), None);
        assert_eq!(split_dds_base("x.png"), None);
        // length-changing lowercase (İ) before .dds must not mis-slice
        assert_eq!(split_dds_base("İx.DDS.1A").as_deref(), Some("İx.DDS"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_xml_edits_and_novel_shapes() {
        let mut doc = GenericXml::parse_str(
            "<?xml version=\"1.0\"?><Head><Pose name=\"a\" weight=\"1\">text</Pose></Head>",
        )
        .unwrap();
        assert!(doc.has_declaration);
        doc.root.children[0].set_attr("weight", "2");
        let text = doc.serialize();
        assert!(text.contains("weight=\"2\""), "{text}");
        assert_eq!(GenericXml::parse_str(&text).unwrap(), doc);
        let unknown = GenericXml::parse_str("<Whatever a=\"1\"/>").unwrap();
        assert_eq!(unknown.novel_shapes().len(), 1);
        assert!(GenericXml::parse_str("not xml").is_none());
    }
}
