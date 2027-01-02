//! PAK files are plain ZIP archives. Writing: deflate level 9, empty
//! comment, entry time clamped to the ZIP epoch, `/` separators, entries
//! sorted by name (Java used filesystem walk order; sorted is deterministic
//! and the game does not care).

use crate::error::{Error, Result};
use crate::util::{fingerprint_reader, Fingerprint};
use std::io::Read as _;
use std::path::{Path, PathBuf};

#[must_use]
pub fn is_zip_like(path: &Path) -> bool {
    let name = path.to_string_lossy();
    if crate::util::ends_with_ignore_case(&name, ".zip")
        || crate::util::ends_with_ignore_case(&name, ".pak")
    {
        return true;
    }
    let mut buf = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok_and(|()| buf == *b"PK\x03\x04")
}

pub struct PakEntry {
    pub name: String,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for PakEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PakEntry")
            .field("name", &self.name)
            .field("data_len", &self.data.len())
            .finish()
    }
}

const MAX_PAK_ENTRIES: usize = 200_000;
const MAX_PAK_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PAK_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Read file entries of a pak/zip whose normalized name passes `keep`
/// (filtering happens before decompression). Sizes are capped so a crafted
/// pak in Mods/ cannot OOM the app during a scan.
fn open_pak(path: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    let zip = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    if zip.len() > MAX_PAK_ENTRIES {
        return Err(Error::LimitExceeded {
            detail: "pak has too many entries".to_owned(),
        });
    }
    Ok(zip)
}

/// Read one entry's bytes, capped. `Ok(None)` = over the cap (the
/// caller words the error / skip); zero-size entries never touch the
/// deflate stream (some shipped ones are incomplete).
fn read_capped(entry: &mut zip::read::ZipFile<'_, std::fs::File>) -> Result<Option<Vec<u8>>> {
    read_capped_limit(entry, None)
}

fn read_capped_limit(
    entry: &mut zip::read::ZipFile<'_, std::fs::File>,
    limit: Option<u64>,
) -> Result<Option<Vec<u8>>> {
    if entry.size() == 0 {
        return Ok(Some(Vec::new()));
    }
    if limit.is_none() && entry.size() > MAX_PAK_ENTRY_BYTES {
        return Ok(None);
    }
    let cap = limit.unwrap_or(MAX_PAK_ENTRY_BYTES);
    // Reserve the declared size (capped): starting at 1 MiB made
    // every big table/texture regrow several times. The 512 MiB
    // cap above bounds a lying header; 64 MiB bounds the reserve.
    let mut data = Vec::with_capacity((entry.size().min(cap) as usize).min(64 << 20));
    let read = entry.by_ref().take(cap + 1).read_to_end(&mut data)?;
    if limit.is_some() {
        data.truncate(cap as usize);
        return Ok(Some(data));
    }
    Ok((read as u64 <= MAX_PAK_ENTRY_BYTES).then_some(data))
}

/// Entry name with `\` normalized to `/`, allocating only when a
/// backslash is actually present (filtered-out entries in a pak
/// scan otherwise each pay for a copy that is thrown away).
fn normalized(name: &str) -> std::borrow::Cow<'_, str> {
    if name.contains('\\') {
        std::borrow::Cow::Owned(name.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(name)
    }
}

/// Read a single entry by inner path (case-insensitive, `\\`
/// normalized). Exact-name lookup first, so opening one script
/// out of Scripts.pak does not walk all 26k central-directory
/// entries allocating names; the fallback scan only compares
/// raw names and decompresses the one match.
pub fn read_entry(path: &Path, inner: &str) -> Result<Option<Vec<u8>>> {
    read_entry_limited(path, inner, None)
}

/// First `limit` bytes of one entry (binary hex preview paging:
/// loading more must not decompress a whole texture).
pub fn read_entry_prefix(path: &Path, inner: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    read_entry_limited(path, inner, Some(limit))
}

fn read_entry_limited(path: &Path, inner: &str, limit: Option<u64>) -> Result<Option<Vec<u8>>> {
    let mut zip = open_pak(path)?;
    if let Ok(mut entry) = zip.by_name(inner) {
        return read_capped_limit(&mut entry, limit);
    }
    for i in 0..zip.len() {
        let matches = zip
            .by_index_data(i)
            .ok()
            .and_then(|e| {
                e.name()
                    .ok()
                    .map(|n| normalized(&n).eq_ignore_ascii_case(inner))
            })
            .unwrap_or(false);
        if matches {
            let mut entry = zip.by_index(i)?;
            return read_capped_limit(&mut entry, limit);
        }
    }
    Ok(None)
}

/// Streamed FNV-1a hash + size of one entry, without holding it
/// in memory (merge identical-checks on large textures/audio).
/// Central-directory scan only until the match, then one
/// decompression pass in chunks.
pub fn hash_entry(path: &Path, inner: &str) -> Result<Option<Fingerprint>> {
    let mut zip = open_pak(path)?;
    let mut idx = None;
    for i in 0..zip.len() {
        let hit = zip
            .by_index_data(i)
            .ok()
            .and_then(|e| {
                e.name()
                    .ok()
                    .map(|n| normalized(&n).eq_ignore_ascii_case(inner))
            })
            .unwrap_or(false);
        if hit {
            idx = Some(i);
            break;
        }
    }
    let Some(i) = idx else { return Ok(None) };
    let mut entry = zip.by_index(i)?;
    Ok(Some(fingerprint_reader(&mut entry)?))
}

pub fn read_entries_filtered(path: &Path, keep: impl Fn(&str) -> bool) -> Result<Vec<PakEntry>> {
    let (entries, failures) = read_entries_filtered_partial(path, keep, |_| None)?;
    match failures.into_iter().next() {
        Some((_, detail)) => Err(Error::msg(detail)),
        None => Ok(entries),
    }
}

/// `(entry name, detail)` for entries a partial read skipped.
pub type EntryFailures = Vec<(String, String)>;

/// Partial form keeping the readable entries when some are
/// corrupt/oversized: failures come back as `(entry name,
/// detail)` instead of poisoning the whole pak.
/// Browsing/validation callers use this so one bad entry
/// cannot hide every other check; whole-pak readers
/// (merge/export) keep the strict form above. `limit` caps
/// how many bytes of each kept entry are decompressed
/// (`None` = whole entry): a header check over every
/// texture in a pak must not inflate every texture to read
/// its first 148 bytes. One pak open for the whole filtered
/// set, unlike per-entry prefix reads.
pub fn read_entries_filtered_partial(
    path: &Path,
    keep: impl Fn(&str) -> bool,
    limit: impl Fn(&str) -> Option<u64>,
) -> Result<(Vec<PakEntry>, EntryFailures)> {
    let mut zip = open_pak(path)?;
    // Two phases: scan names via by_index_data (central directory only; by_index_raw would seek to every local header
    // only, no seek per entry), then read just the wanted
    // entries. by_index on every entry seeks to each local
    // header — over a 65k-entry Textures pak that walk, repeated
    // per pak, dominated filtered loads.
    let mut wanted: Vec<(usize, String, Option<u64>)> = Vec::new();
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index_data(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name() else {
            continue;
        };
        let name = normalized(&raw_name);
        if keep(&name) {
            let cap = limit(&name);
            wanted.push((i, name.into_owned(), cap));
        }
    }
    let mut out = Vec::with_capacity(wanted.len());
    let mut failures: Vec<(String, String)> = Vec::new();
    let mut total: u64 = 0;
    let mut wanted = wanted.into_iter();
    while let Some((i, name, cap)) = wanted.next() {
        let data = zip
            .by_index(i)
            .map_err(Error::from)
            .and_then(|mut entry| read_capped_limit(&mut entry, cap));
        let data = match data {
            Ok(Some(data)) => data,
            Ok(None) => {
                failures.push((name.clone(), format!("pak entry too large: {name}")));
                continue;
            }
            Err(e) => {
                failures.push((name, e.to_string()));
                continue;
            }
        };
        total += data.len() as u64;
        if total > MAX_PAK_TOTAL_BYTES {
            failures.push((name, "pak expands beyond the allowed size".to_owned()));
            for (_, rest, _) in wanted.by_ref() {
                failures.push((rest, "pak expands beyond the allowed size".to_owned()));
            }
            break;
        }
        out.push(PakEntry { name, data });
    }
    Ok((out, failures))
}

/// Decompress filtered entries in parallel across cores, mapping
/// each entry as soon as it is read (fused decompress+parse: the
/// sequential decompress of a whole pak was the startup bottleneck,
/// and holding every entry's bytes at once wasted RAM). Results come
/// back in central-directory order. One unreadable entry is skipped
/// instead of failing the pak; the skipped count says how many
/// (unreadable, oversized, or in an unopenable pak) so an
/// incomplete load is never silent.
pub fn map_entries_parallel<T, F>(
    path: &Path,
    keep: impl Fn(&str) -> bool,
    map: F,
) -> (Vec<T>, usize)
where
    T: Send,
    F: Fn(&str, &[u8]) -> T + Sync,
{
    map_entries_parallel_budget(path, keep, map, usize::MAX)
}

/// [`map_entries_parallel`] with a worker budget, for callers
/// already parallel over paks: nested pools otherwise spawn
/// cores² workers, each re-opening the pak and re-parsing its
/// central directory.
pub fn map_entries_parallel_budget<T, F>(
    path: &Path,
    keep: impl Fn(&str) -> bool,
    map: F,
    budget: usize,
) -> (Vec<T>, usize)
where
    T: Send,
    F: Fn(&str, &[u8]) -> T + Sync,
{
    let Ok(zip) = open_pak(path) else {
        return (Vec::new(), 1);
    };
    let mut wanted: Vec<(usize, String)> = Vec::with_capacity(zip.len().min(8192));
    let mut skipped = 0usize;
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index_data(i) else {
            skipped += 1;
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name() else {
            skipped += 1;
            continue;
        };
        let name = normalized(&raw_name);
        if keep(&name) {
            if entry.size() <= MAX_PAK_ENTRY_BYTES {
                wanted.push((i, name.into_owned()));
            } else {
                skipped += 1;
            }
        }
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(budget.max(1))
        .min(wanted.len().max(1));
    if threads <= 1 {
        // Same per-entry skip as the parallel path: the old
        // sequential branch failed the whole pak on one bad
        // entry, so completeness depended on core count.
        let Ok(mut zip) = open_pak(path) else {
            return (Vec::new(), skipped + wanted.len());
        };
        let mut out = Vec::with_capacity(wanted.len());
        for (index, name) in &wanted {
            let data = zip
                .by_index(*index)
                .ok()
                .and_then(|mut entry| read_capped(&mut entry).ok().flatten());
            match data {
                Some(data) => out.push(map(name, &data)),
                None => skipped += 1,
            }
        }
        return (out, skipped);
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    // Workers return (slot, value) pairs through their join handles
    // instead of writing into Mutex slots; order is restored after.
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    let Ok(mut zip) = open_pak(path) else {
                        return mine;
                    };
                    loop {
                        let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((index, name)) = wanted.get(slot) else {
                            break;
                        };
                        let data = zip
                            .by_index(*index)
                            .ok()
                            .and_then(|mut entry| read_capped(&mut entry).ok().flatten());
                        if let Some(data) = data {
                            mine.push((slot, map(name, &data)));
                        }
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(crate::util::join_worker)
            .collect()
    });
    done.sort_by_key(|(slot, _)| *slot);
    skipped += wanted.len() - done.len();
    (done.into_iter().map(|(_, value)| value).collect(), skipped)
}

/// Streaming variant of [`read_entries_filtered`]: `on_entry` runs per
/// entry in central-directory order and the entry's bytes are dropped
/// when it returns, so a pak's candidates are never all in RAM at
/// once. Filtered-out entries report `None` (not decompressed); one
/// oversized/corrupt entry yields an `Err` for that entry instead of
/// failing the whole pak (the pak scanner needs the rest of the pak
/// even when one entry is unreadable). Two phases like the filtered
/// read: names from the central directory only, then `by_index`
/// (local-header seek) just for kept entries — scanning a
/// textures/sounds pak used to seek to every skipped binary.
pub fn read_entries_each(
    path: &Path,
    keep: impl Fn(&str) -> bool,
    mut on_entry: impl FnMut(&str, Option<Result<Vec<u8>>>),
) -> Result<()> {
    enum Slot {
        Skipped(String),
        Kept(usize, String, u64),
        Unreadable(String),
    }
    let mut zip = open_pak(path)?;
    let mut slots: Vec<Slot> = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let entry = match zip.by_index_data(i) {
            Ok(entry) => entry,
            Err(e) => {
                slots.push(Slot::Unreadable(Error::from(e).to_string()));
                continue;
            }
        };
        if entry.is_dir() {
            continue;
        }
        let raw_name = match entry.name() {
            Ok(name) => name,
            Err(e) => {
                slots.push(Slot::Unreadable(Error::from(e).to_string()));
                continue;
            }
        };
        let name = normalized(&raw_name).into_owned();
        if keep(&name) {
            slots.push(Slot::Kept(i, name, entry.size()));
        } else {
            slots.push(Slot::Skipped(name));
        }
    }
    for slot in slots {
        match slot {
            Slot::Skipped(name) => on_entry(&name, None),
            Slot::Unreadable(detail) => {
                on_entry("(unreadable entry)", Some(Err(Error::msg(detail))));
            }
            Slot::Kept(i, name, declared) => {
                let result = match zip.by_index(i) {
                    Ok(mut entry) => match read_capped(&mut entry) {
                        Ok(Some(data)) => Ok(data),
                        // distinct messages kept: declared size vs actually read
                        Ok(None) if declared > MAX_PAK_ENTRY_BYTES => {
                            Err(Error::msg(format!("pak entry too large: {declared} bytes")))
                        }
                        Ok(None) => Err(Error::msg("pak entry too large")),
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(Error::from(e)),
                };
                on_entry(&name, Some(result));
            }
        }
    }
    Ok(())
}

/// Read all file entries of a pak/zip. Entry names normalized to `/`.
pub fn read_entries(path: &Path) -> Result<Vec<PakEntry>> {
    read_entries_filtered(path, |_| true)
}

/// Entry names + uncompressed sizes from the central
/// directory only — nothing is decompressed (Files page index).
pub fn entry_index(path: &Path) -> Result<Vec<(String, u64)>> {
    let zip = open_pak(path)?;
    let mut out = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index_data(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Ok(name) = entry.name() else {
            continue;
        };
        out.push((normalized(&name).into_owned(), entry.size()));
    }
    Ok(out)
}

/// Write `bytes` to `base/<inner>` (path-safety + symlink
/// checked, directories created, atomic). `Ok(false)` when
/// the target exists and `overwrite` is false.
pub fn write_file_under(base: &Path, inner: &str, bytes: &[u8], overwrite: bool) -> Result<bool> {
    let Some(target) = safe_join(base, inner) else {
        return Err(Error::UnsafePath {
            name: inner.to_owned(),
        });
    };
    if target.is_dir() {
        // A directory at the target can never be overwritten
        // by a file: error now instead of Ok(false), which the
        // GUI would turn into an overwrite confirm that then
        // fails anyway.
        return Err(Error::msg(format!(
            "cannot write {}: a folder is in the way",
            target.display()
        )));
    }
    if target.exists() && !overwrite {
        return Ok(false);
    }
    if has_symlink_component(base, &target) {
        return Err(Error::UnsafePath {
            name: target.display().to_string(),
        });
    }
    ensure_parent(&target)?;
    crate::util::write_atomic(&target, bytes)?;
    Ok(true)
}

/// Validate one `write_file_under` target without writing:
/// safe path, no symlink component, target not a folder, and
/// no existing file where a parent directory must be created.
/// Set writes preflight every member first, so a doomed member
/// (split-DDS clone onto a folder, say) fails before the first
/// file lands instead of leaving a half-written set.
pub fn check_write_under(base: &Path, inner: &str) -> Result<PathBuf> {
    let Some(target) = safe_join(base, inner) else {
        return Err(Error::UnsafePath {
            name: inner.to_owned(),
        });
    };
    if target.is_dir() {
        return Err(Error::msg(format!(
            "cannot write {}: a folder is in the way",
            target.display()
        )));
    }
    if has_symlink_component(base, &target) {
        return Err(Error::UnsafePath {
            name: target.display().to_string(),
        });
    }
    let mut cur = base.to_path_buf();
    if let Ok(rel) = target.strip_prefix(base)
        && let Some(parent) = rel.parent()
    {
        for part in parent.components() {
            cur.push(part);
            if cur.exists() && !cur.is_dir() {
                return Err(Error::msg(format!(
                    "cannot write {}: {} is a file, not a folder",
                    target.display(),
                    cur.display()
                )));
            }
        }
    }
    Ok(target)
}

/// Entry names only (conflict scanning).
pub fn entry_names(path: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(path)?;
    let zip = zip::ZipArchive::new(file)?;
    zip.file_names()
        .map(|name| {
            let name = name?;
            Ok((!name.ends_with('/')).then(|| normalized(&name).into_owned()))
        })
        .filter_map(Result::transpose)
        .collect()
}

fn zip_options() -> zip::write::SimpleFileOptions {
    // Every field that could vary is pinned (method, level, ZIP-epoch
    // timestamp, permissions) so identical input packs to identical
    // bytes: diffs, conflict checks and bug reports stay meaningful.
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(9))
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644)
}

/// Streaming media the official tool stores uncompressed (the game
/// streams these from the pak; deflating breaks seeking).
#[must_use]
pub fn stored_uncompressed(name: &str) -> bool {
    [".ogg", ".bk2", ".mp3"]
        .iter()
        .any(|ext| crate::util::ends_with_ignore_case(name, ext))
}

fn zip_options_for(name: &str) -> zip::write::SimpleFileOptions {
    if stored_uncompressed(name) {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644)
    } else {
        zip_options()
    }
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => Ok(std::fs::create_dir_all(parent)?),
        None => Ok(()),
    }
}

/// One entry's bytes for the pak writer: in RAM (the usual
/// staged-entries path) or a file streamed from disk
/// (re-pack: a multi-GB archive must not be held in RAM to
/// rewrite it).
enum PakWriteData<'a> {
    Bytes(&'a [u8]),
    File(&'a Path),
}

impl PakWriteData<'_> {
    fn len(&self) -> Result<u64> {
        match self {
            PakWriteData::Bytes(data) => Ok(data.len() as u64),
            PakWriteData::File(path) => Ok(std::fs::metadata(path)?.len()),
        }
    }

    fn write_to(&self, writer: &mut impl std::io::Write) -> Result<()> {
        match self {
            PakWriteData::Bytes(data) => Ok(writer.write_all(data)?),
            PakWriteData::File(path) => {
                let mut file = std::fs::File::open(path)?;
                std::io::copy(&mut file, writer)?;
                Ok(())
            }
        }
    }

    /// Fingerprint of the contents, streamed for files.
    fn fingerprint(&self) -> Result<Fingerprint> {
        match self {
            PakWriteData::Bytes(data) => Ok(Fingerprint::of_bytes(data)),
            PakWriteData::File(path) => Ok(fingerprint_reader(&mut std::fs::File::open(path)?)?),
        }
    }
}

/// Entries in write order: names normalized (`/` separators;
/// known KCD2 directory segments in vanilla casing unless
/// `verbatim` — re-pack preserves the source archive's inner
/// paths exactly, casing included), sorted. Shared by the
/// writer and read-back verification so both agree on what a
/// correct pak contains.
fn write_order<'a>(
    entries: &'a [(&'a str, PakWriteData<'a>)],
    verbatim: bool,
) -> Vec<(String, &'a PakWriteData<'a>)> {
    let mut sorted: Vec<(String, &PakWriteData<'_>)> = entries
        .iter()
        .map(|(name, data)| {
            let name = if verbatim {
                normalized(name).into_owned()
            } else {
                crate::paths::canonical_inner_path(name)
            };
            (name, data)
        })
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted
}

/// Reopen a just-written pak and check it against the staged
/// entries: same entry list (names, in order), same sizes, same
/// content hash per entry (streamed, so verification never holds a
/// second copy of the pak in RAM). Catches truncated/corrupt output
/// before it replaces the previous pak or reaches the game.
/// Decompression also validates each entry's CRC.
pub fn verify_pak(path: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let staged: Vec<(&str, PakWriteData<'_>)> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), PakWriteData::Bytes(data)))
        .collect();
    verify_pak_ordered(path, &write_order(&staged, false))
}

fn verify_pak_ordered(path: &Path, expected: &[(String, &PakWriteData<'_>)]) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)
        .map_err(|e| Error::msg(format!("pak verification failed: cannot reopen: {e}")))?;
    if zip.len() != expected.len() {
        return Err(Error::msg(format!(
            "pak verification failed: {} entries written, {} staged",
            zip.len(),
            expected.len()
        )));
    }
    for (i, (name, data)) in expected.iter().enumerate() {
        let mut entry = zip.by_index(i).map_err(|e| {
            Error::msg(format!(
                "pak verification failed: entry {name} unreadable: {e}"
            ))
        })?;
        let raw_name = entry.name()?;
        if entry.is_dir() || normalized(&raw_name) != name.as_str() {
            return Err(Error::msg(format!(
                "pak verification failed: entry {i} is {raw_name}, expected {name}"
            )));
        }
        let staged_len = data.len()?;
        if entry.size() != staged_len {
            return Err(Error::msg(format!(
                "pak verification failed: {name} is {} bytes, staged {staged_len}",
                entry.size()
            )));
        }
        let actual = fingerprint_reader(&mut entry)
            .map_err(|e| Error::msg(format!("pak verification failed: {name} decompress: {e}")))?;
        if actual.hash != data.fingerprint()?.hash {
            return Err(Error::msg(format!(
                "pak verification failed: {name} content hash mismatch"
            )));
        }
    }
    Ok(())
}

pub fn write_pak(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let staged: Vec<(&str, PakWriteData<'_>)> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), PakWriteData::Bytes(data)))
        .collect();
    write_pak_inner(dest, &staged, false)
}

/// Write a pak from files on disk with canonical inner-path
/// casing (like [`write_pak`]), streamed so the folder being
/// packed is never held in RAM. Same atomic temp +
/// read-back verification; a source file that changes
/// mid-pack fails verification instead of shipping torn
/// bytes.
pub fn write_pak_files(dest: &Path, entries: &[(String, PathBuf)]) -> Result<()> {
    let staged: Vec<(&str, PakWriteData<'_>)> = entries
        .iter()
        .map(|(name, path)| (name.as_str(), PakWriteData::File(path)))
        .collect();
    write_pak_inner(dest, &staged, false)
}

/// Write a pak from files on disk, entry names verbatim
/// (only `\\` -> `/`; no canonical-casing rewrite), streamed
/// so a large archive is never held in RAM. Same compression
/// guidelines as [`write_pak`] (deflate level 9, streaming
/// media stored, ZIP-epoch timestamps, sorted entries) and
/// the same atomic temp + read-back verification. This is
/// the re-pack writer: the output carries exactly the source
/// archive's inner paths and contents.
pub fn write_pak_verbatim_files(dest: &Path, entries: &[(String, PathBuf)]) -> Result<()> {
    let staged: Vec<(&str, PakWriteData<'_>)> = entries
        .iter()
        .map(|(name, path)| (name.as_str(), PakWriteData::File(path)))
        .collect();
    write_pak_inner(dest, &staged, true)
}

fn write_pak_inner(
    dest: &Path,
    entries: &[(&str, PakWriteData<'_>)],
    verbatim: bool,
) -> Result<()> {
    // validate + dedupe (case-insensitive: the game FS is too)
    let mut seen = std::collections::BTreeSet::new();
    for (name, _) in entries {
        let normalized = normalized(name);
        if normalized.starts_with('/')
            || normalized.split('/').any(|c| c == ".." || c.contains(':'))
            || normalized.is_empty()
        {
            return Err(Error::UnsafePath {
                name: (*name).to_owned(),
            });
        }
        if !seen.insert(normalized.to_lowercase()) {
            return Err(Error::msg(format!("duplicate pak entry: {name}")));
        }
    }
    ensure_parent(dest)?;
    // Free-space precheck: staged total is an upper bound on the
    // pak (stored entries equal it, deflated are smaller), plus
    // per-entry zip overhead. Fail before writing the temp file,
    // not halfway through it.
    let mut needed = (entries.len() as u64).saturating_mul(256);
    for (_, data) in entries {
        needed = needed.saturating_add(data.len()?);
    }
    crate::util::ensure_disk_space(dest.parent().unwrap_or(dest), needed, "writing this pak")?;
    // Atomic: a failed pack must not destroy the previous pak.
    // Unique temp name, never a fixed path a planted symlink
    // could redirect into another file.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dest.with_extension(format!("pak.tmp-{}-{n}", std::process::id()));
    let result = (|| -> Result<()> {
        // Canonicalize + sort once: verification used to
        // recompute the whole write order (a canonical
        // casing pass and sort per entry, twice per pack).
        let order = write_order(entries, verbatim);
        let file = std::fs::File::create(&tmp)?;
        let mut zip = zip::ZipWriter::new(file);
        // Parallel entry compression (measured 2026-12-31):
        // deflate level 9 dominates large-pack time and entries
        // are independent, so above a size threshold each entry
        // is compressed into its own in-memory zip on the
        // shared worker pool (largest first) and raw-copied in
        // write order. Same options per entry, so the pak is
        // byte-identical to the sequential writer (pinned by
        // test); below the threshold the sequential path keeps
        // small exports allocation- and thread-free. The cap
        // bounds the compressed bytes held in RAM — a huge
        // re-pack still streams.
        let total: u64 = order.iter().map(|(_, data)| data.len().unwrap_or(0)).sum();
        let parallel = order.len() >= 8
            && (8 * 1024 * 1024..=512 * 1024 * 1024).contains(&total)
            && std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get) > 1;
        if parallel {
            let mut slots: Vec<usize> = (0..order.len()).collect();
            slots.sort_by_key(|&i| std::cmp::Reverse(order[i].1.len().unwrap_or(0)));
            let compressed = crate::util::parallel_slots(
                &slots,
                usize::MAX,
                crate::util::PanicPolicy::Resume,
                |i| -> Result<Vec<u8>> {
                    let (name, data) = &order[i];
                    let mut cursor = std::io::Cursor::new(Vec::new());
                    let mut one = zip::ZipWriter::new(&mut cursor);
                    one.start_file(name, zip_options_for(name))?;
                    data.write_to(&mut one)?;
                    one.finish()?;
                    Ok(cursor.into_inner())
                },
            );
            for slot in compressed {
                let bytes = slot.expect("parallel_slots fills every slot")?;
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
                let entry = archive.by_index(0)?;
                zip.raw_copy_file(entry)?;
            }
        } else {
            for (name, data) in &order {
                zip.start_file(name, zip_options_for(name))?;
                data.write_to(&mut zip)?;
            }
        }
        let file = zip.finish()?;
        file.sync_all()?;
        // Read back and verify before the atomic replace: a
        // truncated/corrupt pak must never become the final file
        // (the previous pak stays untouched on failure).
        verify_pak_ordered(&tmp, &order)?;
        crate::props::replace_file(&tmp, dest)
    })();
    result.inspect_err(|_| {
        // Cleanup only; the pack error is already propagating.
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Pack a folder into a pak. `filter` receives the path relative to `src`
/// (with `/` separators); returning false excludes the file. The destination
/// itself is excluded when inside `src`.
pub fn pack_folder(src: &Path, dest: &Path, filter: impl Fn(&str) -> bool) -> Result<()> {
    let mut files = Vec::new();
    collect_files(src, &mut files);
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
        entries.push((rel, file));
    }
    // Streamed from disk: packing a folder used to read
    // every file whole into RAM first.
    write_pak_files(dest, &entries)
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
    // Free-space precheck against the declared (here: actual,
    // already decompressed) total, before writing anything.
    let total: u64 = entries.iter().map(|e| e.data.len() as u64).sum();
    crate::util::ensure_disk_space(dest, total, "unpacking this archive")?;
    for entry in entries {
        let Some(target) = safe_join(dest, &entry.name) else {
            continue;
        };
        // Lexical containment is not enough: a pre-existing
        // symlinked directory inside dest would redirect the
        // write outside it.
        if has_symlink_component(dest, &target) {
            continue;
        }
        if !filter(&target) {
            continue;
        }
        if overwrite || !target.exists() {
            // Atomic per file (tmp+rename, creates parents): a
            // crash mid-unpack never leaves a truncated file
            // where a complete one was.
            crate::util::write_atomic(&target, &entry.data)?;
        }
    }
    Ok(true)
}

/// Join an archive entry name under `base`, rejecting absolute paths and
/// `..` escapes. Returns None for unsafe or empty names.
#[must_use]
pub fn safe_join(base: &Path, entry: &str) -> Option<PathBuf> {
    // Borrowed when no backslash needs normalizing: the
    // archive Guard already normalized once and hands the
    // result here, so re-replacing allocated per entry for
    // an identical string (normalize-once, remaining half).
    let normalized = normalized(entry);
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
                // Windows reserved device names, with or without
                // extension (`con.txt` is still CON). COM0/LPT0 and
                // the superscript variants are reserved too.
                const RESERVED: &[&str] = &[
                    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2",
                    "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "COM¹", "COM²", "COM³",
                    "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
                    "LPT¹", "LPT²", "LPT³",
                ];
                // `con .txt`: Windows trims the stem's trailing
                // spaces/dots before the device-name lookup.
                let stem = part
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches([' ', '.']);
                // ASCII stems compare in place; a
                // non-ASCII stem (superscript variants
                // included) keeps the full
                // Unicode uppercase — dotless `ı` uppercases
                // to `I`, so `conın$` is still CONIN$.
                let reserved = if stem.is_ascii() {
                    RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r))
                } else {
                    RESERVED.contains(&stem.to_uppercase().as_str())
                };
                if reserved {
                    return None;
                }
                out.push(part);
                any = true;
            }
        }
    }
    any.then_some(out)
}

/// Top-level `.pak` files in `dir` (any extension casing),
/// sorted; empty when `dir` cannot be read. The one home
/// for export's, manifest's and PTF conversion's copies.
/// Unlike [`collect_files`] this follows symlinks
/// (`Path::is_file`), as all three callers always did: a
/// linked pak in a mod/game folder is a pak they load.
#[must_use]
pub fn pak_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut paks: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                })
                .collect()
        })
        .unwrap_or_default();
    paks.sort();
    paks
}

/// Every regular file under `dir`, recursively, sorted per
/// directory. Unreadable directories are skipped, never an error.
///
/// Symlinks (to files, dirs, or dangling; Windows junctions count
/// as symlinks here) are *never* followed or returned: a link
/// planted inside a mod folder must not let scanning, packing,
/// copying or trashing reach outside that folder, and a link
/// loop must not hang the walk. The root `dir` itself is the
/// caller's explicit choice and may be a link (e.g. a symlinked
/// game install); only children are distrusted.
pub fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            collect_files(&path, out);
        } else if ft.is_file() {
            out.push(path);
        }
    }
}

/// Raw bytes behind a collected entry: loose read, else the
/// pak entry; `None` when neither exists / the entry is
/// missing (callers phrase their own not-readable error).
/// The one home for the adb/material/audio/files copies.
pub fn read_collected_bytes(
    loose: Option<&Path>,
    pak: Option<&Path>,
    inner: &str,
) -> Result<Option<Vec<u8>>> {
    if let Some(path) = loose {
        return Ok(Some(std::fs::read(path)?));
    }
    match pak {
        Some(pak) => read_entry(pak, inner),
        None => Ok(None),
    }
}

/// A collected Browser-kind row (audio, .adb, .mtl):
/// display source + inner path, loose/pak origin. The
/// location and raw-read shapes were hand-copied per kind.
pub trait Collected {
    fn source(&self) -> &str;
    fn inner(&self) -> &str;
    fn loose(&self) -> Option<&Path>;
    fn pak(&self) -> Option<&Path>;
    fn size(&self) -> u64;
    /// Held bytes (folder gone after full load), when the
    /// collector had a held source.
    fn held(&self) -> Option<std::sync::Arc<[u8]>> {
        None
    }

    /// `source:inner`, or just `inner` for loose files.
    fn location(&self) -> String {
        crate::util::source_location(self.source(), self.inner())
    }

    /// Whether `location` equals [`Self::location`], alloc-free.
    fn location_eq(&self, location: &str) -> bool {
        crate::util::source_location_eq(self.source(), self.inner(), location)
    }

    /// Original bytes (loose read, or the pak entry):
    /// clone/save-as of an unedited entry writes these
    /// verbatim instead of reserializing the model.
    fn read_raw(&self) -> Result<Vec<u8>> {
        if let Some(held) = self.held()
            && self.loose().is_none_or(|path| !path.is_file())
            && self.pak().is_none_or(|path| !path.is_file())
        {
            return Ok(held.to_vec());
        }
        read_collected_bytes(self.loose(), self.pak(), self.inner())?.ok_or_else(|| {
            Error::msg(format!(
                "{} not readable (missing or over the size cap)",
                self.location()
            ))
        })
    }
}

/// One pak's parsed kind entries (`.adb`/`.mtl` twins
/// before): central-directory filtered reads, corrupt
/// entries skipped individually, unparseable entries
/// counted; `make` returning `None` = unparseable.
pub fn collect_parsed_from_pak<T>(
    pak: &Path,
    is_kind: fn(&str) -> bool,
    out: &mut Vec<T>,
    make: impl Fn(&Path, &str, String, &[u8]) -> Option<T>,
) -> usize {
    let source = crate::util::os_string(pak.file_name());
    let Ok((entries, failures)) = read_entries_filtered_partial(pak, is_kind, |_| None) else {
        return 1;
    };
    let mut skipped = failures.len();
    for entry in entries {
        match make(pak, &source, entry.name, &entry.data) {
            Some(row) => out.push(row),
            None => skipped += 1,
        }
    }
    skipped
}

fn sort_collected<T: Collected>(out: &mut [T]) {
    out.sort_by(|a, b| {
        crate::util::cmp_ignore_ascii_case(a.source(), b.source())
            .then_with(|| crate::util::cmp_ignore_ascii_case(a.inner(), b.inner()))
    });
}

/// The one loose+pak collector behind the Browser kinds
/// (audio, .adb, .mtl — three hand-copied twins before):
/// a single kind file, a single `.pak`, or a directory tree
/// (loose kind files plus kind entries inside every `.pak`,
/// recursively — a game `Data/` folder works). Paks run in
/// parallel across cores, largest first; entries sequential
/// per pak. Sorted by location. Returns the rows plus how
/// many sources were skipped as unreadable/unparseable —
/// a nonexistent root counts as one skipped source, never
/// an empty success, and a panicking worker's unfinished
/// tasks count as skipped instead of vanishing.
pub fn collect_kind<T: Collected + Send>(
    root: &Path,
    is_kind: fn(&str) -> bool,
    loose: &(dyn Fn(&Path, String) -> Option<T> + Sync),
    from_pak: &(dyn Fn(&Path, &mut Vec<T>) -> usize + Sync),
) -> (Vec<T>, usize) {
    if !root.exists() {
        return (Vec::new(), 1);
    }
    let mut out = Vec::new();
    let mut skipped = 0usize;
    if root.is_file() {
        if is_kind(&root.to_string_lossy()) {
            let inner = crate::util::os_string(root.file_name());
            if let Some(row) = loose(root, inner) {
                out.push(row);
            }
        } else {
            skipped += from_pak(root, &mut out);
        }
        if out.is_empty() && skipped == 0 {
            skipped = 1;
        }
        sort_collected(&mut out);
        return (out, skipped);
    }
    let mut files = Vec::new();
    collect_files(root, &mut files);
    files.sort();
    enum Task {
        Pak(PathBuf),
        Loose(PathBuf),
    }
    let mut tasks: Vec<(u64, Task)> = Vec::new();
    for path in files {
        let name = path.to_string_lossy();
        if is_kind(&name) {
            tasks.push((0, Task::Loose(path)));
        } else if crate::util::ends_with_ignore_case(&name, ".pak") {
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            tasks.push((size, Task::Pak(path)));
        }
    }
    tasks.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    let root = root.to_path_buf();
    let order: Vec<usize> = (0..tasks.len()).collect();
    let results =
        crate::util::parallel_slots(&order, usize::MAX, crate::util::PanicPolicy::Skip, |slot| {
            let (_, task) = &tasks[slot];
            let mut entries = Vec::new();
            let skipped = match task {
                Task::Pak(path) => from_pak(path, &mut entries),
                Task::Loose(path) => {
                    let inner = path
                        .strip_prefix(&root)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    match loose(path, inner) {
                        Some(row) => {
                            entries.push(row);
                            0
                        }
                        None => 1,
                    }
                }
            };
            (entries, skipped)
        });
    // A panicked worker drops its unfinished tasks; count
    // them skipped instead of reporting a clean partial load.
    skipped += results.iter().filter(|r| r.is_none()).count();
    for (entries, task_skipped) in results.into_iter().flatten() {
        out.extend(entries);
        skipped += task_skipped;
    }
    sort_collected(&mut out);
    (out, skipped)
}

/// True when any existing component of `target` below `base`
/// (excluding `base` itself, which the caller chose) is a
/// symlink/junction — writing through it would escape `base`.
fn has_symlink_component(base: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(base) else {
        return true; // not under base at all: treat as escape
    };
    let mut cur = base.to_path_buf();
    for part in rel.components() {
        cur.push(part);
        if cur
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return true;
        }
    }
    false
}

/// Shared loose+pak collector (Lua scripts, `.ent` entities): loose
/// `Data/**.<ext>` first, then entries of top-level `Data/*.pak`,
/// loose winning on duplicate inner paths (case-insensitive). The
/// inner path is marked seen *before* the loose callback runs, so a
/// loose file that fails to parse still shadows the pak version.
/// The pak callback gets each pak once with its wanted entry names,
/// so callers can batch-read instead of reopening per entry.
pub(crate) fn collect_mod_files<T>(
    mod_folder: &Path,
    ext: &str,
    mut loose: impl FnMut(String, &Path) -> Option<T>,
    mut pak: impl FnMut(&Path, Vec<String>) -> Vec<T>,
) -> Vec<T> {
    // Every case-variant Data folder, like the mod load: a
    // mod shipping `data/` on a case-sensitive filesystem
    // had its scripts/entities silently uncollected.
    let data_dirs = crate::paths::child_dirs_ci(mod_folder, "Data");
    let mut files = Vec::new();
    for data in &data_dirs {
        collect_files(data, &mut files);
    }
    let files = crate::util::sorted_unique(files);
    let has_ext =
        |file: &Path, e: &str| file.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for file in files.iter().filter(|f| has_ext(f, ext)) {
        if let Some(rel) = data_dirs
            .iter()
            .find_map(|data| file.strip_prefix(data).ok())
        {
            let inner = crate::util::slash_path(rel);
            if seen.insert(inner.to_lowercase()) {
                out.extend(loose(inner, file));
            }
        }
    }
    let dotted = format!(".{ext}");
    for file in &files {
        if has_ext(file, "pak")
            && file
                .parent()
                .is_some_and(|parent| data_dirs.iter().any(|data| data == parent))
            && let Ok(names) = entry_names(file)
        {
            let wanted: Vec<String> = names
                .into_iter()
                .filter(|name| crate::util::ends_with_ignore_case(name, &dotted))
                .filter(|name| seen.insert(name.to_lowercase()))
                .collect();
            if !wanted.is_empty() {
                out.extend(pak(file, wanted));
            }
        }
    }
    out
}

#[must_use]
pub fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    }
}

/// True when `path` exists as a plain directory — not a symlink
/// or Windows junction. Guards ModForge-owned roots (export
/// staging, rollback-backup dest) where a link is never a
/// legitimate user setup, unlike a mod folder itself, which a
/// developer may deliberately symlink into `Mods/`.
#[must_use]
pub fn is_plain_dir(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// Delete a file, symlink, or directory tree. A symlink (or
/// junction) at `path` is unlinked itself, never followed;
/// `remove_dir_all` likewise unlinks symlinks inside the tree
/// instead of descending into their targets, so a link planted
/// in a mod/Trash folder cannot make deletion escape it.
pub fn delete_recursively(path: &Path) -> Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path)?;
    } else if meta.file_type().is_symlink() {
        // Unlink the link itself. Windows directory symlinks and
        // junctions need remove_dir; file links need remove_file.
        // Try both (order by followed type) so Empty Trash cannot
        // wedge forever on a junction planted in Trash/Backups.
        if path.metadata().is_ok_and(|m| m.is_dir()) {
            std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path))?;
        } else {
            std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))?;
        }
    } else {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Best-effort recursive delete (archive staging, backups).
pub fn delete_tree_quiet(path: &Path) {
    let _ = delete_recursively(path);
}

/// Plain per-file copy: callers copy into a fresh staging/trash
/// tree and only swap/delete the source after this succeeds, so a
/// partial copy never replaces good data.
///
/// Symlinks in `src` are skipped (see [`collect_files`]), so a
/// cross-device trash/install copy never pulls in files from
/// outside the mod folder; the links themselves are not
/// recreated. A symlinked `dest`, symlinked directory inside
/// `dest`, or symlinked target file is an error rather than a
/// write through the link to somewhere else.
pub fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    if dest
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(Error::msg(format!(
            "Refusing to copy into symlinked folder {}",
            dest.display()
        )));
    }
    std::fs::create_dir_all(dest)?;
    let mut files = Vec::new();
    collect_files(src, &mut files);
    for file in files {
        let rel = file.strip_prefix(src).unwrap_or(&file);
        let target = dest.join(rel);
        ensure_parent(&target)?;
        if has_symlink_component(dest, &target) {
            return Err(Error::msg(format!(
                "Refusing to copy through symlink {}",
                target.display()
            )));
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

#[cfg(test)]
mod tests;

// ── Pak merging with conflict resolution ─────────────────────────────────

/// One source's version of a merged entry.
#[derive(Debug, Clone, Copy)]
pub struct MergeCandidate {
    pub source: usize,
    pub size: usize,
    hash: u64,
}

/// Analysis of merging several paks: entries present in multiple sources
/// with identical content merge cleanly; differing content is a conflict
/// the user must resolve (pick a winning source), git-style.
#[derive(Debug, Clone)]
pub struct MergePlan {
    pub sources: Vec<PathBuf>,
    /// entry name (lowercased key) -> candidates
    pub entries: std::collections::BTreeMap<String, Vec<MergeCandidate>>,
    /// original casing per lowercased key
    pub display_names: std::collections::BTreeMap<String, String>,
    /// Conflicted keys, computed once in `plan_merge`: the
    /// merge page read these per frame, rescanning every
    /// entry's candidates each time.
    conflict_keys: Vec<String>,
    identical: usize,
}

/// Streamed fingerprint of every file entry in one pak, in
/// central-directory order: the strict `read_entries`
/// verdicts (first corrupt/oversized entry fails the pak
/// with the same message, same caps, zero-size entries
/// never touch their deflate stream, unreadable central
/// entries skipped) without holding any entry's bytes —
/// planning a merge of texture paks held each whole pak
/// in RAM just to hash it.
fn hash_entries_streaming(
    path: &Path,
    mut on_entry: impl FnMut(String, Fingerprint),
) -> Result<()> {
    let mut zip = open_pak(path)?;
    let mut wanted: Vec<(usize, String)> = Vec::new();
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index_data(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name() else {
            continue;
        };
        wanted.push((i, normalized(&raw_name).into_owned()));
    }
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    for (i, name) in wanted {
        let buf = &mut buf;
        let fingerprint = zip.by_index(i).map_err(Error::from).and_then(|mut entry| {
            if entry.size() == 0 {
                return Ok(Some(Fingerprint::of_bytes(&[])));
            }
            if entry.size() > MAX_PAK_ENTRY_BYTES {
                return Ok(None);
            }
            // Capped like `read_capped`: a header that
            // understates its size stops at the cap.
            let mut hash = crate::util::fnv1a(&[]);
            let mut len = 0u64;
            let mut limited = entry.by_ref().take(MAX_PAK_ENTRY_BYTES + 1);
            loop {
                let n = limited.read(buf)?;
                if n == 0 {
                    break;
                }
                len += n as u64;
                hash = crate::util::fnv1a_update(hash, &buf[..n]);
            }
            Ok((len <= MAX_PAK_ENTRY_BYTES).then_some(Fingerprint { len, hash }))
        });
        let fingerprint = match fingerprint {
            Ok(Some(fingerprint)) => fingerprint,
            Ok(None) => {
                return Err(Error::msg(format!("pak entry too large: {name}")));
            }
            Err(e) => return Err(Error::msg(e.to_string())),
        };
        total += fingerprint.len;
        if total > MAX_PAK_TOTAL_BYTES {
            return Err(Error::msg("pak expands beyond the allowed size".to_owned()));
        }
        on_entry(name, fingerprint);
    }
    Ok(())
}

/// Legacy Merge Paks progress callback: `(phase, done,
/// total)` per source (analyze) / per entry (merge).
/// Returning `false` cancels at that checkpoint; analyze
/// writes nothing, merge writes only at the very end
/// (`write_pak`), so a cancelled merge leaves no partial
/// destination pak.
pub type PakProgressSink = std::sync::Arc<dyn Fn(&'static str, usize, usize) -> bool + Send + Sync>;

fn pak_checkpoint(
    sink: Option<&PakProgressSink>,
    phase: &'static str,
    done: usize,
    total: usize,
) -> Result<()> {
    match sink {
        Some(sink) if !sink(phase, done, total) => Err(Error::Cancelled {
            detail: format!("pak merge cancelled during {phase}"),
        }),
        _ => Ok(()),
    }
}

pub fn plan_merge(sources: &[PathBuf]) -> Result<MergePlan> {
    plan_merge_progress(sources, None)
}

/// [`plan_merge`] with progress/cancel per source pak.
pub fn plan_merge_progress(
    sources: &[PathBuf],
    progress: Option<&PakProgressSink>,
) -> Result<MergePlan> {
    let mut entries: std::collections::BTreeMap<String, Vec<MergeCandidate>> =
        std::collections::BTreeMap::new();
    let mut display_names = std::collections::BTreeMap::new();
    for (source, path) in sources.iter().enumerate() {
        pak_checkpoint(progress, "Analyzing paks", source, sources.len())?;
        hash_entries_streaming(path, |name, fingerprint| {
            let key = name.to_lowercase();
            if !display_names.contains_key(&key) {
                display_names.insert(key.clone(), name);
            }
            entries.entry(key).or_default().push(MergeCandidate {
                source,
                size: fingerprint.len as usize,
                hash: fingerprint.hash,
            });
        })?;
    }
    let mut conflict_keys = Vec::new();
    let mut identical = 0;
    for (name, candidates) in &entries {
        if MergePlan::same_content(candidates) {
            if candidates.len() > 1 {
                identical += 1;
            }
        } else {
            conflict_keys.push(name.clone());
        }
    }
    Ok(MergePlan {
        sources: sources.to_vec(),
        entries,
        display_names,
        conflict_keys,
        identical,
    })
}

impl MergePlan {
    fn same_content(candidates: &[MergeCandidate]) -> bool {
        candidates.first().is_some_and(|first| {
            candidates
                .iter()
                .all(|c| c.hash == first.hash && c.size == first.size)
        })
    }
    /// Keys whose candidates differ in content.
    #[must_use]
    pub fn conflicts(&self) -> &[String] {
        &self.conflict_keys
    }
    /// Entries duplicated identically across sources (auto-merged).
    #[must_use]
    pub const fn identical_duplicates(&self) -> usize {
        self.identical
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MergeReport {
    pub entries: usize,
    pub conflicts_resolved: usize,
    pub identical_duplicates: usize,
}

/// Merge `plan` into `dest`. `choices` maps a conflicted entry key to the
/// winning source index; unresolved conflicts are an error, never a
/// silent pick.
pub fn execute_merge<S: std::hash::BuildHasher>(
    plan: &MergePlan,
    choices: &std::collections::HashMap<String, usize, S>,
    dest: &Path,
) -> Result<MergeReport> {
    execute_merge_custom(plan, choices, &std::collections::HashMap::new(), dest)
}

/// Like [`execute_merge`], plus manual merged-result text
/// per entry key (the merge editor): ships verbatim under
/// the entry's display name and resolves its conflict.
/// Custom text for an entry the plan does not contain is
/// an error, never silently dropped.
pub fn execute_merge_custom<S: std::hash::BuildHasher, T: std::hash::BuildHasher>(
    plan: &MergePlan,
    choices: &std::collections::HashMap<String, usize, S>,
    custom: &std::collections::HashMap<String, String, T>,
    dest: &Path,
) -> Result<MergeReport> {
    execute_merge_custom_progress(plan, choices, custom, dest, None)
}

/// [`execute_merge_custom`] with progress/cancel per
/// source read; the destination pak writes only after
/// every entry is collected, so cancel leaves no partial
/// output.
pub fn execute_merge_custom_progress<S: std::hash::BuildHasher, T: std::hash::BuildHasher>(
    plan: &MergePlan,
    choices: &std::collections::HashMap<String, usize, S>,
    custom: &std::collections::HashMap<String, String, T>,
    dest: &Path,
    progress: Option<&PakProgressSink>,
) -> Result<MergeReport> {
    let mut custom_keys: Vec<&String> = custom.keys().collect();
    custom_keys.sort_unstable();
    for key in &custom_keys {
        if !plan.entries.contains_key(key.as_str()) {
            return Err(Error::msg(format!(
                "manual merged text for {key}, which is not in the merge plan"
            )));
        }
    }
    let conflicts = plan.conflicts();
    let unresolved: Vec<&String> = conflicts
        .iter()
        .filter(|name| !choices.contains_key(name.as_str()) && !custom.contains_key(name.as_str()))
        .collect();
    if !unresolved.is_empty() {
        return Err(Error::msg(format!(
            "{} unresolved merge conflict(s): {}",
            unresolved.len(),
            unresolved
                .iter()
                .take(5)
                .map(|n| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    // Winner per entry, re-validated against the plan: a
    // choice naming a non-candidate source used to panic on
    // plan.sources[winner] or silently drop the entry.
    let mut wanted: std::collections::BTreeMap<usize, Vec<(&String, MergeCandidate)>> =
        std::collections::BTreeMap::new();
    for (key, candidates) in &plan.entries {
        if custom.contains_key(key) {
            continue;
        }
        let winner = choices
            .get(key)
            .copied()
            .unwrap_or_else(|| candidates.first().map_or(0, |c| c.source));
        let Some(candidate) = candidates.iter().find(|c| c.source == winner) else {
            return Err(Error::msg(format!(
                "merge choice for {key} names source {winner}, which does not contain it"
            )));
        };
        wanted.entry(winner).or_default().push((key, *candidate));
    }
    let mut merged: Vec<(String, Vec<u8>)> = Vec::new();
    let wanted_total = wanted.len();
    for (done, (source, keys)) in wanted.into_iter().enumerate() {
        pak_checkpoint(progress, "Reading merged entries", done, wanted_total)?;
        let Some(path) = plan.sources.get(source) else {
            return Err(Error::msg(format!("merge plan has no source {source}")));
        };
        let mut remaining: std::collections::HashMap<&str, MergeCandidate> =
            keys.iter().map(|(k, c)| (k.as_str(), *c)).collect();
        for entry in read_entries(path)? {
            let key = entry.name.to_lowercase();
            let Some(candidate) = remaining.remove(key.as_str()) else {
                continue;
            };
            // Source changed since planning: never ship bytes
            // the plan did not analyze.
            if entry.data.len() != candidate.size
                || Fingerprint::of_bytes(&entry.data).hash != candidate.hash
            {
                return Err(Error::msg(format!(
                    "merge source {} entry {key} changed since planning; re-analyze",
                    path.display()
                )));
            }
            let display = plan.display_names.get(&key).cloned().unwrap_or(entry.name);
            merged.push((display, entry.data));
        }
        if !remaining.is_empty() {
            let mut missing: Vec<&str> = remaining.keys().copied().collect();
            missing.sort_unstable();
            return Err(Error::msg(format!(
                "merge source {} no longer contains: {}",
                path.display(),
                missing.join(", ")
            )));
        }
    }
    for key in &custom_keys {
        let display = plan
            .display_names
            .get(key.as_str())
            .cloned()
            .unwrap_or_else(|| (*key).clone());
        merged.push((display, custom[*key].clone().into_bytes()));
    }
    pak_checkpoint(progress, "Writing merged pak", wanted_total, wanted_total)?;
    merged.sort_by_cached_key(|a| a.0.to_lowercase());
    merged.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    let report = MergeReport {
        entries: merged.len(),
        conflicts_resolved: conflicts.len(),
        identical_duplicates: plan.identical_duplicates(),
    };
    write_pak(dest, &merged)?;
    Ok(report)
}

#[cfg(test)]
mod merge_tests;
