//! PAK files are plain ZIP archives. Writing: deflate level 9, empty
//! comment, entry time clamped to the ZIP epoch, `/` separators, entries
//! sorted by name (Java used filesystem walk order; sorted is deterministic
//! and the game does not care).

use crate::error::{Error, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[must_use]
pub fn is_zip_like(path: &Path) -> bool {
    let name = path.to_string_lossy().to_lowercase();
    if name.ends_with(".zip") || name.ends_with(".pak") {
        return true;
    }
    let mut buf = [0u8; 4];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut buf)) {
        Ok(()) => buf == *b"PK\x03\x04",
        Err(_) => false,
    }
}

pub struct PakEntry {
    pub name: String,
    pub data: Vec<u8>,
}

const MAX_PAK_ENTRIES: usize = 200_000;
const MAX_PAK_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PAK_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Read file entries of a pak/zip whose normalized name passes `keep`
/// (filtering happens before decompression). Sizes are capped so a crafted
/// pak in Mods/ cannot OOM the app during a scan.
pub fn read_entries_filtered(path: &Path, keep: impl Fn(&str) -> bool) -> Result<Vec<PakEntry>> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file)?;
    if zip.len() > MAX_PAK_ENTRIES {
        return Err(Error::msg("pak has too many entries"));
    }
    let mut out = Vec::new();
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.replace('\\', "/");
        if !keep(&name) {
            continue;
        }
        if entry.size() > MAX_PAK_ENTRY_BYTES {
            return Err(Error::msg(format!("pak entry too large: {name}")));
        }
        let mut data = Vec::new();
        let read = entry
            .by_ref()
            .take(MAX_PAK_ENTRY_BYTES + 1)
            .read_to_end(&mut data)?;
        if read as u64 > MAX_PAK_ENTRY_BYTES {
            return Err(Error::msg(format!("pak entry too large: {name}")));
        }
        total += read as u64;
        if total > MAX_PAK_TOTAL_BYTES {
            return Err(Error::msg("pak expands beyond the allowed size"));
        }
        out.push(PakEntry { name, data });
    }
    Ok(out)
}

/// Read all file entries of a pak/zip. Entry names normalized to `/`.
pub fn read_entries(path: &Path) -> Result<Vec<PakEntry>> {
    read_entries_filtered(path, |_| true)
}

/// Entry names only (conflict scanning).
pub fn entry_names(path: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(path)?;
    let zip = zip::ZipArchive::new(file)?;
    let mut names = Vec::new();
    for name in zip.file_names() {
        let name = name?;
        if !name.ends_with('/') {
            names.push(name.replace('\\', "/"));
        }
    }
    Ok(names)
}

fn zip_options() -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(9))
        .last_modified_time(zip::DateTime::default())
}

/// Streaming media the official tool stores uncompressed (the game
/// streams these from the pak; deflating breaks seeking).
#[must_use]
pub fn stored_uncompressed(name: &str) -> bool {
    let lo = name.to_lowercase();
    [".ogg", ".bk2", ".mp3"].iter().any(|ext| lo.ends_with(ext))
}

fn zip_options_for(name: &str) -> zip::write::SimpleFileOptions {
    if stored_uncompressed(name) {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default())
    } else {
        zip_options()
    }
}

pub fn write_pak(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    // validate + dedupe (case-insensitive: the game FS is too)
    let mut seen = std::collections::BTreeSet::new();
    for (name, _) in entries {
        let normalized = name.replace('\\', "/");
        if normalized.starts_with('/')
            || normalized.split('/').any(|c| c == ".." || c.contains(':'))
            || normalized.is_empty()
        {
            return Err(Error::msg(format!("unsafe pak entry name: {name}")));
        }
        if !seen.insert(normalized.to_lowercase()) {
            return Err(Error::msg(format!("duplicate pak entry: {name}")));
        }
    }
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    // atomic: a failed pack must not destroy the previous pak
    let tmp = dest.with_extension("pak.tmp");
    let result = (|| -> Result<()> {
        let file = std::fs::File::create(&tmp)?;
        let mut zip = zip::ZipWriter::new(file);
        let mut sorted: Vec<&(String, Vec<u8>)> = entries.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, data) in sorted {
            zip.start_file(name.replace('\\', "/"), zip_options_for(name))?;
            zip.write_all(data)?;
        }
        zip.finish()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&tmp, dest)?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Pack a folder into a pak. `filter` receives the path relative to `src`
/// (with `/` separators); returning false excludes the file. The destination
/// itself is excluded when inside `src`.
pub fn pack_folder(src: &Path, dest: &Path, filter: impl Fn(&str) -> bool) -> Result<()> {
    let mut files = Vec::new();
    collect_files(src, src, &mut files)?;
    let dest_abs = absolute(dest);
    let mut entries = Vec::new();
    for file in files {
        if absolute(&file) == dest_abs {
            continue;
        }
        let rel = file
            .strip_prefix(src)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if !filter(&rel) {
            continue;
        }
        entries.push((rel, std::fs::read(&file)?));
    }
    write_pak(dest, &entries)
}

/// Unpack a zip/pak into `dest`. Entries that would escape `dest` are
/// skipped; `overwrite=false` keeps existing files. Returns false when the
/// source is not a readable zip-like file.
pub fn unpack_archive(
    src: &Path,
    dest: &Path,
    filter: impl Fn(&Path) -> bool,
    overwrite: bool,
) -> Result<bool> {
    if !src.is_file() || !is_zip_like(src) {
        return Ok(false);
    }
    std::fs::create_dir_all(dest)?;
    let Ok(entries) = read_entries(src) else {
        return Ok(false);
    };
    for entry in entries {
        let Some(target) = safe_join(dest, &entry.name) else {
            continue;
        };
        if !filter(&target) {
            continue;
        }
        if overwrite || !target.exists() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, &entry.data)?;
        }
    }
    Ok(true)
}

/// Join an archive entry name under `base`, rejecting absolute paths and
/// `..` escapes. Returns None for unsafe or empty names.
#[must_use]
pub fn safe_join(base: &Path, entry: &str) -> Option<PathBuf> {
    let normalized = entry.replace('\\', "/");
    let mut out = base.to_path_buf();
    let mut any = false;
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ => {
                // Windows drive-relative (C:evil), ADS (file:stream),
                // reserved device names, trailing dot/space aliasing
                if part.contains(':') || part.ends_with('.') || part.ends_with(' ') {
                    return None;
                }
                let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
                if matches!(
                    stem.as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                ) {
                    return None;
                }
                out.push(part);
                any = true;
            }
        }
    }
    any.then_some(out)
}

pub fn collect_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let _ = root;
    let mut entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(_) => return Ok(()),
    };
    entries.sort();
    for path in entries {
        let ft = match std::fs::symlink_metadata(&path) {
            Ok(m) => m.file_type(),
            Err(_) => continue,
        };
        if ft.is_dir() {
            collect_files(root, &path, out)?;
        } else if ft.is_file() || ft.is_symlink() {
            out.push(path);
        }
    }
    Ok(())
}

#[must_use]
pub fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    }
}

pub fn delete_recursively(path: &Path) -> Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Best-effort recursive delete (archive staging, backups).
pub fn delete_tree_quiet(path: &Path) {
    let _ = delete_recursively(path);
}

pub fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_files(src, src, &mut files)?;
    for file in files {
        let rel = file.strip_prefix(src).unwrap_or(&file);
        let target = dest.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&file, &target)?;
    }
    Ok(())
}

pub fn move_tree(src: &Path, dest: &Path) -> Result<()> {
    if std::fs::rename(src, dest).is_ok() {
        return Ok(());
    }
    copy_tree(src, dest)?;
    delete_recursively(src)
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

pub fn io_err(msg: impl Into<String>) -> Error {
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        msg.into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_unpack_round_trip() {
        let dir = std::env::temp_dir().join(format!("modforge-pak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("Libs/Tables")).unwrap();
        std::fs::write(src.join("Libs/Tables/item__x.xml"), "<a/>").unwrap();
        std::fs::write(src.join("readme.txt"), "hi").unwrap();
        let pak = dir.join("out.pak");
        pack_folder(&src, &pak, |_| true).unwrap();
        assert!(is_zip_like(&pak));
        let names = entry_names(&pak).unwrap();
        assert_eq!(names, vec!["Libs/Tables/item__x.xml", "readme.txt"]);
        let dest = dir.join("dest");
        assert!(unpack_archive(&pak, &dest, |_| true, true).unwrap());
        assert_eq!(
            std::fs::read_to_string(dest.join("readme.txt")).unwrap(),
            "hi"
        );
        assert!(safe_join(&dest, "../evil").is_none());
        assert!(safe_join(&dest, "/abs").is_some()); // leading slash stripped into dest
        let _ = std::fs::remove_dir_all(&dir);
    }
}
