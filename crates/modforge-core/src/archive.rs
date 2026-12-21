//! Installing mods from archives: format sniffed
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
        let normalized = name.replace('\\', "/");
        // Absolute (incl. UNC after normalization) entries are
        // rejected outright instead of silently re-rooted.
        if normalized.starts_with('/') {
            return Err(Error::UnsafePath {
                name: name.to_owned(),
            });
        }
        let trimmed = normalized.as_str();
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
                let name = mp
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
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

fn extract(archive: &Path, staging: &Path, rar: &RarExtractor) -> Result<()> {
    let (head, head_len) = read_head(&mut std::fs::File::open(archive)?)?;
    let mut guard = Guard {
        staging: staging.to_path_buf(),
        ..Guard::default()
    };
    let result = match ArchiveFormat::sniff(&head[..head_len]) {
        Some(ArchiveFormat::Zip) => extract_zip(archive, staging, &mut guard),
        Some(ArchiveFormat::Gzip) => extract_gzip(archive, staging, &mut guard),
        Some(ArchiveFormat::SevenZip) => extract_7z(archive, staging, &mut guard),
        Some(ArchiveFormat::Rar) => match rar {
            RarExtractor::InProcess => extract_rar(archive, staging, &mut guard),
            RarExtractor::Subprocess(exe) => extract_rar_subprocess(exe, archive, staging),
        },
        Some(ArchiveFormat::Tar) => {
            let file = std::fs::File::open(archive)?;
            extract_tar(file, staging, &mut guard)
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
    Ok(())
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
        // Symlink entries are skipped, never materialized as links
        // (write_reader would have made a regular file of the
        // target path text; skipping is the honest behavior).
        if entry.is_symlink() {
            continue;
        }
        if entry.unix_mode().is_some_and(mode_is_nonregular) {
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
        guard.check_declared(entry.header().size().unwrap_or(0))?;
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

fn extract_7z(archive: &Path, staging: &Path, guard: &mut Guard) -> Result<()> {
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty())
        .map_err(|e| Error::msg(format!("Cannot read 7z archive: {e}")))?;
    let mut failure: Option<Error> = None;
    let result = reader.for_each_entries(|entry, data| {
        if entry.is_directory {
            return Ok(true);
        }
        // Symlink entries are skipped, never materialized as links.
        if sevenz_is_symlink(entry.windows_attributes) {
            return Ok(true);
        }
        if mode_is_nonregular(entry.windows_attributes >> 16) {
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
pub fn extract_rar_to_staging(archive: &Path, staging: &Path) -> Result<()> {
    let mut guard = Guard {
        staging: staging.to_path_buf(),
        ..Guard::default()
    };
    extract_rar(archive, staging, &mut guard)
}

fn extract_rar_subprocess(exe: &Path, archive: &Path, staging: &Path) -> Result<()> {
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
    if status.success() {
        return Ok(());
    }
    let mut detail = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        use std::io::Read as _;
        let _ = stderr.read_to_string(&mut detail);
    }
    let detail = detail.trim();
    Err(Error::msg(if detail.is_empty() {
        format!("RAR extraction failed ({status})")
    } else {
        format!("RAR extraction failed: {detail}")
    }))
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
        // Symlink entries are skipped, never materialized as links.
        if entry.is_directory()
            || rar_is_symlink(entry.file_attr)
            || mode_is_nonregular(entry.file_attr)
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    use crate::util::temp_dir as temp;

    #[test]
    fn rar_subprocess_failure_is_clean_error() {
        let dir = temp("rar-subprocess");
        let archive = dir.join("x.rar");
        std::fs::write(&archive, b"Rar!\x1a\x07\x01\x00junk").unwrap();
        // Missing extractor binary: clean error, no panic.
        let err = extract_rar_subprocess(&dir.join("no-such-exe"), &archive, &dir)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Cannot start RAR extractor"), "{err}");
        // In-process on a truncated RAR must not panic (UnRAR
        // treats it as an empty archive).
        let _ = extract_rar_to_staging(&archive, &dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        assert_eq!(install_archive(&zip, &mods).unwrap().placed, ["cool_mod"]);
        assert!(mods.join("cool_mod/Data/x.pak").exists());
        // reinstall replaces instead of merging: stale files disappear
        let zip2 = dir.join("whatever.zip");
        make_zip(&zip2, &[("Mod.manifest", MANIFEST)]);
        assert_eq!(install_archive(&zip2, &mods).unwrap().placed, ["cool_mod"]);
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
    fn install_swap_rollback_at_every_rename() {
        // Fault injection through the rename seam: two mods,
        // both replacing existing installs. Rename sequence:
        // dest_a->backup, staged_a->dest_a, dest_b->backup,
        // staged_b->dest_b, then rollback renames. Failing any
        // swap rename must restore both previous installs and
        // leave no staged/backup dirs behind.
        for fail_at in 1..=4usize {
            let dir = temp(&format!("archive-swap-fail-{fail_at}"));
            let mods = dir.join("Mods");
            let mut plans = Vec::new();
            let mut staged = Vec::new();
            for name in ["mod_a", "mod_b"] {
                std::fs::create_dir_all(mods.join(name)).unwrap();
                std::fs::write(mods.join(name).join("version.txt"), "old").unwrap();
                let fresh = mods.join(format!(".install-new-{name}"));
                std::fs::create_dir_all(&fresh).unwrap();
                std::fs::write(fresh.join("version.txt"), "new").unwrap();
                plans.push(PlannedInstall {
                    root: fresh.clone(),
                    folder: name.to_owned(),
                    dest: mods.join(name),
                    manifest_path: None,
                });
                staged.push(fresh);
            }
            let mut calls = 0usize;
            let err = swap_planned(&plans, &staged, &mods, &mut |from, to| {
                calls += 1;
                if calls == fail_at {
                    return Err(std::io::Error::other("injected rename failure"));
                }
                std::fs::rename(from, to)
            })
            .unwrap_err()
            .to_string();
            assert!(err.contains("install failed while placing"), "{err}");
            for name in ["mod_a", "mod_b"] {
                assert_eq!(
                    std::fs::read_to_string(mods.join(name).join("version.txt")).unwrap(),
                    "old",
                    "fail_at={fail_at}: {name} previous install restored"
                );
            }
            let leftovers: Vec<String> = std::fs::read_dir(&mods)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                .filter(|n| n.starts_with(".install"))
                .collect();
            assert!(leftovers.is_empty(), "fail_at={fail_at}: {leftovers:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn install_swap_rollback_failure_names_backup() {
        // The swap fails AND the rollback rename fails: the
        // error must name where the previous install's backup
        // was left, and that backup must actually be there.
        let dir = temp("archive-swap-rollback-fail");
        let mods = dir.join("Mods");
        std::fs::create_dir_all(mods.join("mod_a")).unwrap();
        std::fs::write(mods.join("mod_a/version.txt"), "old").unwrap();
        let fresh = mods.join(".install-new-a");
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(fresh.join("version.txt"), "new").unwrap();
        let plans = vec![PlannedInstall {
            root: fresh.clone(),
            folder: "mod_a".to_owned(),
            dest: mods.join("mod_a"),
            manifest_path: None,
        }];
        let mut calls = 0usize;
        let err = swap_planned(&plans, &[fresh], &mods, &mut |from, to| {
            calls += 1;
            // 1: dest->backup ok, 2: staged->dest fails,
            // 3: rollback backup->dest fails too.
            if calls >= 2 {
                return Err(std::io::Error::other("injected rename failure"));
            }
            std::fs::rename(from, to)
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("could not restore previous mod_a"), "{err}");
        assert!(err.contains("backup left at"), "{err}");
        let backups: Vec<_> = std::fs::read_dir(&mods)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".install-old-"))
            })
            .collect();
        assert_eq!(backups.len(), 1, "{backups:?}");
        assert_eq!(
            std::fs::read_to_string(backups[0].join("version.txt")).unwrap(),
            "old",
            "backup holds the previous install"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_same_modid_roots_refused_before_placing() {
        let dir = temp("archive-same-modid");
        let mods = dir.join("Mods");
        // A previous install that must survive the refusal.
        std::fs::create_dir_all(mods.join("cool_mod")).unwrap();
        std::fs::write(mods.join("cool_mod/keep.txt"), "old").unwrap();
        let zip = dir.join("two.zip");
        make_zip(
            &zip,
            &[
                ("one/mod.manifest", MANIFEST),
                ("one/Data/a.txt", "a"),
                ("two/mod.manifest", MANIFEST),
                ("two/Data/b.txt", "b"),
            ],
        );
        let err = install_archive(&zip, &mods).unwrap_err().to_string();
        assert!(err.contains("same destination"), "{err}");
        assert_eq!(
            std::fs::read_to_string(mods.join("cool_mod/keep.txt")).unwrap(),
            "old",
            "neither root placed over the previous install"
        );
        assert!(!mods.join("cool_mod/Data").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_multi_mod_places_and_enables_all() {
        let dir = temp("archive-multi");
        let mods = dir.join("Mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("mod_order.txt"), "existing_mod\n").unwrap();
        let other = "<kcd_mod><info><modid>other_mod</modid></info></kcd_mod>";
        let zip = dir.join("multi.zip");
        make_zip(
            &zip,
            &[
                ("cool/mod.manifest", MANIFEST),
                ("other/mod.manifest", other),
            ],
        );
        let outcome = install_archive(&zip, &mods).unwrap();
        assert_eq!(outcome.placed, ["cool_mod", "other_mod"]);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let order = std::fs::read_to_string(mods.join("mod_order.txt")).unwrap();
        assert_eq!(order, "existing_mod\ncool_mod\nother_mod\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_enable_failure_is_warning_not_silent() {
        let dir = temp("archive-enable-fail");
        let mods = dir.join("Mods");
        // mod_order.txt as a directory: enable must fail.
        std::fs::create_dir_all(mods.join("mod_order.txt")).unwrap();
        let zip = dir.join("cool.zip");
        make_zip(&zip, &[("cool_mod/mod.manifest", MANIFEST)]);
        let outcome = install_archive(&zip, &mods).unwrap();
        assert_eq!(outcome.placed, ["cool_mod"]);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(
            outcome.warnings[0].contains("installed but not enabled"),
            "{}",
            outcome.warnings[0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn install_symlink_dest_blocks_whole_archive() {
        let dir = temp("archive-symlink-dest");
        let mods = dir.join("Mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), mods.join("other_mod")).unwrap();
        let other = "<kcd_mod><info><modid>other_mod</modid></info></kcd_mod>";
        let zip = dir.join("multi.zip");
        make_zip(
            &zip,
            &[
                ("cool/mod.manifest", MANIFEST),
                ("other/mod.manifest", other),
            ],
        );
        let err = install_archive(&zip, &mods).unwrap_err().to_string();
        assert!(err.contains("symlink"), "{err}");
        assert!(
            !mods.join("cool_mod").exists(),
            "first root must not be placed when a later dest is invalid"
        );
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
        assert_eq!(install_archive(&path, &mods).unwrap().placed, ["cool_mod"]);
        assert_eq!(archive_stem(Path::new("a.tar.gz")), "a");
        assert_eq!(archive_stem(Path::new("a.TGZ")), "a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adversarial_zip_entries_rejected() {
        let dir = temp("archive-adv");
        let mods = dir.join("Mods");
        for (label, entries) in [
            ("backslash slip", vec![("..\\evil/mod.manifest", MANIFEST)]),
            ("absolute", vec![("/abs/mod.manifest", MANIFEST)]),
            ("drive", vec![("C:\\evil/mod.manifest", MANIFEST)]),
            ("drive relative", vec![("C:evil/mod.manifest", MANIFEST)]),
            (
                "case collision",
                vec![
                    ("cool_mod/mod.manifest", MANIFEST),
                    ("cool_mod/Data/A.txt", "a"),
                    ("cool_mod/Data/a.txt", "b"),
                ],
            ),
            (
                "file dir collision",
                vec![
                    ("cool_mod/mod.manifest", MANIFEST),
                    ("cool_mod/Data", "file"),
                    ("cool_mod/data/x.txt", "x"),
                ],
            ),
        ] {
            let zip = dir.join(format!("{label}.zip"));
            make_zip(&zip, &entries);
            let err = install_archive(&zip, &mods).expect_err(label).to_string();
            assert!(
                err.contains("unsafe") || err.contains("colliding") || err.contains("mod.manifest"),
                "{label}: {err}"
            );
            assert!(!dir.join("evil").exists(), "{label} escaped");
            assert!(!mods.join("cool_mod").exists(), "{label} installed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_symlink_entry_skipped_not_linked() {
        let dir = temp("archive-symlink");
        let mods = dir.join("Mods");
        let zip_path = dir.join("link.zip");
        let _zip_file = {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("cool_mod/mod.manifest", opts).unwrap();
            zip.write_all(MANIFEST.as_bytes()).unwrap();
            zip.add_symlink("cool_mod/Data/evil", "/etc/passwd", opts)
                .unwrap();
            zip.finish().unwrap()
        };
        assert_eq!(
            install_archive(&zip_path, &mods).unwrap().placed,
            ["cool_mod"]
        );
        // Platform-independent: `add_symlink` only sets the unix
        // mode bits in the zip header (no OS link is created), and
        // the assertion is absence — neither a link nor a regular
        // file with the target path as content, on any OS.
        let link = mods.join("cool_mod/Data/evil");
        assert!(
            link.symlink_metadata().is_err(),
            "symlink entry must not be materialized at all"
        );
        assert!(!link.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tar_link_entries_skipped_and_slip_rejected() {
        let dir = temp("archive-tar-adv");
        let mods = dir.join("Mods");
        let make_tar = |path: &Path, entries: &[(&str, tar::EntryType, &str)]| {
            let file = std::fs::File::create(path).unwrap();
            let mut tar = tar::Builder::new(file);
            for (name, kind, data) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(*kind);
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                if *kind == tar::EntryType::Symlink || *kind == tar::EntryType::Link {
                    header.set_link_name("/etc/passwd").unwrap();
                    header.set_size(0);
                    tar.append_data(&mut header, name, std::io::empty())
                        .unwrap();
                } else if name.contains("..") {
                    // Builder::append_data refuses `..` paths; write
                    // the raw header name like a hostile archive would.
                    header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
                    header.set_cksum();
                    tar.append(&header, data.as_bytes()).unwrap();
                } else {
                    tar.append_data(&mut header, name, data.as_bytes()).unwrap();
                }
            }
            tar.finish().unwrap();
        };
        let links = dir.join("links.tar");
        make_tar(
            &links,
            &[
                ("cool_mod/mod.manifest", tar::EntryType::Regular, MANIFEST),
                ("cool_mod/Data/sym", tar::EntryType::Symlink, ""),
                ("cool_mod/Data/hard", tar::EntryType::Link, ""),
            ],
        );
        assert_eq!(install_archive(&links, &mods).unwrap().placed, ["cool_mod"]);
        mods.join("cool_mod/Data/sym")
            .symlink_metadata()
            .unwrap_err();
        mods.join("cool_mod/Data/hard")
            .symlink_metadata()
            .unwrap_err();
        // Exact duplicate entries (zip reader dedupes names, tar
        // does not): second claim must be rejected, not overwrite.
        let dup = dir.join("dup.tar");
        make_tar(
            &dup,
            &[
                ("cool_mod/mod.manifest", tar::EntryType::Regular, MANIFEST),
                ("cool_mod/Data/A.txt", tar::EntryType::Regular, "a"),
                ("cool_mod/Data/a.txt", tar::EntryType::Regular, "b"),
            ],
        );
        let err = install_archive(&dup, &mods).unwrap_err().to_string();
        assert!(err.contains("colliding"), "{err}");
        let slip = dir.join("slip.tar");
        make_tar(
            &slip,
            &[("../evil/mod.manifest", tar::EntryType::Regular, MANIFEST)],
        );
        install_archive(&slip, &mods).unwrap_err();
        assert!(!dir.join("evil").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guard_declared_size_precheck() {
        let mut guard = Guard::default();
        guard.check_declared(MAX_ENTRY_EXPANDED).unwrap();
        // Per-entry cap fires even with the whole budget free.
        assert!(guard.check_declared(MAX_ENTRY_EXPANDED + 1).is_err());
        guard.bytes = MAX_EXPANDED - 10;
        guard.check_declared(10).unwrap();
        assert!(guard.check_declared(11).is_err());
        assert!(guard.check_declared(u64::MAX).is_err());
    }

    #[test]
    fn guard_record_actual_deletes_on_overflow() {
        let dir = temp("archive-record-actual");
        let target = dir.join("big.pak");
        std::fs::write(&target, "small on disk, lying header").unwrap();
        let mut guard = Guard::default();
        guard.record_actual(&target, 5).unwrap();
        assert!(target.exists());
        // Actual size past the per-entry cap: file deleted.
        let err = guard
            .record_actual(&target, MAX_ENTRY_EXPANDED + 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains("entry"), "{err}");
        assert!(!target.exists());
        // Total budget overflow also deletes.
        std::fs::write(&target, "x").unwrap();
        guard.bytes = MAX_EXPANDED;
        assert!(guard.record_actual(&target, 1).is_err());
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guard_write_reader_aborts_and_removes_partial() {
        let dir = temp("archive-write-reader");
        let target = dir.join("out.bin");
        let mut guard = Guard {
            bytes: MAX_EXPANDED - 4,
            ..Guard::default()
        };
        let data = vec![7u8; 1024];
        let err = guard
            .write_reader(&target, &mut data.as_slice())
            .unwrap_err()
            .to_string();
        assert!(err.contains("allowed size"), "{err}");
        assert!(!target.exists(), "partial file must be removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlink_predicates() {
        // Unix modes: symlink / regular / dir / setgid regular.
        assert!(mode_is_symlink(0o120_777));
        assert!(!mode_is_symlink(0o100_644));
        assert!(!mode_is_symlink(0o040_755));
        assert!(!mode_is_symlink(0o102_644)); // setgid regular file
                                              // 7z: mode in high half, reparse bit in low half.
        assert!(sevenz_is_symlink((0o120_777 << 16) | 0x8000));
        assert!(sevenz_is_symlink(REPARSE_POINT | 0x20));
        assert!(!sevenz_is_symlink((0o100_644 << 16) | 0x8000 | 0x20));
        assert!(!sevenz_is_symlink(0x20)); // plain DOS archive bit
        assert!(!sevenz_is_symlink(0));
        // RAR: unix mode, DOS attrs, and the setgid trap — bit
        // 0x400 in a unix mode is setgid, not a reparse point.
        assert!(rar_is_symlink(0o120_777));
        assert!(rar_is_symlink(REPARSE_POINT | 0x20));
        assert!(!rar_is_symlink(0o102_644));
        assert!(!rar_is_symlink(0o100_644));
        assert!(!rar_is_symlink(0x20));
        assert!(!rar_is_symlink(0));
    }

    #[test]
    fn collision_key_normalizes_windows_aliases() {
        assert_eq!(collision_key("Data/A.txt"), "data/a.txt");
        assert_eq!(collision_key("Data/a.txt/"), "data/a.txt");
        assert_eq!(collision_key("a./b"), collision_key("a/b"));
        assert_eq!(collision_key("a /b "), collision_key("A/B"));
        assert_eq!(collision_key("x.../y.."), "x/y");
        assert_ne!(collision_key("a/b"), collision_key("a/c"));
        // A part trimming to empty still occupies a component
        // (ASCII fast path must match the general path here).
        assert_eq!(collision_key(".../b"), "/b");
        assert_eq!(collision_key("a/.../b"), "a//b");
        assert_eq!(collision_key(".../../b"), "b");
    }

    #[test]
    fn collision_key_resolves_dot_components() {
        assert_eq!(
            collision_key("mod/Data/./a.txt"),
            collision_key("mod/Data/a.txt")
        );
        assert_eq!(
            collision_key("mod/Data//a.txt"),
            collision_key("mod/Data/a.txt")
        );
        assert_eq!(
            collision_key("mod/x/../Data/a.txt"),
            collision_key("mod/Data/a.txt")
        );
    }

    #[test]
    fn collision_key_nfc_nfd() {
        // Precomposed é (NFC) vs e + combining acute (NFD): same
        // file on APFS, must collide. Same for Å and a Hangul
        // syllable vs its jamo decomposition.
        assert_eq!(
            collision_key("Data/caf\u{e9}.txt"),
            collision_key("Data/cafe\u{301}.txt")
        );
        assert_eq!(collision_key("\u{c5}.txt"), collision_key("A\u{30a}.txt"));
        assert_eq!(
            collision_key("\u{ac00}.txt"),
            collision_key("\u{1100}\u{1161}.txt")
        );
        // Case folding still applies after normalization.
        assert_eq!(
            collision_key("CAF\u{c9}.TXT"),
            collision_key("cafe\u{301}.txt")
        );
        assert_ne!(collision_key("caf\u{e9}.txt"), collision_key("cafe.txt"));
    }

    #[test]
    fn install_zip_nfc_collision_rejected() {
        let dir = temp("archive-nfc-collision");
        let mods = dir.join("Mods");
        let zip = dir.join("nfc.zip");
        make_zip(
            &zip,
            &[
                ("cool_mod/mod.manifest", MANIFEST),
                ("cool_mod/Data/caf\u{e9}.txt", "nfc"),
                ("cool_mod/Data/cafe\u{301}.txt", "nfd"),
            ],
        );
        let err = install_archive(&zip, &mods).unwrap_err().to_string();
        assert!(err.contains("colliding"), "{err}");
        assert!(!mods.join("cool_mod").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guard_rejects_windows_names() {
        let dir = temp("archive-win-names");
        for name in [
            "cool_mod/CON",
            "cool_mod/con.txt",
            "cool_mod/NUL.pak",
            "cool_mod/com1",
            "cool_mod/LPT9.txt",
            "cool_mod/aux/Data/x.txt",
            "cool_mod/Data/trailing.",
            "cool_mod/Data/trailing ",
            "cool_mod/Data./x.txt",
        ] {
            let mut guard = Guard::default();
            let err = guard.entry(name, &dir).unwrap_err().to_string();
            assert!(err.contains("unsafe"), "{name}: {err}");
        }
        // Lookalikes that are fine on Windows stay allowed.
        let mut guard = Guard::default();
        assert!(guard.entry("cool_mod/console.txt", &dir).unwrap().is_some());
        assert!(guard.entry("cool_mod/com10.txt", &dir).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn make_7z(path: &Path, entries: &[(&str, &str, Option<u32>)]) {
        let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
        writer.set_encrypt_header(false);
        for (name, data, attrs) in entries {
            let mut entry = sevenz_rust2::ArchiveEntry::new_file(name);
            if let Some(attrs) = attrs {
                entry.has_windows_attributes = true;
                entry.windows_attributes = *attrs;
            }
            writer
                .push_archive_entry(entry, Some(std::io::Cursor::new(data.as_bytes())))
                .unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn install_7z_and_symlink_skipped() {
        let dir = temp("archive-7z");
        let mods = dir.join("Mods");
        let path = dir.join("cool.7z");
        make_7z(
            &path,
            &[
                ("cool_mod/mod.manifest", MANIFEST, None),
                ("cool_mod/Data/x.pak", "pak", None),
                // Unix symlink mode in the high half of the attrs.
                (
                    "cool_mod/Data/evil",
                    "/etc/passwd",
                    Some((0o120_777 << 16) | 0x8000),
                ),
                // Windows reparse point.
                (
                    "cool_mod/Data/evil2",
                    "C:\\Windows",
                    Some(REPARSE_POINT | 0x20),
                ),
            ],
        );
        assert_eq!(install_archive(&path, &mods).unwrap().placed, ["cool_mod"]);
        assert!(mods.join("cool_mod/Data/x.pak").exists());
        mods.join("cool_mod/Data/evil")
            .symlink_metadata()
            .unwrap_err();
        mods.join("cool_mod/Data/evil2")
            .symlink_metadata()
            .unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_7z_case_collision_rejected() {
        let dir = temp("archive-7z-collision");
        let mods = dir.join("Mods");
        let path = dir.join("collision.7z");
        make_7z(
            &path,
            &[
                ("cool_mod/mod.manifest", MANIFEST, None),
                ("cool_mod/Data/A.txt", "a", None),
                ("cool_mod/Data/a.txt", "b", None),
            ],
        );
        let err = install_archive(&path, &mods).unwrap_err().to_string();
        assert!(err.contains("colliding"), "{err}");
        assert!(!mods.join("cool_mod").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ratio_guard_boundaries_and_zip_bomb_rejected() {
        assert!(!ratio_exceeded(RATIO_MIN_EXPANDED, 1), "at floor: allowed");
        assert!(ratio_exceeded(RATIO_MIN_EXPANDED + 1, 1));
        assert!(
            !ratio_exceeded(100 * 1024 * 1024, 2 * 1024 * 1024),
            "50:1 legit"
        );
        assert!(ratio_exceeded(100 * 1024 * 1024, 512 * 1024), "200:1 bomb");
        // Real zip: 70 MiB of zeros deflates to ~70 KiB.
        let dir = temp("archive-bomb");
        let mods = dir.join("Mods");
        let zip_path = dir.join("bomb.zip");
        let _zip_file = {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("cool_mod/mod.manifest", opts).unwrap();
            zip.write_all(MANIFEST.as_bytes()).unwrap();
            zip.start_file("cool_mod/Data/big.bin", opts).unwrap();
            let zeros = vec![0u8; 1024 * 1024];
            for _ in 0..70 {
                zip.write_all(&zeros).unwrap();
            }
            zip.finish().unwrap()
        };
        let err = install_archive(&zip_path, &mods).unwrap_err().to_string();
        assert!(err.contains("zip-bomb"), "{err}");
        assert!(!mods.join("cool_mod").exists(), "nothing placed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlink_dir_then_file_stays_contained() {
        // A symlink dir entry followed by a file under it: the
        // link is skipped, the file lands in a real directory.
        let dir = temp("archive-linkdir");
        let mods = dir.join("Mods");
        let zip_path = dir.join("link.zip");
        let _zip_file = {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.add_symlink("cool_mod/Data/link", "/etc", opts).unwrap();
            zip.start_file("cool_mod/mod.manifest", opts).unwrap();
            zip.write_all(MANIFEST.as_bytes()).unwrap();
            zip.start_file("cool_mod/Data/link/evil.txt", opts).unwrap();
            zip.write_all(b"contained").unwrap();
            zip.finish().unwrap()
        };
        assert_eq!(
            install_archive(&zip_path, &mods).unwrap().placed,
            ["cool_mod"]
        );
        let link = mods.join("cool_mod/Data/link");
        assert!(!link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(link.join("evil.txt")).unwrap(),
            "contained"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_reader_is_atomic_on_failure() {
        struct FailAfter(usize);
        impl Read for FailAfter {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::Error::other("boom"));
                }
                let n = self.0.min(buf.len());
                buf[..n].fill(b'x');
                self.0 -= n;
                Ok(n)
            }
        }
        let dir = temp("archive-atomic");
        let target = dir.join("sub/file.bin");
        let mut guard = Guard::default();
        guard.write_reader(&target, &mut FailAfter(10)).unwrap_err();
        assert!(!target.exists(), "no partial target");
        assert!(
            !std::fs::read_dir(dir.join("sub")).unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("modforge-part")),
            "no temp leftover"
        );
        guard
            .write_reader(&target, &mut std::io::Cursor::new(b"done".to_vec()))
            .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_install_dirs_cleaned_backups_kept() {
        let dir = temp("archive-orphans");
        for name in [
            ".install-0123456789ab",
            ".install-new-0123456789ab",
            ".install-old-0123456789ab",
            ".install-notes",
            "cool_mod",
        ] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        // Fresh dirs survive a day threshold; a zero threshold
        // (everything stale) still keeps backups and real mods.
        cleanup_stale_install_dirs(&dir, std::time::Duration::from_secs(24 * 60 * 60));
        assert!(dir.join(".install-0123456789ab").exists());
        cleanup_stale_install_dirs(&dir, std::time::Duration::ZERO);
        assert!(!dir.join(".install-0123456789ab").exists());
        assert!(!dir.join(".install-new-0123456789ab").exists());
        assert!(
            dir.join(".install-old-0123456789ab").exists(),
            "backup kept"
        );
        assert!(dir.join(".install-notes").exists(), "user folder kept");
        assert!(dir.join("cool_mod").exists());
        assert!(mode_is_nonregular(0o010_644), "FIFO");
        assert!(mode_is_nonregular(0o020_644), "char device");
        assert!(!mode_is_nonregular(0o100_644), "regular");
        assert!(!mode_is_nonregular(0o040_755), "dir");
        assert!(!mode_is_nonregular(0), "unknown stays regular");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
