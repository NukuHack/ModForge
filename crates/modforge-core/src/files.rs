//! Files page core: index every file in a source (game Data,
//! a mod folder, a folder, or a single pak/file) by name + size
//! without decompressing, read one on demand, and clone/extract
//! it preserving its inner path. Also the generic XML document
//! the Files editor edits (any well-formed XML; registry roots
//! additionally report novel shapes).

use crate::error::{Error, Result};
use crate::xml::XmlNode;
use std::path::{Path, PathBuf};

/// One indexed file: a pak entry or a loose file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    /// Pak the entry lives in; `None` for loose files.
    pub pak: Option<PathBuf>,
    /// Display source: pak path relative to the indexed root
    /// (or its file name), `"loose"` for loose files.
    pub source: String,
    /// Inner path (`Libs/Tables/rpg/perk.xml`), `/`-separated.
    /// Loose files under a mod/game `Data/` are relative to
    /// `Data/`, so clone targets line up with pak entries.
    pub inner: String,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Loose path on disk; `None` for pak entries.
    pub loose: Option<PathBuf>,
    /// Lowercased `source + inner` search haystack, built at
    /// index time (in the worker) so filtering 500k rows per
    /// keystroke stays a substring scan.
    pub search_text: String,
}

impl IndexedFile {
    fn new(
        pak: Option<PathBuf>,
        source: String,
        inner: String,
        size: u64,
        loose: Option<PathBuf>,
    ) -> Self {
        let search_text = format!("{source} {inner}").to_lowercase();
        IndexedFile {
            pak,
            source,
            inner,
            size,
            loose,
            search_text,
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

    /// Lowercased extension without the dot ("" when none).
    /// Split-DDS parts (`x.dds.1`) report `dds.*`.
    #[must_use]
    pub fn extension(&self) -> String {
        let file = self.inner.rsplit('/').next().unwrap_or(&self.inner);
        if file.to_ascii_lowercase().contains(".dds.") {
            return "dds.*".to_owned();
        }
        file.rfind('.')
            .filter(|&i| i > 0)
            .map_or_else(String::new, |i| file[i + 1..].to_ascii_lowercase())
    }

    /// Coarse kind for the detail pane / type filter.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self.extension().as_str() {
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

    /// Extension suggests XML content worth structured editing.
    #[must_use]
    pub fn is_xml_like(&self) -> bool {
        self.kind() == "XML"
    }
}

/// Index `root`: a single pak/file, or a directory tree (game
/// `Data/`, a mod folder, any folder). Pak entries are indexed
/// from the central directory only — nothing is decompressed.
/// Paks run in parallel across cores, largest first (the
/// Textures central directories alone are 65k entries).
/// Returns the index (sorted by source, then inner path) and
/// how many paks were unreadable.
pub fn collect_file_index(root: &Path) -> (Vec<IndexedFile>, usize) {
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
                "loose".to_owned(),
                inner,
                size,
                Some(root.to_path_buf()),
            )],
            0,
        );
    }
    // Mod/game root (has Data/): loose files under Data/ are
    // inner-relative to Data/; other loose files (mod.manifest…)
    // keep their root-relative path.
    let data_dir = root.join("Data");
    let has_data = data_dir.is_dir()
        && root
            .file_name()
            .is_none_or(|n| !n.eq_ignore_ascii_case("Data"));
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
            let inner = if has_data {
                path.strip_prefix(&data_dir)
                    .map_or_else(|_| rel.clone(), |r| r.to_string_lossy().replace('\\', "/"))
            } else {
                rel
            };
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            out.push(IndexedFile::new(
                None,
                "loose".to_owned(),
                inner,
                size,
                Some(path),
            ));
        }
    }
    paks.sort_by_key(|(size, _, _)| std::cmp::Reverse(*size));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(paks.len().max(1));
    let results: Vec<(Vec<IndexedFile>, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((_, pak, source)) = paks.get(slot) else {
                            break;
                        };
                        mine.push(index_pak(pak, source));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    let mut skipped = 0usize;
    for (entries, pak_skipped) in results {
        out.extend(entries);
        skipped += pak_skipped;
    }
    out.sort_by_cached_key(|f| (f.source.to_lowercase(), f.inner.to_lowercase()));
    (out, skipped)
}

fn index_pak(pak: &Path, source: &str) -> (Vec<IndexedFile>, usize) {
    match crate::pak::entry_index(pak) {
        Ok(entries) => (
            entries
                .into_iter()
                .map(|(inner, size)| {
                    IndexedFile::new(
                        Some(pak.to_path_buf()),
                        source.to_owned(),
                        inner,
                        size,
                        None,
                    )
                })
                .collect(),
            0,
        ),
        Err(_) => (Vec::new(), 1),
    }
}

/// Read one indexed file's bytes (loose read, or the single
/// pak entry). Oversized/missing entries are an error, never
/// a silent empty file.
pub fn read_indexed(file: &IndexedFile) -> Result<Vec<u8>> {
    if let Some(path) = &file.loose {
        return Ok(std::fs::read(path)?);
    }
    let Some(pak) = &file.pak else {
        return Err(Error::msg(format!("no source for {}", file.inner)));
    };
    crate::pak::read_entry(pak, &file.inner)?.ok_or_else(|| {
        Error::msg(format!(
            "{} not readable in {} (missing or over the size cap)",
            file.inner, file.source
        ))
    })
}

/// Where cloning `inner` into a mod lands:
/// `<mod>/Data/<inner>`, path-safety checked.
#[must_use]
pub fn clone_target(mod_folder: &Path, inner: &str) -> Option<PathBuf> {
    crate::pak::safe_join(&mod_folder.join("Data"), inner)
}

/// Write `bytes` to `base/<inner>` preserving the inner path,
/// creating directories. Returns `Ok(false)` without writing
/// when the target exists and `overwrite` is false (the GUI
/// confirms, then retries with `overwrite`).
pub fn write_preserving(base: &Path, inner: &str, bytes: &[u8], overwrite: bool) -> Result<bool> {
    crate::pak::write_file_under(base, inner, bytes, overwrite)
}

/// Generic XML document for the Files editor: any well-formed
/// XML, verbatim attributes, unknown elements preserved.
/// Round-trip is semantic (mixed text/comments can move or
/// drop), same caveat as the typed parsers.
#[derive(Debug, Clone, PartialEq)]
pub struct GenericXml {
    pub has_declaration: bool,
    pub root: XmlNode,
}

impl GenericXml {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = crate::xml::decode_bytes(bytes)?;
        Self::parse_str(&text)
    }

    #[must_use]
    pub fn parse_str(text: &str) -> Option<Self> {
        let root = crate::xml::parse_str(text)?;
        Some(GenericXml {
            has_declaration: text
                .trim_start_matches('\u{feff}')
                .trim_start()
                .starts_with("<?xml"),
            root: crate::formats::clean_node(&root),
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
        assert_eq!(perk.source, "Data/Tables.pak");
        assert_eq!(perk.size, 11);
        assert_eq!(perk.kind(), "XML");
        assert_eq!(read_indexed(perk).unwrap(), b"<database/>");
        let tbl = index.iter().find(|f| f.extension() == "tbl").unwrap();
        assert_eq!(tbl.kind(), "Binary table");

        // Data root directly.
        let (index, _) = collect_file_index(&data);
        assert!(index
            .iter()
            .any(|f| f.source == "Tables.pak" && f.inner == "Libs/Tables/rpg/perk.xml"));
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
