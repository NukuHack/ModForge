//! PAK files are plain ZIP archives. Writing: deflate level 9, empty
//! comment, entry time clamped to the ZIP epoch, `/` separators, entries
//! sorted by name (Java used filesystem walk order; sorted is deterministic
//! and the game does not care).

use crate::error::{Error, Result};
use crate::util::{fnv1a, fnv1a_update};
use std::io::{Read as _, Write as _};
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

/// Entry count, or Err when the pak cannot be opened at all
/// (callers that use the parallel mapper, which swallows open
/// failures into an empty vec, use this to report the loss).
pub fn entry_count(path: &Path) -> Result<usize> {
    Ok(open_pak(path)?.len())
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
pub fn hash_entry(path: &Path, inner: &str) -> Result<Option<(u64, u64)>> {
    use std::io::Read as _;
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
    let mut hash = fnv1a(&[]);
    let mut size = 0u64;
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    loop {
        let n = entry.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash = fnv1a_update(hash, &buf[..n]);
        size += n as u64;
    }
    Ok(Some((hash, size)))
}

pub fn read_entries_filtered(path: &Path, keep: impl Fn(&str) -> bool) -> Result<Vec<PakEntry>> {
    read_entries_filtered_limited(path, keep, |_| None)
}

/// [`read_entries_filtered`] where `limit` caps how many bytes
/// of each kept entry are decompressed (`None` = whole entry):
/// a header check over every texture in a pak must not inflate
/// every texture to read its first 148 bytes. One pak open for
/// the whole filtered set, unlike per-entry prefix reads.
pub fn read_entries_filtered_limited(
    path: &Path,
    keep: impl Fn(&str) -> bool,
    limit: impl Fn(&str) -> Option<u64>,
) -> Result<Vec<PakEntry>> {
    let (entries, failures) = read_entries_filtered_partial(path, keep, limit)?;
    match failures.into_iter().next() {
        Some((_, detail)) => Err(Error::msg(detail)),
        None => Ok(entries),
    }
}

/// `(entry name, detail)` for entries a partial read skipped.
pub type EntryFailures = Vec<(String, String)>;

/// [`read_entries_filtered_limited`] keeping the readable
/// entries when some are corrupt/oversized: failures come
/// back as `(entry name, detail)` instead of poisoning the
/// whole pak. Browsing/validation callers use this so one
/// bad entry cannot hide every other check; whole-pak
/// readers (merge/export) keep the strict form above.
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
    drop(zip);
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

/// Entries in canonical write order: normalized (`/`
/// separators, known KCD2 directory segments in vanilla
/// casing) names, sorted. Shared by the writer and read-back
/// verification so both agree on what a correct pak contains.
fn canonical_entries(entries: &[(String, Vec<u8>)]) -> Vec<(String, &[u8])> {
    let mut sorted: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(name, data)| (crate::paths::canonical_inner_path(name), data.as_slice()))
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
    let expected = canonical_entries(entries);
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)
        .map_err(|e| Error::msg(format!("pak verification failed: cannot reopen: {e}")))?;
    if zip.len() != expected.len() {
        return Err(Error::msg(format!(
            "pak verification failed: {} entries written, {} staged",
            zip.len(),
            expected.len()
        )));
    }
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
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
        if entry.size() != data.len() as u64 {
            return Err(Error::msg(format!(
                "pak verification failed: {name} is {} bytes, staged {}",
                entry.size(),
                data.len()
            )));
        }
        let mut hash = fnv1a(&[]);
        loop {
            let read = entry.read(&mut buf).map_err(|e| {
                Error::msg(format!("pak verification failed: {name} decompress: {e}"))
            })?;
            if read == 0 {
                break;
            }
            hash = fnv1a_update(hash, &buf[..read]);
        }
        if hash != fnv1a(data) {
            return Err(Error::msg(format!(
                "pak verification failed: {name} content hash mismatch"
            )));
        }
    }
    Ok(())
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
            return Err(Error::UnsafePath { name: name.clone() });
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
    let needed = entries
        .iter()
        .map(|(_, data)| data.len() as u64)
        .sum::<u64>()
        .saturating_add((entries.len() as u64).saturating_mul(256));
    crate::util::ensure_disk_space(dest.parent().unwrap_or(dest), needed, "writing this pak")?;
    // Atomic: a failed pack must not destroy the previous pak.
    // Unique temp name, never a fixed path a planted symlink
    // could redirect into another file.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dest.with_extension(format!("pak.tmp-{}-{n}", std::process::id()));
    let result = (|| -> Result<()> {
        let file = std::fs::File::create(&tmp)?;
        let mut zip = zip::ZipWriter::new(file);
        for (name, data) in canonical_entries(entries) {
            zip.start_file(&name, zip_options_for(&name))?;
            zip.write_all(data)?;
        }
        let file = zip.finish()?;
        file.sync_all()?;
        // Read back and verify before the atomic replace: a
        // truncated/corrupt pak must never become the final file
        // (the previous pak stays untouched on failure).
        verify_pak(&tmp, entries)?;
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
                    .trim_end_matches([' ', '.'])
                    .to_uppercase();
                if RESERVED.contains(&stem.as_str()) {
                    return None;
                }
                out.push(part);
                any = true;
            }
        }
    }
    any.then_some(out)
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
        read_collected_bytes(self.loose(), self.pak(), self.inner())?.ok_or_else(|| {
            Error::msg(format!(
                "{} not readable (missing or over the size cap)",
                self.location()
            ))
        })
    }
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
            let inner = root
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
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
    let task_count = tasks.len();
    let root = root.to_path_buf();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(task_count.max(1));
    let results: Vec<(Vec<T>, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((_, task)) = tasks.get(slot) else {
                            break;
                        };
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
                        mine.push((entries, skipped));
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
    // A panicked worker drops its unfinished tasks; count
    // them skipped instead of reporting a clean partial load.
    skipped += task_count.saturating_sub(results.len());
    for (entries, task_skipped) in results {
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
            let inner = rel.to_string_lossy().replace('\\', "/");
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
mod tests {
    use super::*;

    #[test]
    fn map_entries_counts_skipped_and_budget_parity() {
        let dir = crate::util::temp_dir("pak-map-counted");
        let pak = dir.join("x.pak");
        let entries: Vec<(String, Vec<u8>)> = (0..20)
            .map(|i| {
                (
                    format!("Libs/Tables/t{i}.xml"),
                    format!("<x>{i}</x>").into_bytes(),
                )
            })
            .collect();
        write_pak(&pak, &entries).unwrap();
        let (all, skipped) = map_entries_parallel(&pak, |_| true, |name, _| name.to_owned());
        assert_eq!((all.len(), skipped), (20, 0));
        // Sequential (budget 1) and parallel agree.
        let (one, skipped_one) =
            map_entries_parallel_budget(&pak, |_| true, |name, _| name.to_owned(), 1);
        assert_eq!(one, all);
        assert_eq!(skipped_one, 0);
        // Unopenable pak is one skipped, not a clean empty.
        let (none, skipped) = map_entries_parallel(
            &dir.join("missing.pak"),
            |_| true,
            |name, _| name.to_owned(),
        );
        assert!(none.is_empty());
        assert_eq!(skipped, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_unpack_round_trip() {
        let dir = crate::util::temp_dir("pak");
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

    /// Symlinks inside a mod folder must not let collect/copy/
    /// delete/pack/unpack escape it, and a link loop must not
    /// hang the walk.
    #[cfg(unix)]
    #[test]
    fn symlinks_never_escape() {
        use std::os::unix::fs::symlink;
        let dir = crate::util::temp_dir("pak-symlinks");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        let mod_dir = dir.join("Mods/my_mod");
        std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
        std::fs::write(mod_dir.join("mod.manifest"), "<kcd_mod/>").unwrap();
        std::fs::write(mod_dir.join("Data/real.txt"), "real").unwrap();
        symlink(outside.join("secret.txt"), mod_dir.join("Data/link.txt")).unwrap();
        symlink(&outside, mod_dir.join("Data/linkdir")).unwrap();
        symlink(&mod_dir, mod_dir.join("Data/loop")).unwrap();
        symlink(dir.join("missing"), mod_dir.join("Data/dangling")).unwrap();

        // collect: only real files, loop does not hang.
        let mut files = Vec::new();
        collect_files(&mod_dir, &mut files);
        let names: Vec<String> = files
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["real.txt", "mod.manifest"], "{files:?}");

        // copy: links skipped, outside content not pulled in.
        let dest = dir.join("copy");
        copy_tree(&mod_dir, &dest).unwrap();
        assert!(dest.join("Data/real.txt").exists());
        dest.join("Data/link.txt").symlink_metadata().unwrap_err();
        dest.join("Data/linkdir").symlink_metadata().unwrap_err();

        // copy into/through a symlinked dest is refused.
        let link_dest = dir.join("link-dest");
        symlink(&outside, &link_dest).unwrap();
        copy_tree(&mod_dir, &link_dest).unwrap_err();
        let dest2 = dir.join("copy2");
        std::fs::create_dir_all(&dest2).unwrap();
        symlink(&outside, dest2.join("Data")).unwrap();
        copy_tree(&mod_dir, &dest2).unwrap_err();
        assert!(!outside.join("real.txt").exists());

        // pack: no secret in the pak.
        let pak = dir.join("out.pak");
        pack_folder(&mod_dir, &pak, |_| true).unwrap();
        assert_eq!(
            entry_names(&pak).unwrap(),
            ["Data/real.txt", "mod.manifest"]
        );

        // unpack: a pre-existing symlinked dir in dest is not
        // written through.
        let unpack_dest = dir.join("unpack");
        std::fs::create_dir_all(&unpack_dest).unwrap();
        symlink(&outside, unpack_dest.join("Data")).unwrap();
        assert!(unpack_archive(&pak, &unpack_dest, |_| true, true).unwrap());
        assert!(!outside.join("real.txt").exists());
        assert!(unpack_dest.join("mod.manifest").exists());

        // delete: tree with links deletes links, outside intact;
        // deleting a link itself unlinks only the link.
        delete_recursively(&mod_dir).unwrap();
        assert!(!mod_dir.exists());
        assert_eq!(
            std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
            "secret"
        );
        let lone = dir.join("lone-link");
        symlink(&outside, &lone).unwrap();
        delete_recursively(&lone).unwrap();
        assert!(outside.join("secret.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Windows junction (no elevation needed, unlike dir
    /// symlinks): collect must skip it, is_plain_dir must refuse
    /// it, and delete_recursively must unlink the junction itself
    /// without touching the target. Runs in the Windows CI job.
    #[cfg(windows)]
    #[test]
    fn junction_never_escapes() {
        let dir = crate::util::temp_dir("pak-junction");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        let mod_dir = dir.join("Mods/my_mod");
        std::fs::create_dir_all(mod_dir.join("Data")).unwrap();
        std::fs::write(mod_dir.join("Data/real.txt"), "real").unwrap();
        let junction = mod_dir.join("Data/linkdir");
        // ComSpec is the documented cmd.exe path; bare "cmd"
        // failed to spawn on the Windows CI runner.
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_owned());
        // cmd /C takes the rest of the command line verbatim;
        // separately-quoted args make mklink see literal quotes
        // and fail. raw_arg passes one exact command string.
        use std::os::windows::process::CommandExt as _;
        let output = std::process::Command::new(&comspec)
            .raw_arg(format!(
                "/C mklink /J \"{}\" \"{}\"",
                junction.display(),
                outside.display()
            ))
            .output()
            .unwrap_or_else(|e| panic!("spawning {comspec} for mklink /J: {e}"));
        assert!(
            output.status.success(),
            "mklink /J failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!is_plain_dir(&junction));
        assert!(is_plain_dir(&mod_dir));
        let mut files = Vec::new();
        collect_files(&mod_dir, &mut files);
        assert_eq!(files.len(), 1, "{files:?}");
        delete_recursively(&junction).unwrap();
        assert!(junction.symlink_metadata().is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
            "secret"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn safe_join_windows_names() {
        let base = Path::new("base");
        for bad in [
            "CON",
            "con.txt",
            "NUL.pak",
            "PRN",
            "AUX/Data/x.txt",
            "COM0",
            "com9.txt",
            "LPT0",
            "lpt1.txt",
            "CONIN$",
            "conout$.txt",
            "con .txt",
            "Data/trailing.",
            "Data/trailing ",
            "Data./x.txt",
            "Data /x.txt",
            "C:evil",
            "file:stream",
        ] {
            assert!(safe_join(base, bad).is_none(), "{bad} must be rejected");
        }
        for good in ["console.txt", "com10.txt", "lpt.txt", "Data/x.pak", "a.b/c"] {
            assert!(safe_join(base, good).is_some(), "{good} must be allowed");
        }
    }
    #[test]
    fn write_pak_is_deterministic() {
        let dir = crate::util::temp_dir("pak-determinism");
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("Libs/Tables/perk.xml".into(), b"<perk/>".repeat(500)),
            (
                "audio/voice.ogg".into(),
                (0u8..=255).cycle().take(4096).collect(),
            ),
            ("Scripts/main.lua".into(), b"print('hi')".to_vec()),
            ("empty.txt".into(), Vec::new()),
        ];
        let a = dir.join("a.pak");
        let b = dir.join("b.pak");
        let c = dir.join("c.pak");
        write_pak(&a, &entries).unwrap();
        // Shuffled input order and backslash separators: same bytes.
        let shuffled: Vec<(String, Vec<u8>)> = vec![
            entries[2].clone(),
            ("audio\\voice.ogg".into(), entries[1].1.clone()),
            entries[3].clone(),
            entries[0].clone(),
        ];
        write_pak(&b, &shuffled).unwrap();
        write_pak(&c, &entries).unwrap();
        let bytes_a = std::fs::read(&a).unwrap();
        assert_eq!(bytes_a, std::fs::read(&b).unwrap(), "order/separators");
        assert_eq!(bytes_a, std::fs::read(&c).unwrap(), "repeat write");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_filtered_read_keeps_good_entries() {
        let dir = crate::util::temp_dir("pak-partial");
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("a.txt".into(), b"alpha".to_vec()),
            ("audio/voice.ogg".into(), b"VOICEDATA-0123456789".to_vec()),
        ];
        let pak = dir.join("out.pak");
        write_pak(&pak, &entries).unwrap();
        let mut bytes = std::fs::read(&pak).unwrap();
        let at = bytes
            .windows(9)
            .position(|w| w == b"VOICEDATA")
            .expect("stored payload present verbatim");
        bytes[at] ^= 0xFF;
        std::fs::write(&pak, &bytes).unwrap();
        // Strict read fails whole-pak; partial keeps a.txt and
        // names the corrupt entry.
        read_entries_filtered(&pak, |_| true).unwrap_err();
        let (kept, failures) = read_entries_filtered_partial(&pak, |_| true, |_| None).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "a.txt");
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].0, "audio/voice.ogg");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_pak_catches_mismatch_and_corruption() {
        let dir = crate::util::temp_dir("pak-verify");
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("a.txt".into(), b"alpha".to_vec()),
            // Stored (uncompressed) so a flipped byte is a content
            // change, not a decompression error.
            ("audio/voice.ogg".into(), b"VOICEDATA-0123456789".to_vec()),
        ];
        let pak = dir.join("out.pak");
        write_pak(&pak, &entries).unwrap();
        verify_pak(&pak, &entries).unwrap();

        // Staged content differs from what is in the pak.
        let mut altered = entries.clone();
        altered[0].1 = b"omega".to_vec();
        assert!(verify_pak(&pak, &altered).is_err(), "content mismatch");
        assert!(verify_pak(&pak, &entries[..1]).is_err(), "missing entry");
        let mut extra = entries.clone();
        extra.push(("z.txt".into(), b"z".to_vec()));
        assert!(verify_pak(&pak, &extra).is_err(), "extra entry");

        // Flip a byte inside the stored entry's payload.
        let mut bytes = std::fs::read(&pak).unwrap();
        let at = bytes
            .windows(9)
            .position(|w| w == b"VOICEDATA")
            .expect("stored payload present verbatim");
        bytes[at] ^= 0xFF;
        let corrupt = dir.join("corrupt.pak");
        std::fs::write(&corrupt, &bytes).unwrap();
        assert!(verify_pak(&corrupt, &entries).is_err(), "flipped byte");

        // Truncated pak cannot verify.
        let truncated = dir.join("truncated.pak");
        std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
        assert!(verify_pak(&truncated, &entries).is_err(), "truncated");

        // A failed write leaves the previous pak untouched.
        let before = std::fs::read(&pak).unwrap();
        let dup = vec![
            ("a.txt".into(), b"1".to_vec()),
            ("A.TXT".into(), b"2".to_vec()),
        ];
        assert!(write_pak(&pak, &dup).is_err());
        assert_eq!(std::fs::read(&pak).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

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

pub fn plan_merge(sources: &[PathBuf]) -> Result<MergePlan> {
    let mut entries: std::collections::BTreeMap<String, Vec<MergeCandidate>> =
        std::collections::BTreeMap::new();
    let mut display_names = std::collections::BTreeMap::new();
    for (source, path) in sources.iter().enumerate() {
        for entry in read_entries(path)? {
            let key = entry.name.to_lowercase();
            if !display_names.contains_key(&key) {
                display_names.insert(key.clone(), entry.name);
            }
            entries.entry(key).or_default().push(MergeCandidate {
                source,
                size: entry.data.len(),
                hash: fnv1a(&entry.data),
            });
        }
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
    let conflicts = plan.conflicts();
    let unresolved: Vec<&String> = conflicts
        .iter()
        .filter(|name| !choices.contains_key(name.as_str()))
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
    for (source, keys) in wanted {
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
            if entry.data.len() != candidate.size || fnv1a(&entry.data) != candidate.hash {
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
mod merge_tests {
    use super::*;

    #[test]
    fn merge_conflicts_need_resolution() {
        let dir = crate::util::temp_dir("merge");
        let a = dir.join("a.pak");
        let b = dir.join("b.pak");
        write_pak(
            &a,
            &[
                ("Libs/Tables/perk.xml".into(), b"from-a".to_vec()),
                ("shared.txt".into(), b"same".to_vec()),
                ("only-a.txt".into(), b"a".to_vec()),
            ],
        )
        .unwrap();
        write_pak(
            &b,
            &[
                ("libs/tables/PERK.xml".into(), b"from-b".to_vec()),
                ("shared.txt".into(), b"same".to_vec()),
                ("only-b.txt".into(), b"b".to_vec()),
            ],
        )
        .unwrap();
        let plan = plan_merge(&[a, b]).unwrap();
        assert_eq!(plan.conflicts().len(), 1);
        assert_eq!(plan.identical_duplicates(), 1);
        let dest = dir.join("merged.pak");
        // unresolved -> error, no silent pick
        let _ = execute_merge(&plan, &std::collections::HashMap::new(), &dest).unwrap_err();
        assert!(!dest.exists());
        let mut choices = std::collections::HashMap::new();
        choices.insert("libs/tables/perk.xml".to_owned(), 1usize);
        let report = execute_merge(&plan, &choices, &dest).unwrap();
        assert_eq!(report.entries, 4);
        assert_eq!(report.conflicts_resolved, 1);
        let entries = read_entries(&dest).unwrap();
        let perk = entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("libs/tables/perk.xml"))
            .unwrap();
        assert_eq!(perk.data, b"from-b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_execute_revalidates_plan() {
        let dir = crate::util::temp_dir("merge-revalidate");
        let a = dir.join("a.pak");
        let b = dir.join("b.pak");
        write_pak(&a, &[("x.txt".into(), b"from-a".to_vec())]).unwrap();
        write_pak(&b, &[("x.txt".into(), b"from-b".to_vec())]).unwrap();
        let plan = plan_merge(&[a, b.clone()]).unwrap();
        let dest = dir.join("merged.pak");
        // Winner that is not a candidate: error, not panic/drop.
        let bad = std::collections::HashMap::from([("x.txt".to_owned(), 9usize)]);
        let _ = execute_merge(&plan, &bad, &dest).unwrap_err();
        assert!(!dest.exists());
        // Source mutated after planning: error, no dest.
        write_pak(&b, &[("x.txt".into(), b"tampered!".to_vec())]).unwrap();
        let choice = std::collections::HashMap::from([("x.txt".to_owned(), 1usize)]);
        let _ = execute_merge(&plan, &choice, &dest).unwrap_err();
        assert!(!dest.exists());
        // Entry vanished after planning: error, no dest.
        write_pak(&b, &[("y.txt".into(), b"other".to_vec())]).unwrap();
        let _ = execute_merge(&plan, &choice, &dest).unwrap_err();
        assert!(!dest.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
