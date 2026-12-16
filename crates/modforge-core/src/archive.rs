//! Installing mods from archives (`ArchiveInstaller.java`): format sniffed
//! by magic bytes — zip, tar, tar.gz/gz, 7z, rar — extracted to a staging
//! folder inside Mods/, guarded against zip-slip and zip bombs, then every
//! folder containing `mod.manifest` (depth ≤ 3) is placed into Mods/.

use crate::error::{Error, Result};
use crate::pak::{copy_tree, delete_tree_quiet, safe_join};
use crate::util::{os_string, random_string};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 200_000;
const MAX_EXPANDED: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Default)]
struct Guard {
    entries: usize,
    bytes: u64,
}

impl Guard {
    fn entry(&mut self, name: &str, staging: &Path) -> Result<Option<PathBuf>> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(Error::msg("Archive has too many entries"));
        }
        let normalized = name.replace('\\', "/");
        let trimmed = normalized.trim_start_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            return Ok(None);
        }
        // `..` anywhere that escapes is blocked, aborting the whole install.
        match safe_join(staging, trimmed) {
            Some(p) if p != staging => Ok(Some(p)),
            _ => Err(Error::msg(format!("Blocked unsafe archive entry: {name}"))),
        }
    }
    fn write(&mut self, target: &Path, data: &[u8]) -> Result<()> {
        // pre-check keeps the error before any file is created;
        // write_reader does the counting
        if self.bytes + data.len() as u64 > MAX_EXPANDED {
            return Err(Error::msg("Archive expands beyond the allowed size"));
        }
        self.write_reader(target, &mut &data[..])
    }
    fn write_reader(&mut self, target: &Path, reader: &mut dyn Read) -> Result<()> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(target)?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            self.bytes += n as u64;
            if self.bytes > MAX_EXPANDED {
                return Err(Error::msg("Archive expands beyond the allowed size"));
            }
            std::io::Write::write_all(&mut file, &buf[..n])?;
        }
        Ok(())
    }
}

/// The `mod.manifest` entry of a folder, any casing. With
/// `require_file`, a directory of that name does not count.
fn find_manifest(dir: &Path, require_file: bool) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .find_map(|e| {
            let path = e.path();
            (e.file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("mod.manifest")
                && (!require_file || path.is_file()))
            .then_some(path)
        })
}

/// Read up to 512 head bytes for format sniffing.
fn read_head(reader: &mut dyn Read) -> Result<([u8; 512], usize)> {
    let mut head = [0u8; 512];
    let mut n = 0;
    while n < head.len() {
        match reader.read(&mut head[n..])? {
            0 => break,
            m => n += m,
        }
    }
    Ok((head, n))
}

/// Install one archive into `mods_dir`; returns placed folder names.
pub fn install_archive(archive: &Path, mods_dir: &Path) -> Result<Vec<String>> {
    std::fs::create_dir_all(mods_dir)?;
    let staging = mods_dir.join(format!(".install-{}", random_string(12)));
    std::fs::create_dir_all(&staging)?;
    let result = install_inner(archive, mods_dir, &staging);
    delete_tree_quiet(&staging);
    result
}

fn install_inner(archive: &Path, mods_dir: &Path, staging: &Path) -> Result<Vec<String>> {
    extract(archive, staging)?;
    let roots = find_mod_roots(staging);
    if roots.is_empty() {
        return Err(Error::msg(
            "No mod.manifest found in the archive – this does not look like a KCD2 mod.",
        ));
    }
    let mut placed = Vec::new();
    for root in roots {
        // Folder must equal modid: scan/edit/export address Mods/<modid>.
        let manifest_path = find_manifest(&root, false);
        let modid = manifest_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| crate::xml::parse(&b))
            .and_then(|m| m.find_deep("modid").map(|n| n.text.trim().to_owned()))
            .filter(|id| crate::mods::mod_id_valid(id));
        let folder = match modid {
            Some(id) => id,
            None if root == staging => safe_name(&archive_stem(archive)),
            None => safe_name(
                &root
                    .file_name()
                    .map_or_else(|| "mod".to_owned(), |n| n.to_string_lossy().into_owned()),
            ),
        };
        let dest = mods_dir.join(&folder);
        if dest
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(Error::msg(format!(
                "Refusing to install over symlink {}",
                dest.display()
            )));
        }
        // stage + swap so a reinstall never merges stale files and a
        // failed install leaves the previous version intact
        let fresh = mods_dir.join(format!(".install-new-{}", random_string(12)));
        let copy_result = (|| -> Result<()> {
            std::fs::create_dir_all(&fresh)?;
            copy_tree(&root, &fresh)?;
            // normalize manifest casing for case-sensitive filesystems
            if let Some(mp) = &manifest_path {
                let name = mp
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                if name != "mod.manifest" {
                    let _ = std::fs::rename(fresh.join(&name), fresh.join("mod.manifest"));
                }
            }
            Ok(())
        })();
        copy_result.inspect_err(|_| delete_tree_quiet(&fresh))?;
        let backup = mods_dir.join(format!(".install-old-{}", random_string(12)));
        let had_dest = dest.exists();
        if had_dest {
            std::fs::rename(&dest, &backup)?;
        }
        match std::fs::rename(&fresh, &dest) {
            Ok(()) => {
                if had_dest {
                    delete_tree_quiet(&backup);
                }
            }
            Err(e) => {
                if had_dest {
                    let _ = std::fs::rename(&backup, &dest);
                }
                delete_tree_quiet(&fresh);
                return Err(e.into());
            }
        }
        placed.push(folder);
    }
    Ok(placed)
}

fn find_mod_roots(staging: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    collect_roots(staging, 0, &mut roots);
    roots.sort_by_key(|p| p.components().count());
    // drop roots nested inside an accepted root
    let mut accepted: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !accepted.iter().any(|a| root.starts_with(a) && &root != a) {
            accepted.push(root);
        }
    }
    accepted
}

fn collect_roots(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    if find_manifest(dir, true).is_some() {
        out.push(dir.to_path_buf());
    }
    if depth == 3 {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut sub: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        sub.sort();
        for s in sub {
            collect_roots(&s, depth + 1, out);
        }
    }
}

#[must_use]
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || (c as u32) < 0x20 {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim().to_owned();
    if cleaned.is_empty() {
        "mod".into()
    } else {
        cleaned
    }
}

#[must_use]
pub fn archive_stem(archive: &Path) -> String {
    let name = os_string(archive.file_name());
    match [".tar.gz", ".tgz", ".tar", ".zip", ".7z", ".rar", ".gz"]
        .iter()
        .find(|ext| crate::util::ends_with_ignore_case(&name, ext))
    {
        Some(ext) => name[..name.len() - ext.len()].to_owned(),
        None => name,
    }
}

/// Archive format sniffed from magic bytes; `None` = unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveFormat {
    Zip,
    Gzip,
    SevenZip,
    Rar,
    Tar,
}

impl ArchiveFormat {
    fn sniff(head: &[u8]) -> Option<Self> {
        if head.starts_with(b"PK") {
            Some(ArchiveFormat::Zip)
        } else if head.starts_with(&[0x1F, 0x8B]) {
            Some(ArchiveFormat::Gzip)
        } else if head.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
            Some(ArchiveFormat::SevenZip)
        } else if head.starts_with(b"Rar!") {
            Some(ArchiveFormat::Rar)
        } else if head.len() > 262 && &head[257..262] == b"ustar" {
            Some(ArchiveFormat::Tar)
        } else {
            None
        }
    }
}

fn extract(archive: &Path, staging: &Path) -> Result<()> {
    let (head, head_len) = read_head(&mut std::fs::File::open(archive)?)?;
    let mut guard = Guard::default();
    match ArchiveFormat::sniff(&head[..head_len]) {
        Some(ArchiveFormat::Zip) => extract_zip(archive, staging, &mut guard),
        Some(ArchiveFormat::Gzip) => extract_gzip(archive, staging, &mut guard),
        Some(ArchiveFormat::SevenZip) => extract_7z(archive, staging, &mut guard),
        Some(ArchiveFormat::Rar) => extract_rar(archive, staging, &mut guard),
        Some(ArchiveFormat::Tar) => {
            let file = std::fs::File::open(archive)?;
            extract_tar(file, staging, &mut guard)
        }
        None => Err(Error::msg(format!(
            "Unsupported or corrupt archive (not zip/tar/gz/7z/rar): {}",
            os_string(archive.file_name())
        ))),
    }
}

fn extract_zip(archive: &Path, staging: &Path, guard: &mut Guard) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::msg(format!("Cannot read zip archive: {e}")))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.to_string();
        if let Some(target) = guard.entry(&name, staging)? {
            guard.write_reader(&target, &mut entry)?;
        }
    }
    Ok(())
}

fn extract_tar<R: Read>(reader: R, staging: &Path, guard: &mut Guard) -> Result<()> {
    let mut tar = tar::Archive::new(reader);
    let entries = tar
        .entries()
        .map_err(|e| Error::msg(format!("Cannot read tar archive: {e}")))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| Error::msg(format!("truncated tar entry: {e}")))?;
        let kind = entry.header().entry_type();
        if kind != tar::EntryType::Regular && kind != tar::EntryType::Continuous {
            continue; // dirs, links, devices skipped like Java
        }
        let name = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(target) = guard.entry(&name, staging)? {
            guard.write_reader(&target, &mut entry)?;
        }
    }
    Ok(())
}

fn extract_gzip(archive: &Path, staging: &Path, guard: &mut Guard) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut decoder = flate2::read::GzDecoder::new(file);
    let (head, n) = read_head(&mut decoder)?;
    let is_tar = n > 262 && &head[257..262] == b"ustar";
    let chained = std::io::Cursor::new(head).take(n as u64).chain(decoder);
    if is_tar {
        extract_tar(chained, staging, guard)
    } else {
        // single file named like the archive minus .gz
        let name = archive_stem(archive);
        if let Some(target) = guard.entry(&name, staging)? {
            let mut reader = chained;
            guard.write_reader(&target, &mut reader)?;
        }
        Ok(())
    }
}

fn extract_7z(archive: &Path, staging: &Path, guard: &mut Guard) -> Result<()> {
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty())
        .map_err(|e| Error::msg(format!("Cannot read 7z archive: {e}")))?;
    let mut failure: Option<Error> = None;
    let result = reader.for_each_entries(|entry, data| {
        if entry.is_directory {
            return Ok(true);
        }
        let written = guard
            .entry(&entry.name, staging)
            .and_then(|target| match target {
                Some(target) => guard.write_reader(&target, data),
                None => Ok(()),
            });
        match written {
            Ok(()) => Ok(true),
            Err(e) => {
                failure = Some(e);
                Ok(false)
            }
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    result.map_err(|e| Error::msg(format!("Cannot read 7z archive: {e}")))
}

fn extract_rar(archive: &Path, staging: &Path, guard: &mut Guard) -> Result<()> {
    let rar_err = |e| Error::msg(format!("Cannot read RAR archive: {e}"));
    let mut open = unrar::Archive::new(archive)
        .open_for_processing()
        .map_err(rar_err)?;
    loop {
        let Some(header) = open
            .read_header()
            .map_err(|e| Error::msg(format!("Cannot read RAR archive: {e}")))?
        else {
            break;
        };
        let entry = header.entry();
        let name = entry.filename.to_string_lossy().into_owned();
        let is_dir = entry.is_directory();
        if is_dir {
            open = header.skip().map_err(rar_err)?;
            continue;
        }
        let target = guard.entry(&name, staging)?;
        let (data, rest) = header.read().map_err(rar_err)?;
        open = rest;
        if let Some(target) = target {
            guard.write(&target, &data)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    use crate::util::temp_dir as temp;

    fn make_zip(path: &Path, entries: &[(&str, &str)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    const MANIFEST: &str =
        "<kcd_mod><info><modid>cool_mod</modid><name>Cool</name></info></kcd_mod>";

    #[test]
    fn install_zip_wrapper_and_root() {
        let dir = temp("archive");
        let mods = dir.join("Mods");
        let zip = dir.join("cool.zip");
        make_zip(
            &zip,
            &[
                ("wrapper/mod.manifest", MANIFEST),
                ("wrapper/Data/x.pak", "pak"),
            ],
        );
        // folder is the modid, not the wrapper folder name
        assert_eq!(install_archive(&zip, &mods).unwrap(), ["cool_mod"]);
        assert!(mods.join("cool_mod/Data/x.pak").exists());
        // reinstall replaces instead of merging: stale files disappear
        let zip2 = dir.join("whatever.zip");
        make_zip(&zip2, &[("Mod.manifest", MANIFEST)]);
        assert_eq!(install_archive(&zip2, &mods).unwrap(), ["cool_mod"]);
        assert!(!mods.join("cool_mod/Data/x.pak").exists());
        assert!(mods.join("cool_mod/mod.manifest").exists());
        // staging cleaned
        assert!(!std::fs::read_dir(&mods).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".install")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_rejects() {
        let dir = temp("archive-reject");
        let mods = dir.join("Mods");
        let zip = dir.join("nomod.zip");
        make_zip(&zip, &[("readme.txt", "hi")]);
        assert!(install_archive(&zip, &mods)
            .unwrap_err()
            .to_string()
            .contains("mod.manifest"));
        let slip = dir.join("slip.zip");
        make_zip(&slip, &[("../evil/mod.manifest", MANIFEST)]);
        let err = install_archive(&slip, &mods).unwrap_err().to_string();
        assert!(err.contains("unsafe"), "{err}");
        assert!(!dir.join("evil").exists());
        let garbage = dir.join("g.zip");
        std::fs::write(&garbage, "not an archive").unwrap();
        install_archive(&garbage, &mods).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_tar_gz() {
        let dir = temp("archive-tar");
        let mods = dir.join("Mods");
        let path = dir.join("cool.tar.gz");
        {
            let file = std::fs::File::create(&path).unwrap();
            let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut tar = tar::Builder::new(gz);
            let mut header = tar::Header::new_gnu();
            header.set_size(MANIFEST.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, "cool_mod/mod.manifest", MANIFEST.as_bytes())
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap()
        };
        assert_eq!(install_archive(&path, &mods).unwrap(), ["cool_mod"]);
        assert_eq!(archive_stem(Path::new("a.tar.gz")), "a");
        assert_eq!(archive_stem(Path::new("a.TGZ")), "a");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
