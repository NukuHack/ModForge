//! Installing mods from archives: format sniffed
//! by magic bytes — zip, tar, tar.gz/gz, 7z, rar — extracted to a staging
//! folder inside Mods/, guarded against zip-slip and zip bombs, then every
//! folder containing `mod.manifest` (depth ≤ 3) is placed into Mods/.
//! The same guarded readers power re-pack (`repack_archive`):
//! any supported archive rewritten as a `.pak` beside it.

use crate::error::{Error, Result};
use crate::pak::{copy_tree, delete_tree_quiet, safe_join};
use crate::util::{os_string, random_string};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 200_000;
const MAX_EXPANDED: u64 = 8 * 1024 * 1024 * 1024;
/// Per-entry expanded cap. A legit mod's largest single file is a
/// `.pak`; even a texture-overhaul pak is far under 4 GiB, while
/// half the total budget still bounds what one entry (in
/// particular a RAR entry whose header understates its size, see
/// `extract_rar`) may legitimately expand to.
const MAX_ENTRY_EXPANDED: u64 = 4 * 1024 * 1024 * 1024;
/// Compression-ratio (zip-bomb) guard: an entry — or the whole
/// archive — expanding past this size at more than
/// `MAX_RATIO`:1 is rejected even when the absolute caps and
/// free space would allow it. Legit mods are mostly `.pak`
/// (already deflated, ratio near 1) and XML/text (rarely past
/// ~50:1); 64 MiB of >100:1 content is a bomb shape, not a mod.
const MAX_RATIO: u64 = 100;
const RATIO_MIN_EXPANDED: u64 = 64 * 1024 * 1024;

/// Ratio verdict shared by per-entry and whole-archive checks.
const fn ratio_exceeded(expanded: u64, compressed: u64) -> bool {
    expanded > RATIO_MIN_EXPANDED && expanded > compressed.saturating_mul(MAX_RATIO)
}

#[derive(Default)]
struct Guard {
    entries: usize,
    bytes: u64,
    /// Case-folded file paths already claimed: `A.txt` + `a.txt`
    /// (or an exact duplicate) would silently overwrite each other
    /// on Windows/macOS, so the second one is rejected.
    seen_files: crate::util::FastSet<String>,
    /// Case-folded ancestor directories of claimed files, so a
    /// file/dir name collision (`a` file + `A/b` file) is caught too.
    seen_dirs: crate::util::FastSet<String>,
    /// Staging dir, for the free-space precheck. Empty in unit
    /// tests that exercise only the caps (query fails -> proceed).
    staging: PathBuf,
    /// Remaining free bytes from the last free-space query, minus
    /// declared sizes since. Lets `check_declared` skip a statvfs
    /// per entry; re-queried when the budget runs out.
    space_budget: Option<u64>,
}

/// Unix mode type bits say symlink (zip unix_mode, 7z mode in the
/// high half of windows_attributes, RAR file_attr on Unix hosts).
const fn mode_is_symlink(mode: u32) -> bool {
    mode & 0o170_000 == 0o120_000
}

/// Unix mode type bits present and neither regular file nor
/// directory (FIFO/device/socket; symlink handled separately):
/// skipped like tar's non-regular entries instead of becoming
/// a regular file with the entry's payload text. Type 0 =
/// unknown (Windows-created archives) stays a regular file.
const fn mode_is_nonregular(mode: u32) -> bool {
    let kind = mode & 0o170_000;
    kind != 0 && kind != 0o100_000 && kind != 0o040_000
}

/// Windows `FILE_ATTRIBUTE_REPARSE_POINT`.
const REPARSE_POINT: u32 = 0x400;

/// 7z symlink: unix mode in the high half of `windows_attributes`,
/// or the Windows reparse-point bit in the low half.
const fn sevenz_is_symlink(windows_attributes: u32) -> bool {
    mode_is_symlink(windows_attributes >> 16) || (windows_attributes & REPARSE_POINT != 0)
}

/// RAR symlink: `file_attr` is a unix mode on Unix hosts, DOS
/// attributes on Windows hosts. The reparse bit only counts when
/// no unix file-type bits are present — otherwise bit 0x400 is
/// just the setgid bit of a regular unix file.
const fn rar_is_symlink(file_attr: u32) -> bool {
    mode_is_symlink(file_attr) || ((file_attr & 0o170_000 == 0) && (file_attr & REPARSE_POINT != 0))
}

/// Collision key for an entry path: NFC-normalized, case-folded,
/// with trailing dots/spaces trimmed per component (`a.`/`a `
/// alias `a` on Windows; `safe_join` rejects those names
/// outright, this is defense in depth so the guard stays correct
/// on its own). NFC matters on normalization-insensitive
/// filesystems (APFS): precomposed `é` and `e` + combining acute
/// are the same file there. Case folding uses full Unicode
/// lowercase; trim before and after folding (folding can produce
/// a trailing space/dot only from characters that already were).
fn collision_key(normalized_path: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    // Resolve `.`/`..`/empty components the way safe_join
    // does, or `a/./b` and `a//b` bypass the duplicate guard
    // and overwrite `a/b`.
    if normalized_path.is_ascii() {
        // Fast path (nearly every entry): one allocation, no
        // per-part String/NFC iterator. ASCII is already NFC
        // and ASCII lowercase is the full fold. Component
        // starts are remembered so `..` can pop the last one;
        // a part that trims to empty (`...`, `. `) still
        // occupies a component, exactly as the general path.
        let mut out = String::with_capacity(normalized_path.len());
        let mut starts: Vec<usize> = Vec::new();
        for part in normalized_path.trim_end_matches('/').split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if let Some(start) = starts.pop() {
                        out.truncate(start);
                    }
                }
                _ => {
                    starts.push(out.len());
                    if starts.len() > 1 {
                        out.push('/');
                    }
                    out.extend(
                        part.trim_end_matches(['.', ' '])
                            .bytes()
                            .map(|b| b.to_ascii_lowercase() as char),
                    );
                }
            }
        }
        return out;
    }
    let mut parts: Vec<String> = Vec::new();
    for part in normalized_path.trim_end_matches('/').split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(
                part.trim_end_matches(['.', ' '])
                    .nfc()
                    .collect::<String>()
                    .to_lowercase(),
            ),
        }
    }
    parts.join("/")
}

impl Guard {
    fn entry(&mut self, name: &str, staging: &Path) -> Result<Option<PathBuf>> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(Error::LimitExceeded {
                detail: "Archive has too many entries".to_owned(),
            });
        }
        // Borrowed unless a backslash actually needs
        // normalizing: the value is identical either way,
        // so every rejection below is unchanged.
        let normalized: std::borrow::Cow<'_, str> = if name.contains('\\') {
            std::borrow::Cow::Owned(name.replace('\\', "/"))
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        // Absolute (incl. UNC after normalization) entries are
        // rejected outright instead of silently re-rooted.
        if normalized.starts_with('/') {
            return Err(Error::UnsafePath {
                name: name.to_owned(),
            });
        }
        let trimmed = normalized.as_ref();
        if trimmed.is_empty() || trimmed == "." {
            return Ok(None);
        }
        // `..` anywhere that escapes is blocked, aborting the whole install.
        let Some(path) = safe_join(staging, trimmed).filter(|p| p != staging) else {
            return Err(Error::UnsafePath {
                name: name.to_owned(),
            });
        };
        // Case-insensitive collision check on the normalized path.
        let folded = collision_key(trimmed);
        // Ancestors are the '/'-prefixes of the folded path;
        // walk them in place instead of collecting a Vec.
        let ancestor_is_file = {
            let mut rest = folded.as_str();
            let mut found = false;
            while let Some((parent, _)) = rest.rsplit_once('/') {
                if self.seen_files.contains(parent) {
                    found = true;
                    break;
                }
                rest = parent;
            }
            found
        };
        if self.seen_files.contains(&folded) || self.seen_dirs.contains(&folded) || ancestor_is_file
        {
            return Err(Error::msg(format!(
                "Archive has duplicate or case-colliding entry: {name}"
            )));
        }
        {
            let mut rest = folded.as_str();
            while let Some((parent, _)) = rest.rsplit_once('/') {
                if !self.seen_dirs.contains(parent) {
                    self.seen_dirs.insert(parent.to_owned());
                }
                rest = parent;
            }
        }
        self.seen_files.insert(folded);
        Ok(Some(path))
    }
    /// Reject before reading when the header's declared unpacked
    /// size already busts the per-entry cap or the remaining
    /// total budget (RAR used to read the whole entry into RAM
    /// before any check). Actual bytes are still counted while
    /// writing, so a lying header gains nothing.
    fn check_declared(&mut self, declared: u64) -> Result<()> {
        if declared > MAX_ENTRY_EXPANDED {
            return Err(Error::LimitExceeded {
                detail: "Archive entry expands beyond the allowed size".to_owned(),
            });
        }
        if self.bytes.saturating_add(declared) > MAX_EXPANDED {
            return Err(Error::LimitExceeded {
                detail: "Archive expands beyond the allowed size".to_owned(),
            });
        }
        self.check_space(declared)
    }
    /// Per-entry compression-ratio check where the format
    /// reports a trustworthy compressed size (zip). 7z solid
    /// blocks and RAR do not, so those rely on the
    /// whole-archive ratio check in `extract`.
    fn check_ratio(declared: u64, compressed: u64) -> Result<()> {
        if ratio_exceeded(declared, compressed) {
            return Err(Error::LimitExceeded {
                detail: "Archive entry expands at a zip-bomb compression ratio".to_owned(),
            });
        }
        Ok(())
    }
    /// Free-space precheck for the next `needed` declared bytes:
    /// error before writing when they plainly do not fit, rather
    /// than filling the disk mid-extraction. Cached budget (see
    /// `space_budget`); an unanswerable query proceeds.
    fn check_space(&mut self, needed: u64) -> Result<()> {
        if let Some(budget) = self.space_budget
            && needed <= budget
        {
            self.space_budget = Some(budget - needed);
            return Ok(());
        }
        let Some(free) = crate::util::available_space(&self.staging) else {
            return Ok(());
        };
        if free < needed {
            return Err(Error::DiskSpace {
                what: "extracting this archive".to_owned(),
                needed,
                free,
                path: self.staging.clone(),
            });
        }
        self.space_budget = Some(free - needed);
        Ok(())
    }
    /// Account for an entry extracted by an external decoder
    /// (RAR `extract_to`, which cannot be bounded mid-stream):
    /// verify the actual size against both caps and delete the
    /// file on overflow so a lying header leaves nothing behind
    /// (the staging dir is deleted on error anyway).
    fn record_actual(&mut self, target: &Path, actual: u64) -> Result<()> {
        self.bytes = self.bytes.saturating_add(actual);
        if actual > MAX_ENTRY_EXPANDED {
            let _ = std::fs::remove_file(target);
            return Err(Error::LimitExceeded {
                detail: "Archive entry expands beyond the allowed size".to_owned(),
            });
        }
        if self.bytes > MAX_EXPANDED {
            let _ = std::fs::remove_file(target);
            return Err(Error::LimitExceeded {
                detail: "Archive expands beyond the allowed size".to_owned(),
            });
        }
        Ok(())
    }
    fn write_reader(&mut self, target: &Path, reader: &mut dyn Read) -> Result<()> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Temp file in the same directory + rename: a failed
        // or capped entry never leaves a partial file at the
        // target path (the install swap already made the
        // user-visible destination atomic; this closes the
        // staging-internal window too).
        let parent = target.parent().unwrap_or_else(|| Path::new("."));
        let temp = parent.join(format!(".modforge-part-{}", random_string(12)));
        let result = self.write_reader_to(&temp, reader);
        match result {
            Ok(()) => std::fs::rename(&temp, target).map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                e.into()
            }),
            Err(e) => {
                let _ = std::fs::remove_file(&temp);
                Err(e)
            }
        }
    }
    fn write_reader_to(&mut self, target: &Path, reader: &mut dyn Read) -> Result<()> {
        let mut file = std::fs::File::create(target)?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut entry_bytes: u64 = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            entry_bytes = entry_bytes.saturating_add(n as u64);
            self.bytes = self.bytes.saturating_add(n as u64);
            // Abort before writing the chunk that busts a cap;
            // the caller removes the temp file.
            if entry_bytes > MAX_ENTRY_EXPANDED {
                return Err(Error::LimitExceeded {
                    detail: "Archive entry expands beyond the allowed size".to_owned(),
                });
            }
            if self.bytes > MAX_EXPANDED {
                return Err(Error::LimitExceeded {
                    detail: "Archive expands beyond the allowed size".to_owned(),
                });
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
        .filter_map(std::result::Result::ok)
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

/// How RAR extraction runs. UnRAR is native C++ — the one
/// memory-unsafe parser in the app — so the GUI isolates it in
/// a child process (crash/hang containment, not a sandbox: the
/// child runs with the user's privileges, but a native crash
/// becomes a clean install error instead of taking the GUI and
/// its unsaved editor state down, and a pathological archive
/// can be timed out and killed).
#[derive(Debug, Clone)]
pub enum RarExtractor {
    /// In-process (tests, fuzzing, CLI).
    InProcess,
    /// Re-exec this binary with `--extract-rar <archive> <staging>`.
    Subprocess(PathBuf),
}

/// Outcome of a successful archive install. Enabling in
/// `mod_order.txt` happens here in core (not GUI-side); a
/// failure there does not undo the install but is reported
/// as a warning instead of looking like full success.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    /// Placed folder names (= manifest modids), in root order.
    pub placed: Vec<String>,
    /// Non-fatal problems (installed but not enabled).
    pub warnings: Vec<String>,
}

/// Install one archive into `mods_dir`.
pub fn install_archive(archive: &Path, mods_dir: &Path) -> Result<InstallOutcome> {
    install_archive_with(archive, mods_dir, &RarExtractor::InProcess)
}

/// [`install_archive`] with an explicit RAR extraction strategy.
pub fn install_archive_with(
    archive: &Path,
    mods_dir: &Path,
    rar: &RarExtractor,
) -> Result<InstallOutcome> {
    std::fs::create_dir_all(mods_dir)?;
    cleanup_stale_install_dirs(mods_dir, std::time::Duration::from_secs(24 * 60 * 60));
    let staging = mods_dir.join(format!(".install-{}", random_string(12)));
    std::fs::create_dir_all(&staging)?;
    let result = install_inner(archive, mods_dir, &staging, rar);
    delete_tree_quiet(&staging);
    result
}

/// Remove crash-orphaned staging/fresh-copy dirs older than
/// `max_age` (a live install's dirs are minutes old; another
/// instance mid-install is likewise far under a day).
/// `.install-old-*` backups are never auto-deleted: after a
/// crash mid-swap one may hold the only copy of a previous
/// mod version, and only the user can judge that.
fn cleanup_stale_install_dirs(mods_dir: &Path, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(mods_dir) else {
        return;
    };
    for entry in entries.filter_map(std::result::Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Exact shapes this module creates (12 hex chars): a
        // user folder named `.install-notes` is not staging
        // and must never be pruned.
        let ours = [".install-", ".install-new-"].iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|rest| rest.len() == 12 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
        });
        if !ours {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let stale = meta
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if stale {
            delete_tree_quiet(&path);
        }
    }
}

/// One mod root resolved to its destination, validated before
/// anything is placed.
struct PlannedInstall {
    root: PathBuf,
    folder: String,
    dest: PathBuf,
    manifest_path: Option<PathBuf>,
}

fn install_inner(
    archive: &Path,
    mods_dir: &Path,
    staging: &Path,
    rar: &RarExtractor,
) -> Result<InstallOutcome> {
    extract(archive, staging, rar)?;
    let roots = find_mod_roots(staging);
    if roots.is_empty() {
        return Err(Error::msg(
            "No mod.manifest found in the archive \u{2013} this does not look like a KCD2 mod.",
        ));
    }
    // Resolve and validate every root/destination before
    // placing any: same-modid roots used to overwrite each
    // other sequentially, and a late failure (symlink dest)
    // left earlier roots installed with no report.
    let mut plans: Vec<PlannedInstall> = Vec::new();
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
        if let Some(first) = plans
            .iter()
            .find(|plan| plan.folder.eq_ignore_ascii_case(&folder))
        {
            return Err(Error::msg(format!(
                "archive contains two mod roots for the same destination folder {folder:?} ({} and {}); refusing to install either",
                first.root.display(),
                root.display()
            )));
        }
        let dest = mods_dir.join(&folder);
        if let Ok(meta) = dest.symlink_metadata() {
            if meta.file_type().is_symlink() {
                return Err(Error::msg(format!(
                    "Refusing to install over symlink {}",
                    dest.display()
                )));
            }
            if !meta.is_dir() {
                return Err(Error::msg(format!(
                    "Refusing to install over non-folder {}",
                    dest.display()
                )));
            }
        }
        // An existing folder differing only by case would end
        // up beside the new one on Linux (duplicate modid on
        // scan) and is the same folder on Windows/macOS.
        if let Ok(rd) = std::fs::read_dir(mods_dir) {
            for entry in rd.filter_map(std::result::Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != folder && name.eq_ignore_ascii_case(&folder) {
                    return Err(Error::msg(format!(
                        "folder {} already exists with different casing than install destination {folder:?}; rename or remove it first",
                        entry.path().display()
                    )));
                }
            }
        }
        plans.push(PlannedInstall {
            root,
            folder,
            dest,
            manifest_path,
        });
    }

    // Stage every fresh copy before swapping any in: a copy
    // failure then leaves all previous versions intact.
    let mut staged: Vec<PathBuf> = Vec::new();
    let stage_result = (|| -> Result<()> {
        for plan in &plans {
            let fresh = mods_dir.join(format!(".install-new-{}", random_string(12)));
            std::fs::create_dir_all(&fresh)?;
            // Track before copying so a failed copy is cleaned too.
            staged.push(fresh.clone());
            copy_tree(&plan.root, &fresh)?;
            // normalize manifest casing for case-sensitive filesystems
            if let Some(mp) = &plan.manifest_path {
                let name = os_string(mp.file_name());
                if name != "mod.manifest" {
                    let _ = std::fs::rename(fresh.join(&name), fresh.join("mod.manifest"));
                }
            }
        }
        Ok(())
    })();
    if let Err(e) = stage_result {
        for fresh in &staged {
            delete_tree_quiet(fresh);
        }
        return Err(e);
    }

    // Swap all in (see swap_planned): mid-swap failure rolls
    // the already-swapped mods back.
    swap_planned(&plans, &staged, mods_dir, &mut |from, to| {
        std::fs::rename(from, to)
    })?;

    let placed: Vec<String> = plans.iter().map(|plan| plan.folder.clone()).collect();
    let mut warnings = Vec::new();
    for name in &placed {
        if let Err(e) = crate::mods::enable_in_mod_order(mods_dir, name) {
            warnings.push(format!("{name} installed but not enabled: {e}"));
        }
    }
    Ok(InstallOutcome { placed, warnings })
}

/// Swap every staged fresh copy into its destination, keeping
/// each replaced folder as a `.install-old-*` backup until the
/// last swap lands. A mid-swap failure rolls the already-
/// swapped mods back (and restores the half-swapped one); if
/// rollback itself fails the error names the mod and where its
/// backup was left. `rename` is a seam for fault-injection
/// tests: real renames within one directory almost never fail
/// on demand, which is exactly why the rollback needs tests.
fn swap_planned(
    plans: &[PlannedInstall],
    staged: &[PathBuf],
    mods_dir: &Path,
    rename: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    let mut backups: Vec<Option<PathBuf>> = vec![None; plans.len()];
    let mut swapped = 0usize;
    let mut swap_error: Option<Error> = None;
    for (i, plan) in plans.iter().enumerate() {
        let backup = mods_dir.join(format!(".install-old-{}", random_string(12)));
        if plan.dest.exists() {
            if let Err(e) = rename(&plan.dest, &backup) {
                swap_error = Some(e.into());
                break;
            }
            backups[i] = Some(backup);
        }
        match rename(&staged[i], &plan.dest) {
            Ok(()) => swapped += 1,
            Err(e) => {
                swap_error = Some(e.into());
                break;
            }
        }
    }
    if let Some(e) = swap_error {
        let mut report = format!(
            "install failed while placing {}: {e}",
            plans[swapped].folder
        );
        // Roll back swapped mods and the half-swapped one.
        for i in (0..=swapped).rev() {
            let plan = &plans[i];
            if i < swapped {
                delete_tree_quiet(&plan.dest);
            }
            if let Some(backup) = &backups[i]
                && rename(backup, &plan.dest).is_err()
            {
                use std::fmt::Write as _;
                let _ = write!(
                    report,
                    "; could not restore previous {} (backup left at {})",
                    plan.folder,
                    backup.display()
                );
            }
        }
        for fresh in staged {
            delete_tree_quiet(fresh);
        }
        return Err(Error::msg(report));
    }
    for backup in backups.into_iter().flatten() {
        delete_tree_quiet(&backup);
    }
    Ok(())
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
    match [
        ".tar.gz", ".tgz", ".tar", ".zip", ".pak", ".7z", ".rar", ".gz",
    ]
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

/// Entries an extractor skipped (symlinks, non-regular
/// files): never materialized, and for re-pack never silent
/// either — the caller reports them. Capped so a hostile
/// archive cannot flood the report (or the RAR child's
/// stderr pipe) with a warning per entry.
#[derive(Default)]
struct Skipped {
    warnings: Vec<String>,
    suppressed: usize,
}

impl Skipped {
    fn push(&mut self, warning: String) {
        if self.warnings.len() < 50 {
            self.warnings.push(warning);
        } else {
            self.suppressed += 1;
        }
    }

    fn finish(mut self) -> Vec<String> {
        if self.suppressed > 0 {
            self.warnings.push(format!(
                "\u{2026}and {} more skipped entries",
                self.suppressed
            ));
        }
        self.warnings
    }
}

fn extract(archive: &Path, staging: &Path, rar: &RarExtractor) -> Result<()> {
    extract_reporting(archive, staging, rar).map(|_| ())
}

/// [`extract`], returning the skipped-entry warnings
/// (install discards them as before; re-pack reports them).
fn extract_reporting(archive: &Path, staging: &Path, rar: &RarExtractor) -> Result<Vec<String>> {
    let (head, head_len) = read_head(&mut std::fs::File::open(archive)?)?;
    let mut guard = Guard {
        staging: staging.to_path_buf(),
        ..Guard::default()
    };
    let mut skipped = Skipped::default();
    let result = match ArchiveFormat::sniff(&head[..head_len]) {
        Some(ArchiveFormat::Zip) => extract_zip(archive, staging, &mut guard, &mut skipped),
        Some(ArchiveFormat::Gzip) => extract_gzip(archive, staging, &mut guard, &mut skipped),
        Some(ArchiveFormat::SevenZip) => extract_7z(archive, staging, &mut guard, &mut skipped),
        Some(ArchiveFormat::Rar) => match rar {
            RarExtractor::InProcess => extract_rar(archive, staging, &mut guard, &mut skipped),
            RarExtractor::Subprocess(exe) => {
                extract_rar_subprocess(exe, archive, staging).map(|warnings| {
                    for warning in warnings {
                        skipped.push(warning);
                    }
                })
            }
        },
        Some(ArchiveFormat::Tar) => {
            let file = std::fs::File::open(archive)?;
            extract_tar(file, staging, &mut guard, &mut skipped)
        }
        None => Err(Error::msg(format!(
            "Unsupported or corrupt archive (not zip/tar/gz/7z/rar): {}",
            os_string(archive.file_name())
        ))),
    };
    result?;
    // Whole-archive compression ratio: covers formats whose
    // per-entry compressed sizes are untrustworthy (7z solid
    // blocks, RAR, gzip/tar.gz). The RAR subprocess path has
    // no in-process guard count, so measure the staging tree.
    let expanded = if guard.bytes > 0 {
        guard.bytes
    } else {
        let mut files = Vec::new();
        crate::pak::collect_files(staging, &mut files);
        files
            .iter()
            .filter_map(|f| std::fs::metadata(f).ok())
            .map(|m| m.len())
            .sum()
    };
    let compressed = std::fs::metadata(archive).map_or(0, |m| m.len());
    if ratio_exceeded(expanded, compressed) {
        return Err(Error::LimitExceeded {
            detail: "Archive expands at a zip-bomb compression ratio".to_owned(),
        });
    }
    Ok(skipped.finish())
}

fn extract_zip(
    archive: &Path,
    staging: &Path,
    guard: &mut Guard,
    skipped: &mut Skipped,
) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::msg(format!("Cannot read zip archive: {e}")))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        // Symlink entries are skipped, never materialized as links
        // (write_reader would have made a regular file of the
        // target path text; skipping is the honest behavior).
        if entry.is_symlink() || entry.unix_mode().is_some_and(mode_is_nonregular) {
            let name = entry
                .name()
                .unwrap_or(std::borrow::Cow::Borrowed("<unreadable name>"));
            skipped.push(format!("skipped symlink/non-regular entry {name:?}"));
            continue;
        }
        guard.check_declared(entry.size())?;
        Guard::check_ratio(entry.size(), entry.compressed_size())?;
        let name = entry.name()?.to_string();
        if let Some(target) = guard.entry(&name, staging)? {
            guard.write_reader(&target, &mut entry)?;
        }
    }
    Ok(())
}

fn extract_tar<R: Read>(
    reader: R,
    staging: &Path,
    guard: &mut Guard,
    skipped: &mut Skipped,
) -> Result<()> {
    let mut tar = tar::Archive::new(reader);
    let entries = tar
        .entries()
        .map_err(|e| Error::msg(format!("Cannot read tar archive: {e}")))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| Error::msg(format!("truncated tar entry: {e}")))?;
        let kind = entry.header().entry_type();
        let name = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        if kind != tar::EntryType::Regular && kind != tar::EntryType::Continuous {
            // Dirs are structural; links/devices are content
            // the caller must hear about (re-pack report).
            if kind != tar::EntryType::Directory {
                skipped.push(format!("skipped non-regular tar entry {name:?}"));
            }
            continue;
        }
        guard.check_declared(entry.header().size().unwrap_or(0))?;
        if let Some(target) = guard.entry(&name, staging)? {
            guard.write_reader(&target, &mut entry)?;
        }
    }
    Ok(())
}

fn extract_gzip(
    archive: &Path,
    staging: &Path,
    guard: &mut Guard,
    skipped: &mut Skipped,
) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut decoder = flate2::read::GzDecoder::new(file);
    let (head, n) = read_head(&mut decoder)?;
    let is_tar = n > 262 && &head[257..262] == b"ustar";
    let chained = std::io::Cursor::new(head).take(n as u64).chain(decoder);
    if is_tar {
        extract_tar(chained, staging, guard, skipped)
    } else {
        // Single file named like the archive minus .gz. Expanded
        // size is unknown up front; the compressed size is a floor
        // for the free-space precheck (caps still bound the write).
        guard.check_space(std::fs::metadata(archive).map_or(0, |m| m.len()))?;
        let name = archive_stem(archive);
        if let Some(target) = guard.entry(&name, staging)? {
            let mut reader = chained;
            guard.write_reader(&target, &mut reader)?;
        }
        Ok(())
    }
}

fn extract_7z(
    archive: &Path,
    staging: &Path,
    guard: &mut Guard,
    skipped: &mut Skipped,
) -> Result<()> {
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty())
        .map_err(|e| Error::msg(format!("Cannot read 7z archive: {e}")))?;
    let mut failure: Option<Error> = None;
    let result = reader.for_each_entries(|entry, data| {
        if entry.is_directory {
            return Ok(true);
        }
        // Symlink entries are skipped, never materialized as links.
        if sevenz_is_symlink(entry.windows_attributes)
            || mode_is_nonregular(entry.windows_attributes >> 16)
        {
            skipped.push(format!(
                "skipped symlink/non-regular entry {:?}",
                entry.name
            ));
            return Ok(true);
        }
        if let Err(e) = guard.check_declared(entry.size) {
            failure = Some(e);
            return Ok(false);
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

/// Child-process entry point (`--extract-rar`): extract one RAR
/// archive into an existing staging dir with the same guards.
/// Returns skipped-entry warnings; the child prints them for
/// the parent to collect (see `extract_rar_subprocess`).
pub fn extract_rar_to_staging(archive: &Path, staging: &Path) -> Result<Vec<String>> {
    let mut guard = Guard {
        staging: staging.to_path_buf(),
        ..Guard::default()
    };
    let mut skipped = Skipped::default();
    extract_rar(archive, staging, &mut guard, &mut skipped)?;
    Ok(skipped.finish())
}

fn extract_rar_subprocess(exe: &Path, archive: &Path, staging: &Path) -> Result<Vec<String>> {
    let mut command = std::process::Command::new(exe);
    command
        .arg("--extract-rar")
        .arg(archive)
        .arg(staging)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|e| Error::msg(format!("Cannot start RAR extractor process: {e}")))?;
    // Generous timeout: a big mod on a slow disk is legitimate,
    // a hung native parser is not.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::msg(
                    "RAR extraction timed out after 10 minutes and was stopped",
                ));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let mut detail = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        use std::io::Read as _;
        let _ = stderr.read_to_string(&mut detail);
    }
    if status.success() {
        // The child prints one `warning: …` line per skipped
        // entry (capped in Skipped, so this cannot fill the
        // pipe and deadlock the wait above).
        return Ok(detail
            .lines()
            .filter_map(|line| line.strip_prefix("warning: "))
            .map(str::to_owned)
            .collect());
    }
    let detail = detail.trim();
    Err(Error::msg(if detail.is_empty() {
        format!("RAR extraction failed ({status})")
    } else {
        format!("RAR extraction failed: {detail}")
    }))
}

fn extract_rar(
    archive: &Path,
    staging: &Path,
    guard: &mut Guard,
    skipped: &mut Skipped,
) -> Result<()> {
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
        // Symlink entries are skipped, never materialized as links.
        if !entry.is_directory()
            && (rar_is_symlink(entry.file_attr) || mode_is_nonregular(entry.file_attr))
        {
            skipped.push(format!("skipped symlink/non-regular entry {name:?}"));
            open = header.skip().map_err(rar_err)?;
            continue;
        }
        if entry.is_directory() {
            open = header.skip().map_err(rar_err)?;
            continue;
        }
        // Pre-check the header's unpacked size BEFORE extracting:
        // the old header.read() decompressed the whole entry into
        // a Vec first, so one huge entry could OOM the app before
        // the expanded-size cap ever fired.
        guard.check_declared(entry.unpacked_size)?;
        let Some(target) = guard.entry(&name, staging)? else {
            open = header.skip().map_err(rar_err)?;
            continue;
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // extract_to streams to disk (no whole-entry Vec) but
        // cannot be bounded mid-stream — unrar exposes no chunk
        // callback, so a header understating its size can write
        // past the caps before we see it.
        // Mitigation: declared size pre-checked above, actual
        // size verified (and the file deleted) right after, and
        // the whole staging dir is deleted on error. The residual
        // risk is transient disk fill during that one entry.
        open = header.extract_to(&target).map_err(rar_err)?;
        let actual = std::fs::metadata(&target).map_or(0, |m| m.len());
        guard.record_actual(&target, actual)?;
    }
    Ok(())
}

/// What to do when re-pack's output `.pak` already exists —
/// always the case for a `.pak` input, where the output is
/// the input itself. The GUI asks in a popup; the CLI spells
/// it `--backup` / `--replace` / `--suffixed`. Never implied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepackChoice {
    /// Rename the existing output to `<name>.pak.bak`
    /// (refusing if that backup already exists), then write
    /// the new pak in its place.
    BackupExisting,
    /// Overwrite the existing output in place.
    ReplaceExisting,
    /// Leave the existing output alone; write
    /// `<stem>_repacked.pak` beside it (refusing if that
    /// already exists).
    Suffixed,
}

/// Where a re-pack would write, resolved before anything is
/// extracted: the GUI shows this and asks the
/// [`RepackChoice`] question exactly when `needs_choice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepackPlan {
    pub input: PathBuf,
    /// `<stem>.pak` beside the input — or the input itself
    /// when the input already is a `.pak`.
    pub output: PathBuf,
    /// `<stem>_repacked.pak` beside the input.
    pub suffixed_output: PathBuf,
    /// `<output>.bak`: where [`RepackChoice::BackupExisting`]
    /// renames the existing output.
    pub backup: PathBuf,
    pub input_is_pak: bool,
    /// The output already exists (or is the input): a
    /// [`RepackChoice`] is required before writing.
    pub needs_choice: bool,
}

/// Outcome of a successful re-pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepackReport {
    pub input: PathBuf,
    /// The pak actually written (the suffixed name when
    /// [`RepackChoice::Suffixed`] was chosen).
    pub output: PathBuf,
    /// Where the previous output was renamed, when
    /// [`RepackChoice::BackupExisting`] backed one up.
    pub backup: Option<PathBuf>,
    pub entries: usize,
    pub input_bytes: u64,
    pub output_bytes: u64,
    /// Skipped entries (symlinks/non-regular files) and
    /// other non-fatal losses, named individually.
    pub warnings: Vec<String>,
}

/// Resolve a re-pack of `input` without writing anything.
/// Format is sniffed by magic bytes (the same readers as
/// mod install): zip/`.pak`, 7z, rar, tar, tar.gz/gz.
/// Anything else — including a `.pak` that is not really a
/// zip — is a clear unsupported-archive error.
pub fn repack_plan(input: &Path) -> Result<RepackPlan> {
    let meta = input
        .symlink_metadata()
        .map_err(|_| Error::msg(format!("Archive not found: {}", input.display())))?;
    if meta.file_type().is_symlink() {
        // Backup/replace would act on the link, not its
        // target — surprising either way, so refuse.
        return Err(Error::msg(format!(
            "Refusing to re-pack a symlink: {}",
            input.display()
        )));
    }
    if !meta.is_file() {
        return Err(Error::msg(format!(
            "Not an archive file: {}",
            input.display()
        )));
    }
    let (head, head_len) = read_head(&mut std::fs::File::open(input)?)?;
    let format = ArchiveFormat::sniff(&head[..head_len]);
    if format.is_none() {
        return Err(Error::msg(format!(
            "Unsupported or corrupt archive (not .pak/.zip/.7z/.rar/.tar/.tar.gz): {}",
            os_string(input.file_name())
        )));
    }
    let name = os_string(input.file_name());
    let input_is_pak =
        format == Some(ArchiveFormat::Zip) && crate::util::ends_with_ignore_case(&name, ".pak");
    let stem = archive_stem(input);
    if stem.is_empty() || stem == "." || stem == ".." {
        return Err(Error::msg(format!(
            "Cannot derive an output .pak name from {name:?}"
        )));
    }
    // Beside the input; a bare relative input stays bare
    // (`x.zip` -> `x.pak`, not `./x.pak`).
    let dir = input.parent().filter(|p| !p.as_os_str().is_empty());
    let beside = |name: String| match dir {
        Some(dir) => dir.join(name),
        None => PathBuf::from(name),
    };
    let output = if input_is_pak {
        input.to_path_buf()
    } else {
        beside(format!("{stem}.pak"))
    };
    if output != input
        && output
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
    {
        return Err(Error::msg(format!(
            "Cannot write {}: a folder is in the way",
            output.display()
        )));
    }
    let mut backup = output.clone().into_os_string();
    backup.push(".bak");
    Ok(RepackPlan {
        needs_choice: input_is_pak || output.symlink_metadata().is_ok(),
        suffixed_output: beside(format!("{stem}_repacked.pak")),
        backup: PathBuf::from(backup),
        input: input.to_path_buf(),
        output,
        input_is_pak,
    })
}

/// Re-pack `input` into a `.pak` beside it with ModForge
/// compression guidelines (deflate level 9, streaming media
/// stored uncompressed, ZIP-epoch timestamps, sorted
/// entries — see `pak::write_pak_verbatim_files`). Inner
/// paths (casing included; only `\` becomes `/`) and file
/// contents are preserved exactly; directory entries,
/// symlinks and non-regular entries are not carried
/// (symlinks/non-regular are reported in
/// [`RepackReport::warnings`], never silently dropped).
/// Extraction goes through the same guarded readers as mod
/// install, so unsafe paths, duplicates/case collisions and
/// zip bombs are rejected before anything is written, and
/// the original is only touched after the new pak is fully
/// written and verified beside it.
///
/// `choice` is required when [`RepackPlan::needs_choice`];
/// given without a collision it is still honored
/// (`Suffixed` writes the suffixed name, `BackupExisting`
/// simply has nothing to back up).
pub fn repack_archive(
    input: &Path,
    choice: Option<RepackChoice>,
    rar: &RarExtractor,
) -> Result<RepackReport> {
    let plan = repack_plan(input)?;
    if plan.needs_choice && choice.is_none() {
        return Err(Error::msg(format!(
            "{} already exists; choose whether to back it up to {}, replace it, or write {} instead",
            plan.output.display(),
            plan.backup.display(),
            plan.suffixed_output.display()
        )));
    }
    // Fail fast on a doomed choice, before extracting.
    match choice {
        Some(RepackChoice::Suffixed) if plan.suffixed_output.symlink_metadata().is_ok() => {
            return Err(Error::msg(format!(
                "{} already exists; refusing to overwrite it",
                plan.suffixed_output.display()
            )));
        }
        Some(RepackChoice::BackupExisting)
            if plan.output.symlink_metadata().is_ok() && plan.backup.symlink_metadata().is_ok() =>
        {
            return Err(Error::msg(format!(
                "Backup {} already exists; refusing to overwrite it",
                plan.backup.display()
            )));
        }
        _ => {}
    }
    let input_bytes = std::fs::metadata(input).map_or(0, |m| m.len());
    let dir = plan
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    // Staging beside the input: same filesystem as the
    // output, and the input's folder must be writable for
    // the output anyway.
    let staging = dir.join(format!(".modforge-repack-{}", random_string(12)));
    std::fs::create_dir_all(&staging)?;
    let result = repack_inner(&plan, choice, rar, &staging, &dir, input_bytes);
    delete_tree_quiet(&staging);
    result
}

fn repack_inner(
    plan: &RepackPlan,
    choice: Option<RepackChoice>,
    rar: &RarExtractor,
    staging: &Path,
    dir: &Path,
    input_bytes: u64,
) -> Result<RepackReport> {
    let mut warnings = extract_reporting(&plan.input, staging, rar)?;
    let mut files = Vec::new();
    crate::pak::collect_files(staging, &mut files);
    let mut entries: Vec<(String, PathBuf)> = Vec::with_capacity(files.len());
    for file in files {
        let rel = file
            .strip_prefix(staging)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        entries.push((rel, file));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    if entries.is_empty() {
        warnings.push("archive contained no files; wrote an empty .pak".to_owned());
    }
    // Write + verify the new pak beside the output first;
    // the existing output/input is touched only in the swap.
    let temp = dir.join(format!(".modforge-repack-out-{}.pak", random_string(12)));
    if let Err(e) = crate::pak::write_pak_verbatim_files(&temp, &entries) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    let swap = repack_swap(plan, choice, &temp);
    let (output, backup) = match swap {
        Ok(done) => done,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };
    Ok(RepackReport {
        input: plan.input.clone(),
        output_bytes: std::fs::metadata(&output).map_or(0, |m| m.len()),
        output,
        backup,
        entries: entries.len(),
        input_bytes,
        warnings,
    })
}

/// Move the verified temp pak into place per `choice`,
/// re-checking existence at swap time (the plan may be
/// stale). Returns the written path and any backup made.
fn repack_swap(
    plan: &RepackPlan,
    choice: Option<RepackChoice>,
    temp: &Path,
) -> Result<(PathBuf, Option<PathBuf>)> {
    match choice {
        Some(RepackChoice::Suffixed) => {
            if plan.suffixed_output.symlink_metadata().is_ok() {
                return Err(Error::msg(format!(
                    "{} already exists; refusing to overwrite it",
                    plan.suffixed_output.display()
                )));
            }
            std::fs::rename(temp, &plan.suffixed_output)?;
            Ok((plan.suffixed_output.clone(), None))
        }
        Some(RepackChoice::BackupExisting) if plan.output.symlink_metadata().is_ok() => {
            if plan.backup.symlink_metadata().is_ok() {
                return Err(Error::msg(format!(
                    "Backup {} already exists; refusing to overwrite it",
                    plan.backup.display()
                )));
            }
            std::fs::rename(&plan.output, &plan.backup)?;
            match std::fs::rename(temp, &plan.output) {
                Ok(()) => Ok((plan.output.clone(), Some(plan.backup.clone()))),
                Err(e) => {
                    // Restore the original; the temp pak is
                    // removed by the caller.
                    let _ = std::fs::rename(&plan.backup, &plan.output);
                    Err(e.into())
                }
            }
        }
        _ => {
            if choice.is_none() && plan.output.symlink_metadata().is_ok() {
                // Appeared since the plan: never overwrite
                // a file the user was not asked about.
                return Err(Error::msg(format!(
                    "{} already exists; choose whether to back it up, replace it, or write {} instead",
                    plan.output.display(),
                    plan.suffixed_output.display()
                )));
            }
            crate::props::replace_file(temp, &plan.output)?;
            Ok((plan.output.clone(), None))
        }
    }
}

#[cfg(test)]
mod tests;
