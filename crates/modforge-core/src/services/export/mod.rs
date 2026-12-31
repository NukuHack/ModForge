use super::items::sorted_dir_entries;
use crate::error::{Error, Result};
use crate::language::Language;
use crate::localization::{
    has_duplicate_keys, merge_table_entries, parse_table, render_table_trivia, write_table,
};
use crate::model::{CarriedEntry, HeldLooseFile, ModData};
use crate::mods::{
    bump_version, export_backup, pak_fingerprint, starting_inventory_read,
    starting_inventory_write_table,
};
use crate::pak::{delete_recursively, is_plain_dir, read_entries, safe_join, write_pak};
use crate::paths::{
    canonical_inner_path, child_dirs_ci, existing_child_ci, is_stage_inner, is_stage_rel,
};
use crate::util::{hash_file, os_string, same_path, Fingerprint};
use crate::validate::{is_patch_table_name, patch_tbl_renamed};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Export progress callback: `(phase, done, total)`
/// at phase boundaries inside the export sequence.
/// Returning `false` cancels at that checkpoint: the
/// export stops before the next phase, paks already
/// written are recorded (never orphaned), and the error
/// names the cancellation plus the rollback backup —
/// a cancelled export is a partial export, said plainly,
/// never a silent half-state.
pub type ExportProgressSink =
    std::sync::Arc<dyn Fn(&'static str, usize, usize) -> bool + Send + Sync>;

fn export_checkpoint(
    sink: Option<&ExportProgressSink>,
    phase: &'static str,
    done: usize,
    total: usize,
) -> Result<()> {
    match sink {
        Some(sink) if !sink(phase, done, total) => Err(Error::Cancelled {
            detail: format!(
                "export cancelled during {phase} ({done}/{total} phases done);              paks already written were recorded and the pre-export              rollback backup is in the config Backups folder"
            ),
        }),
        _ => Ok(()),
    }
}

use super::icons::write_mod_icons;
use super::items::{
    dup_pak_stem, dup_stem_remap, export_stem, read_items_from_xml, remapped_stem, sanitize_stem,
    storm_rename_olds, table_output_file, trivia_preserved_inners, write_mod_items,
};

/// Pak stems that are this mod's old identity, renamed away
/// on export: the source folder name and old
/// `storm__<old>` suffixes, when they differ from the
/// current modid. A carried Data pak under one of these
/// stems is the mod's own pak from before the rename
/// (automatic_greetings folder + storm suffix, modid
/// auto_greeting), so its unrepresented entries land in
/// `<modid>.pak` with the staged entries instead of
/// surviving as a second, old-named pak. Genuinely foreign
/// stems (`data.pak`, dup paks, other mods' stems in a
/// merge, vanilla stems) are preserved exactly.
fn renamed_stems(mod_data: &ModData) -> Vec<String> {
    let mut stems: Vec<String> = Vec::new();
    let mut add = |stem: &str| {
        if !stem.is_empty()
            && !stem.eq_ignore_ascii_case(&mod_data.id)
            && !stem.eq_ignore_ascii_case("data")
            && crate::paths::canonical_pak_stem(stem).is_none()
            && !stems.iter().any(|s| s.eq_ignore_ascii_case(stem))
        {
            stems.push(stem.to_owned());
        }
    };
    // Only a real loaded-from folder counts: the fallback
    // destination folder name is the user's chosen export-as
    // name, not an old identity.
    if let Some(name) = mod_data
        .source_folder
        .as_ref()
        .and_then(|folder| folder.file_name())
        .map(|n| n.to_string_lossy().into_owned())
    {
        add(&name);
    }
    for old in storm_rename_olds(mod_data.items.iter(), &mod_data.id) {
        add(&old);
    }
    // The manifest still on disk in the source folder
    // names the pre-rename modid even when the folder
    // name never matched it (entry Lua `Scripts/Mods/
    // <old>.lua` renames onto the new id, see
    // renamed_entry_name).
    if let Some(folder) = &mod_data.source_folder {
        let manifest_id = super::manifest::load_mod_manifest(folder).id;
        add(&manifest_id);
    }
    stems
}

// ── Export ────────────────────────────────────────────────────────────────

/// Result of a successful export. A failed rollback backup does
/// not fail the export, but it is reported here so the GUI can
/// warn instead of letting the user believe a rollback copy
/// exists when it may not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub backup_warning: Option<String>,
    /// Lossy shapes (comments, CRLF, …) in existing
    /// table/localization entries this export regenerated
    /// or dropped instead of preserving. The export preview
    /// shows the same list before the user confirms.
    pub lossy_warnings: Vec<String>,
    /// Non-fatal problems the user should see (Export as:
    /// loose files sidelined because parsed content wins,
    /// destination collisions preserved under another name,
    /// case-variant folders merged, …). Never silent loss:
    /// anything not carried as-is is named here.
    pub warnings: Vec<String>,
}

/// What an export will write and prune, computed without
/// writing anything (export preview / CLI dry-run). Mirrors
/// `export_mod`'s conditions at pak granularity; a test keeps
/// the plan honest against a real export's recorded paks.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    /// Pak files that will be (re)written, sorted.
    pub writes: Vec<PathBuf>,
    /// Previously exported paks that will be pruned as stale.
    pub prunes: Vec<PathBuf>,
    /// Rollback backup destination root (`Backups/<mod-id>`).
    pub backup_dir: PathBuf,
    /// Lossy shapes in existing entries the export will
    /// regenerate or drop (see [`ExportOutcome::lossy_warnings`]).
    pub lossy_warnings: Vec<String>,
    /// Export-as warnings computed before anything is
    /// written (destination collisions, case-variant
    /// folders, loose files parsed content will override).
    pub warnings: Vec<String>,
}

// ── No-loss pak rewriting ─────────────────────────────────────────────────
//
// Export regenerates the entries the model represents (table/
// storm XML, model icons, generated localization, loose voice
// oggs). Everything else already inside a destination pak —
// DDS/split parts, audio, .mtl/.adb/.ent/.lua, unknown files —
// is carried forward verbatim instead of being lost when the
// pak is overwritten. An unreadable destination pak is an
// error, never a silent overwrite.

type PakEntries = Vec<(String, Vec<u8>)>;

/// Existing pak file for `dest`, matched case-insensitively
/// (`tables.pak` on disk is the destination of `Tables.pak`).
fn existing_pak(dest: &Path) -> Option<PathBuf> {
    let dir = dest.parent()?;
    let name = dest.file_name()?.to_string_lossy();
    let found = existing_child_ci(dir, &name);
    found.is_file().then_some(found)
}

/// Every loose `<Language>_xml/` folder under these
/// Localization roots, any casing (`english_xml` beside
/// `English_xml` both pack — picking one spelling would
/// drop the other's tables), deduped.
fn lang_xml_folders(roots: &[PathBuf], lang: Language) -> Vec<PathBuf> {
    // Alias spellings too (`chinese_simplified_xml/` is
    // the Chineses source folder): identity, not spelling.
    let mut folders: Vec<PathBuf> = Vec::new();
    for root in roots {
        if let Ok(rd) = std::fs::read_dir(root) {
            for folder in rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| {
                p.is_dir()
                    && p.file_name().is_some_and(|n| {
                        n.to_string_lossy()
                            .to_lowercase()
                            .strip_suffix("_xml")
                            .is_some_and(|stem| Language::from_any(stem) == Some(lang))
                    })
            }) {
                if !folders.iter().any(|f| same_path(f, &folder)) {
                    folders.push(folder);
                }
            }
        }
    }
    folders.sort();
    folders
}

/// Folder the mod was loaded from (export's source of
/// unrepresented pak entries and loose files), or the
/// destination folder for a mod not loaded from disk.
fn source_folder(mod_data: &ModData, game_dir: &str) -> PathBuf {
    match &mod_data.source_folder {
        Some(folder) if folder.is_dir() => folder.clone(),
        _ => mod_data.folder_in(game_dir),
    }
}

/// Top-level `.pak` files in `dir`, sorted.
fn pak_files_in(dir: &Path) -> Vec<PathBuf> {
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

/// The one Data pak of a single-Data-pak export.
pub(super) fn single_data_dest(mod_data: &ModData, game_dir: &str) -> PathBuf {
    mod_data
        .data_dir_in(game_dir)
        .join(format!("{}.pak", sanitize_stem(&mod_data.id)))
}

/// Stem of the pak loose `Data/` files pack into:
/// `data` by default, `zzz_<modid>_loose` with the opt-in
/// loose-overrides-last naming. The `zzz_` form is a
/// lexicographic inference — Data paks open in filename
/// order with the last copy of an inner path winning
/// (game log), so a `zzz_` pak should apply after the
/// mod's other paks — but that this naming wins in game
/// (within a mod, against other mods/`mod_order.txt`,
/// patch tables still applying) is unproven, which is
/// why it is off by default and existing naming is
/// unchanged without it.
#[must_use]
pub fn loose_pak_stem(mod_id: &str, loose_overrides_last: bool) -> String {
    if loose_overrides_last {
        format!("zzz_{}_loose", sanitize_stem(mod_id))
    } else {
        "data".to_owned()
    }
}

/// Every Data pak in destination + source folders,
/// alphabetical by filename (pak load order), deduped.
fn all_data_paks(mod_data: &ModData, game_dir: &str) -> Vec<PathBuf> {
    let mut paks: Vec<PathBuf> = Vec::new();
    for root in [
        mod_data.folder_in(game_dir),
        source_folder(mod_data, game_dir),
    ] {
        for dir in child_dirs_ci(&root, "Data") {
            for pak in pak_files_in(&dir) {
                if !paks.iter().any(|p| same_path(p, &pak)) {
                    paks.push(pak);
                }
            }
        }
    }
    paks.sort_by(|a, b| {
        a.file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .cmp(
                &b.file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase()),
            )
            .then_with(|| a.cmp(b))
    });
    paks
}

/// Source paks with `stem` under the source folder's
/// `Data/`/`Localization/` (case variants included): the
/// unrepresented entries export regenerates into the
/// destination pak, whether the destination is the
/// installed folder, a fresh `Mods/<id>` (import source),
/// or an Export-as folder. This is what makes export
/// actually export Lua/profile XML instead of only
/// writing paks for staged items.
fn source_paks_for(mod_data: &ModData, game_dir: &str, rel_dir: &str, stem: &str) -> Vec<PathBuf> {
    let source = source_folder(mod_data, game_dir);
    let mut paks: Vec<PathBuf> = Vec::new();
    for dir in child_dirs_ci(&source, rel_dir) {
        for pak in pak_files_in(&dir) {
            if pak
                .file_stem()
                .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(stem))
                && !paks.iter().any(|p| same_path(p, &pak))
            {
                paks.push(pak);
            }
        }
    }
    paks
}

/// Canonical entry name with a patch .tbl suffix renamed
/// onto the current modid (`perk__old.tbl` ->
/// `perk__<modid>.tbl`): the game only loads the
/// `__<modid>` shape, so carried shadows/binary patch
/// tables keeping a source suffix are inert. Content is
/// untouched; vanilla-named .tbl never renames.
fn renamed_entry_name(name: &str, mod_id: &str, old_ids: &[String]) -> String {
    let canonical = canonical_inner_path(name);
    // Entry-point Lua renames with the modid: the game
    // auto-runs only `Scripts/Mods/<modid>.lua`, so a
    // renamed mod keeping `<old>.lua` runs no Lua at all
    // (same bug class as merge without a loader). Only a
    // known old identity renames; a foreign script name
    // is the author's and stays.
    if let Some(file) = canonical
        .get("Scripts/Mods/".len()..)
        .filter(|_| {
            canonical
                .get(.."Scripts/Mods/".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("Scripts/Mods/"))
        })
        .filter(|f| !f.contains('/'))
        && let Some(stem) = file.strip_suffix(".lua").or_else(|| {
            file.get(..file.len().saturating_sub(4))
                .filter(|_| file.to_lowercase().ends_with(".lua"))
        })
        && old_ids.iter().any(|old| old.eq_ignore_ascii_case(stem))
    {
        return format!("Scripts/Mods/{mod_id}.lua");
    }
    patch_tbl_renamed(&canonical, mod_id).unwrap_or(canonical)
}

/// Entries of `paks` that export does not represent and
/// does not override, canonicalized and deduped
/// case-insensitively. Later paks win a differing entry
/// (callers pass destination first, source last: the mod
/// being exported wins over a pre-existing destination
/// copy, destination-only entries survive).
fn carried_entries_from(
    paks: &[PathBuf],
    overriding: &[String],
    represented: &dyn Fn(&str, &[u8]) -> bool,
    mod_id: &str,
    old_ids: &[String],
) -> Result<PakEntries> {
    let overriding: HashSet<String> = overriding
        .iter()
        .map(|n| canonical_inner_path(n).to_lowercase())
        .collect();
    let mut carried: PakEntries = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for pak in paks {
        let entries = read_entries(pak).map_err(|e| {
            Error::msg(format!(
                "refusing to overwrite unreadable pak {} (its entries would be lost): {e}",
                pak.display()
            ))
        })?;
        for entry in entries {
            let name = renamed_entry_name(&entry.name, mod_id, old_ids);
            let key = name.to_lowercase();
            if overriding.contains(&key) || represented(&name, &entry.data) {
                continue;
            }
            if let Some(&i) = index.get(&key) {
                carried[i].1 = entry.data;
            } else {
                index.insert(key, carried.len());
                carried.push((name, entry.data));
            }
        }
    }
    Ok(carried)
}

/// In-memory carried entries for one destination pak:
/// `top` is `Data`/`Localization`, `stem` the origin pak
/// stem they group into (`None` = every stem, single-
/// Data-pak). Origin-less Data entries (merged copies)
/// group into `data.pak`, where loose packing puts them.
fn memory_entries<'a>(
    mod_data: &'a ModData,
    top: &str,
    stem: Option<&str>,
) -> Vec<&'a CarriedEntry> {
    mod_data
        .carried
        .iter()
        .filter(|entry| entry.top() == top)
        .filter(|entry| match stem {
            None => true,
            Some(stem) => entry
                .origin_stem()
                .unwrap_or("data")
                .eq_ignore_ascii_case(stem),
        })
        .collect()
}

/// Memory entries as pak entries, minus overriding and
/// represented ones — the same filters disk carried
/// entries pass, so a held entry can never duplicate or
/// resurrect regenerated content.
fn memory_pak_entries(
    entries: &[&CarriedEntry],
    overriding: &[String],
    represented: &dyn Fn(&CarriedEntry) -> bool,
    mod_id: &str,
    old_ids: &[String],
) -> PakEntries {
    let overriding: HashSet<String> = overriding
        .iter()
        .map(|n| canonical_inner_path(n).to_lowercase())
        .collect();
    let mut out: PakEntries = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for entry in entries {
        let name = renamed_entry_name(entry.inner(), mod_id, old_ids);
        let key = name.to_lowercase();
        if overriding.contains(&key) || represented(entry) {
            continue;
        }
        if let Some(&i) = index.get(&key) {
            out[i].1 = entry.data.to_vec();
        } else {
            index.insert(key, out.len());
            out.push((name, entry.data.to_vec()));
        }
    }
    out
}

/// Merge entry lists, later lists winning a differing
/// duplicate (source loose folder vs destination staging
/// folder for localization). Identical duplicates merge.
fn merge_entries_later_wins(lists: Vec<PakEntries>) -> PakEntries {
    let mut out: PakEntries = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for entries in lists {
        for (name, data) in entries {
            let key = name.to_lowercase();
            if let Some(&i) = index.get(&key) {
                out[i] = (name, data);
            } else {
                index.insert(key, out.len());
                out.push((name, data));
            }
        }
    }
    out
}

/// Write `entries` to `dest`, generating the pak from the
/// parsed entries plus unrepresented entries carried from
/// the destination pak and the source pak(s). A
/// differently-cased existing destination pak
/// (`tables.pak`) is removed after the canonical
/// `Tables.pak` lands, so the two never load side by side.
fn write_pak_carrying(
    dest: &Path,
    entries: PakEntries,
    represented: &dyn Fn(&str, &[u8]) -> bool,
    source_paks: &[PathBuf],
    memory: &[&CarriedEntry],
    mod_id: &str,
    old_ids: &[String],
) -> Result<PathBuf> {
    let entries = dedupe_entries(entries, dest)?;
    let overriding: Vec<String> = entries.iter().map(|(n, _)| n.clone()).collect();
    let existing = existing_pak(dest);
    let mut paks: Vec<PathBuf> = Vec::new();
    if let Some(existing) = &existing {
        paks.push(existing.clone());
    }
    for pak in source_paks {
        if !paks.iter().any(|p| same_path(p, pak)) {
            paks.push(pak.clone());
        }
    }
    // Disk authoritative, memory fills what disk no
    // longer has (source folder deleted after full load).
    let disk = carried_entries_from(&paks, &overriding, represented, mod_id, old_ids)?;
    let held = memory_pak_entries(
        memory,
        &overriding,
        &|entry| represented(&canonical_inner_path(entry.inner()), &entry.data),
        mod_id,
        old_ids,
    );
    let mut combined = merge_entries_later_wins(vec![held, disk]);
    combined.extend(entries);
    // Renamed patch .tbl shadows can meet a generated or
    // staged entry of the new name: identical dedupes,
    // differing content is a loud collision, never a
    // duplicate pak entry or silent overwrite.
    let combined = dedupe_entries(combined, dest)?;
    // Case-variant spelling of the destination name
    // (`vietnamese_xml.pak` for `Vietnamese_xml.pak`): its
    // entries are carried in `combined` already. Move it
    // aside before writing — on a case-insensitive
    // filesystem writing over it would keep the old
    // spelling forever — and drop it once the canonical
    // pak lands (restored if the write fails).
    let mut moved_aside: Vec<(PathBuf, PathBuf)> = Vec::new();
    if let (Some(dest_dir), Some(dest_name)) = (dest.parent(), dest.file_name())
        && let Ok(read) = std::fs::read_dir(dest_dir)
    {
        for entry in read.flatten() {
            let name = entry.file_name();
            if name != dest_name && name.eq_ignore_ascii_case(dest_name) {
                let aside = dest_dir.join(format!("{}.casefix-tmp", name.to_string_lossy()));
                if std::fs::rename(entry.path(), &aside).is_ok() {
                    moved_aside.push((entry.path(), aside));
                }
            }
        }
    }
    if let Err(e) = write_pak(dest, &combined) {
        for (orig, aside) in &moved_aside {
            let _ = std::fs::rename(aside, orig);
        }
        return Err(e);
    }
    for (_, aside) in &moved_aside {
        let _ = std::fs::remove_file(aside);
    }
    // Differently-cased existing pak: remove the old
    // spelling, unless it is the same file on a
    // case-insensitive filesystem (tables.pak ==
    // Tables.pak on macOS/Windows), where removing it
    // would delete the pak just written.
    if let Some(existing) = existing
        && existing.exists()
        && !same_path(&existing, dest)
    {
        std::fs::remove_file(&existing)?;
    }
    // Case-variant duplicates of the destination pak in
    // the destination folder (`english_xml.pak` beside the
    // canonical `English_xml.pak` just written): their
    // entries carried above, so the variant spellings go —
    // two language paks would shadow each other in game.
    // Source-folder paks are never touched.
    if let (Some(dest_dir), Some(dest_name)) = (dest.parent(), dest.file_name()) {
        for pak in &paks {
            if pak.parent().is_some_and(|d| same_path(d, dest_dir))
                && pak.file_name().is_some_and(|n| {
                    n.eq_ignore_ascii_case(dest_name) || {
                        // Alias language pak spelling
                        // (`chinese_simplified_xml.pak` beside
                        // canonical `Chineses_xml.pak`).
                        let identity = |name: &std::ffi::OsStr| {
                            let name = name.to_string_lossy().to_lowercase();
                            name.strip_suffix(".pak")
                                .and_then(|stem| stem.strip_suffix("_xml"))
                                .and_then(Language::from_any)
                        };
                        identity(n).is_some() && identity(n) == identity(dest_name)
                    }
                })
                && !same_path(pak, dest)
            {
                let _ = std::fs::remove_file(pak);
            }
        }
    }
    Ok(dest.to_path_buf())
}

/// Loose files under `folder` as pak entries (canonical
/// inner paths), filtered by relative path.
fn folder_entries(folder: &Path, filter: impl Fn(&str) -> bool) -> Result<PakEntries> {
    let mut files = Vec::new();
    crate::pak::collect_files(folder, &mut files);
    files.sort();
    let mut entries = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(folder)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if filter(&rel) {
            entries.push((canonical_inner_path(&rel), std::fs::read(&file)?));
        }
    }
    dedupe_entries(entries, folder)
}

/// One entry per inner path (case-insensitive): identical
/// duplicates merge into one, differing duplicates are an
/// error — a pak holding both would load whichever the game
/// picks, and the other copy would be silently lost.
fn dedupe_entries(entries: PakEntries, dest: &Path) -> Result<PakEntries> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: PakEntries = Vec::with_capacity(entries.len());
    for (name, data) in entries {
        let key = name.to_lowercase();
        match seen.get(&key) {
            Some(&i) if out[i].1 == data => {}
            Some(&i) => {
                return Err(Error::msg(format!(
                    "export destination collision in {}: entry {} and {} have different content — remove or rename one",
                    dest.display(),
                    out[i].0,
                    name
                )));
            }
            None => {
                seen.insert(key, out.len());
                out.push((name, data));
            }
        }
    }
    Ok(out)
}

// ── Export destination collisions ────────────────────────────────────────
//
// Phases deliberately merge into one pak in two places: staged
// rows/icons whose origin stem is `data` merge with loose
// `Data/` files into `data.pak`, and bare `Localization/Dialog/`
// voiceovers merge with `Localization/English/Dialog/` into
// `English.pak` (likewise case/display-name variants of one
// language folder). Everything else that lands on a destination
// another phase already claimed — or on an inner path another
// source claimed with different content — is an error before
// any pak is written, never a silent overwrite.

/// `(inner path, source label, content identity)` for one
/// destination pak, checked for differing duplicates.
type EntryClaims = Vec<(String, String, Fingerprint)>;

fn check_entry_claims(dest: &Path, claims: EntryClaims) -> Result<()> {
    let mut seen: HashMap<String, (String, String, Fingerprint)> = HashMap::new();
    for (name, source, identity) in claims {
        let key = name.to_lowercase();
        match seen.get(&key) {
            Some((first_name, first_source, first_identity)) if *first_identity != identity => {
                return Err(Error::msg(format!(
                    "export destination collision in {}: {first_source} entry {first_name} and {source} entry {name} have different content — remove or rename one; export aborted before packing",
                    dest.display()
                )));
            }
            Some(_) => {}
            None => {
                seen.insert(key, (name, source, identity));
            }
        }
    }
    Ok(())
}

/// Files under `folder` as entry claims, filtered by relative
/// path; `prefix` is prepended to the canonical inner path.
fn folder_claims(
    folder: &Path,
    prefix: &str,
    source: &str,
    filter: impl Fn(&str) -> bool,
) -> Result<EntryClaims> {
    let mut files = Vec::new();
    crate::pak::collect_files(folder, &mut files);
    files.sort();
    let mut claims = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(folder)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if filter(&rel) {
            claims.push((
                canonical_inner_path(&format!("{prefix}{rel}")),
                source.to_owned(),
                hash_file(&file)?,
            ));
        }
    }
    Ok(claims)
}

/// Staged stems that sanitize/case-fold to one destination pak
/// (`Tables` rows plus a mod id of `tables` consolidating into
/// `tables.pak`) merge into one staging folder on
/// case-insensitive filesystems and two same-named paks on
/// Linux. Checked from the shared discovery
/// ([`export_sources`]) before staging is touched.
fn check_staged_stem_collisions(stems: &[String]) -> Result<()> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    for stem in stems {
        let folded = sanitize_stem(stem).to_lowercase();
        match seen.get(&folded) {
            Some(first) if *first != stem.as_str() => {
                return Err(Error::msg(format!(
                    "export destination collision: staged paks {first}.pak and {stem}.pak are the same destination on case-insensitive filesystems — rename the mod id or move the rows; export aborted before packing"
                )));
            }
            Some(_) => {}
            None => {
                seen.insert(folded, stem);
            }
        }
    }
    Ok(())
}

/// Cross-phase destination/entry collision check, run after
/// staging + localization generation and before any pak is
/// written, so an abort leaves every existing pak and loose
/// source untouched.
fn check_export_collisions(
    mod_data: &ModData,
    game_dir: &str,
    sources: &ExportSources,
) -> Result<()> {
    let data = mod_data.data_dir_in(game_dir);
    let local = mod_data.local_dir_in(game_dir);
    // Destination pak (lowercased relative path) -> claiming phase.
    let mut dests: HashMap<String, &'static str> = HashMap::new();
    let mut claim_dest = |rel: String, phase: &'static str| -> Result<()> {
        match dests.get(&rel) {
            Some(first) if *first != phase => Err(Error::msg(format!(
                "export destination collision: {first} and {phase} both write {rel} — export aborted before packing"
            ))),
            Some(_) => Ok(()),
            None => {
                dests.insert(rel, phase);
                Ok(())
            }
        }
    };

    // Staged paks, with the staged `data` stem's entries kept
    // for the deliberate loose merge check below. Single-
    // Data-pak: every stem's claims check together against
    // the one destination (with the loose claims below).
    let stage_root = mod_data.staging_in(game_dir);
    let mut staged_data: EntryClaims = Vec::new();
    for stage_dir in sorted_dir_entries(&stage_root)
        .into_iter()
        .filter(|p| is_plain_dir(p))
    {
        let stem = os_string(stage_dir.file_name());
        let dest = data.join(format!("{stem}.pak"));
        let claims = folder_claims(&stage_dir, "", "staged", |_| true)?;
        if sources.single_data_pak {
            staged_data.extend(claims);
        } else {
            check_entry_claims(&dest, claims.clone())?;
            if stem.eq_ignore_ascii_case("data") {
                staged_data = claims;
            } else {
                claim_dest(
                    format!("data/{}.pak", stem.to_lowercase()),
                    "staged rows/icons",
                )?;
            }
        }
    }

    // Loose Data/ files merge deliberately with staged `data`
    // entries; same inner path with different content errors.
    // File list from the shared discovery (no second walk).
    {
        let mut loose = Vec::new();
        if let LooseData::Pack { files, .. } = &sources.loose {
            for loose_file in files {
                let rel = loose_file.rel();
                if loose_file.included(&rel) {
                    loose.push((
                        renamed_entry_name(&rel, &mod_data.id, &sources.renamed_stems),
                        "loose Data file".to_owned(),
                        loose_file.fingerprint()?,
                    ));
                }
            }
        }
        if !loose.is_empty() || !staged_data.is_empty() {
            if sources.single_data_pak {
                claim_dest(
                    format!("data/{}.pak", sanitize_stem(&mod_data.id).to_lowercase()),
                    "single Data pak",
                )?;
                let mut claims = staged_data;
                claims.extend(loose);
                check_entry_claims(&single_data_dest(mod_data, game_dir), claims)?;
            } else {
                let stem = loose_pak_stem(&mod_data.id, sources.loose_overrides_last);
                claim_dest(
                    format!("data/{}.pak", stem.to_lowercase()),
                    "loose Data files",
                )?;
                let mut claims = staged_data;
                claims.extend(loose);
                check_entry_claims(&data.join(format!("{stem}.pak")), claims)?;
            }
        }
    }

    // Localization text paks (preserved ones are not rewritten
    // but still claim their destination).
    for loc in &sources.localization {
        let lang = loc.lang;
        claim_dest(
            format!("localization/{}_xml.pak", lang.pak_stem().to_lowercase()),
            "localization text",
        )?;
        if loc.preserved.is_some() {
            continue;
        }
        for folder in lang_xml_folders(std::slice::from_ref(&local), lang) {
            check_entry_claims(
                &loc.dest,
                folder_claims(&folder, "", "localization folder", |_| true)?,
            )?;
        }
    }

    // Voiceovers: every source folder for one language merges
    // deliberately into `<Language>.pak`; same Dialog entry
    // with different content errors.
    for voice in &sources.voiceovers {
        let mut claims = Vec::new();
        for (inner, bytes) in &voice.held {
            claims.push((
                canonical_inner_path(&format!("Dialog/{inner}")),
                "voiceover folder".to_owned(),
                Fingerprint::of_bytes(bytes),
            ));
        }
        for dialog in &voice.dialogs {
            claims.extend(folder_claims(
                dialog,
                "Dialog/",
                "voiceover folder",
                |rel| crate::util::ends_with_ignore_case(rel, ".ogg"),
            )?);
        }
        claim_dest(
            format!("localization/{}.pak", voice.lang.pak_stem().to_lowercase()),
            "voiceovers",
        )?;
        check_entry_claims(&voice.dest, claims)?;
    }

    // Carried paks claim their destination like every
    // other phase (discovery already excluded claimed
    // stems; this keeps the check honest if that changes).
    for carried in &sources.carried {
        let rel_dir = match carried.kind {
            CarriedKind::Data => "data",
            CarriedKind::Localization => "localization",
        };
        // Single-Data-pak carried entries merge into the
        // one destination the staged/loose phases claimed.
        let phase = if sources.single_data_pak && carried.kind == CarriedKind::Data {
            "single Data pak"
        } else {
            "carried pak entries"
        };
        claim_dest(
            format!("{rel_dir}/{}.pak", carried.stem.to_lowercase()),
            phase,
        )?;
    }
    Ok(())
}

/// Inner paths (lowercased, canonical) the model loaded from
/// the pak exporting to `stem`: those entries are regenerated
/// from the model, everything else in that pak is carried.
fn represented_origins(mod_data: &ModData, stem: &str) -> HashSet<String> {
    let remap = dup_stem_remap(
        mod_data
            .items
            .iter()
            .map(|i| export_stem(&i.path, &mod_data.id))
            .chain(
                mod_data
                    .icons()
                    .iter()
                    .map(|i| export_stem(&i.path, &mod_data.id)),
            ),
        &mod_data.id,
        0,
    );
    let mut origins = HashSet::new();
    for path in mod_data
        .items
        .iter()
        .map(|i| &i.path)
        .chain(mod_data.icons().iter().map(|i| &i.path))
    {
        if remapped_stem(export_stem(path, &mod_data.id), &remap).eq_ignore_ascii_case(stem) {
            origins.insert(canonical_inner_path(path.inner()).to_lowercase());
        }
    }
    origins
}

/// Every model origin inner path, any stem (single-Data-pak
/// export regenerates into one pak whatever the origin stem).
fn represented_origins_all(mod_data: &ModData) -> HashSet<String> {
    mod_data
        .items
        .iter()
        .map(|i| &i.path)
        .chain(mod_data.icons().iter().map(|i| &i.path))
        .map(|path| canonical_inner_path(path.inner()).to_lowercase())
        .collect()
}

/// Whether a `Data/*.pak` entry is represented by the model
/// (and so regenerated, with deletions honored) rather than
/// carried verbatim: a model origin, table/storm XML, or any
/// other XML that loads as items. XML in paks item loading
/// ignores (animations/sounds/shaders) is never represented.
fn represented_data_entry(name: &str, data: &[u8], origins: &HashSet<String>, stem: &str) -> bool {
    if origins.contains(&name.to_lowercase()) {
        return true;
    }
    if !crate::util::ends_with_ignore_case(name, ".xml") {
        return false;
    }
    // `data.pak` is the loose-packed pak: a table XML in it
    // was packed from a loose file, not generated from the
    // model (staged rows consolidate into `<modid>.pak` or
    // vanilla stems), so it carries like any loose content.
    if stem.eq_ignore_ascii_case("data") {
        return false;
    }
    let lower = name.to_lowercase();
    if lower.starts_with("libs/tables/") || lower.starts_with("libs/storm/") {
        return true;
    }
    if ["animations", "sounds", "shaders"]
        .iter()
        .any(|ignored| stem.eq_ignore_ascii_case(ignored))
    {
        return false;
    }
    let mut items = Vec::new();
    read_items_from_xml(data, &format!("{stem}.pak:{name}"), &mut items);
    !items.is_empty()
}

/// Generated localization entry names for this mod (the
/// `text__<mod>.xml` export writes, plus the
/// `<language>_xml__<mod>.xml` twin older exports wrote);
/// other entries in a localization pak are the user's and
/// carry forward unless the model represents their keys.
fn generated_loc_name(mod_data: &ModData, name: &str) -> bool {
    let file = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_lowercase();
    let id = mod_data.id.to_lowercase();
    file == format!("text__{id}.xml") || file.ends_with(&format!("_xml__{id}.xml"))
}

/// A localization pak entry the model already represents:
/// a generated name, or any table whose keys are all in
/// the model (a hand-named `text_fastforward.xml`, the
/// `<language>_xml__<mod>.xml` twin). Regenerating writes
/// the keys once as `text__<mod>.xml`; carrying these too
/// duplicated every key in the exported pak. Entries with
/// keys outside the model (or no table keys) are the
/// user's and carry forward.
fn represented_loc_entry(
    mod_data: &ModData,
    lang: Option<Language>,
    name: &str,
    data: &[u8],
) -> bool {
    if generated_loc_name(mod_data, name) {
        return true;
    }
    let table = parse_table(data);
    if table.is_empty() {
        return false;
    }
    let known = |key: &str| match lang {
        Some(lang) => mod_data
            .localizations
            .get(&lang)
            .is_some_and(|entries| entries.contains_key(key)),
        None => mod_data
            .localizations
            .values()
            .any(|entries| entries.contains_key(key)),
    };
    table.keys().all(|key| known(key))
}

/// Lossy shapes in the existing destination-pak entries an
/// export regenerates from the model (table/STORM/item XML,
/// generated localization tables): comments, CRLF, CDATA and
/// friends in a hand-written or foreign mod's entries would
/// otherwise vanish silently on the first export. Entries
/// carried verbatim, preserved localization paks, and
/// ModForge's own canonical output produce no warnings, so
/// this fires once per foreign entry, not on every export.
/// Sorted and deduped for deterministic preview/outcome text.
fn regeneration_lossy_warnings(
    mod_data: &ModData,
    game_dir: &str,
    sources: &ExportSources,
) -> Vec<String> {
    let mut warnings = Vec::new();
    // Entries export patches into their source document
    // (stage 4 single-file table/STORM) drop nothing:
    // warning about them would be a false claim.
    let preserved = trivia_preserved_inners(mod_data, game_dir);
    let mut scan = |pak: &Path, represented: &dyn Fn(&str, &[u8]) -> bool| {
        let Some(existing) = existing_pak(pak) else {
            return;
        };
        let Ok(entries) = read_entries(&existing) else {
            return; // unreadable pak: export itself refuses it
        };
        let pak_name = existing
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        for entry in &entries {
            let name = canonical_inner_path(&entry.name);
            if !crate::util::ends_with_ignore_case(&name, ".xml")
                || preserved.contains(&name.to_lowercase())
                || !represented(&name, &entry.data)
            {
                continue;
            }
            let shapes = crate::xml::lossy_warnings(&entry.data);
            if !shapes.is_empty() {
                warnings.push(format!(
                    "{pak_name}:{name} regenerated by export will drop/move: {}",
                    shapes.join("; ")
                ));
            }
        }
    };
    let data = mod_data.data_dir_in(game_dir);
    if sources.single_data_pak {
        let origins = represented_origins_all(mod_data);
        scan(&single_data_dest(mod_data, game_dir), &|name, bytes| {
            represented_data_entry(name, bytes, &origins, &mod_data.id)
        });
    } else {
        for stem in &sources.staged_stems {
            let origins = represented_origins(mod_data, stem);
            scan(
                &data.join(format!("{}.pak", sanitize_stem(stem))),
                &|name, bytes| represented_data_entry(name, bytes, &origins, stem),
            );
        }
    }
    for loc in sources
        .localization
        .iter()
        .filter(|l| l.preserved.is_none())
    {
        // Single-source backing that renders the current
        // entries patches edited rows into the source
        // table: nothing is dropped, so no warning. A
        // backing that refuses the edited entries falls
        // back canonical and warns as before.
        let patched = mod_data
            .localization_trivia
            .get(&loc.lang)
            .zip(mod_data.localizations.get(&loc.lang))
            .is_some_and(|(trivia, entries)| render_table_trivia(trivia, entries).is_some());
        if !patched {
            scan(&loc.dest, &|name, bytes| {
                represented_loc_entry(mod_data, Some(loc.lang), name, bytes)
            });
        }
    }
    warnings.sort();
    warnings.dedup();
    warnings
}

// ── Shared export discovery ───────────────────────────────────────────────
//
// One discovery pass both the dry-run plan and the real export
// consume: staged stems (incl. duplicate-row `_dup<N>` paks the
// plan used to miss), localization (incl. preserved paks),
// voiceover folders grouped per language, loose Data files and
// the starting-inventory sidecar. Before this, `export_plan`
// re-derived each condition by hand and could lie about what
// export would write (duplicate rows, differently-cased
// localization paks); a plan-match fixture now covers
// items+icons+localization+voice+loose+starting inventory.

/// One localization text pak export will write or preserve.
pub(super) struct LocSource {
    pub lang: Language,
    /// Destination as export records it: the preserved pak's
    /// own path, else the canonical `<Language>_xml.pak`
    /// (a differently-cased existing pak is replaced by it).
    pub dest: PathBuf,
    /// Existing pak whose content already matches the model:
    /// preserved byte-for-byte, not regenerated.
    pub preserved: Option<PathBuf>,
    /// Held loose `<Language>_xml/` entries (inner, bytes)
    /// whose disk file is gone: pack like the loose folder
    /// would have, destination staging still wins.
    pub held: Vec<(String, std::sync::Arc<[u8]>)>,
}

/// Voiceover folders for one language, packed together into
/// `<Language>.pak` in one write (bare `Dialog/` plus
/// `<Language>/Dialog/` used to rewrite the pak per folder).
pub(super) struct VoiceSource {
    pub lang: Language,
    pub dest: PathBuf,
    pub dialogs: Vec<PathBuf>,
    /// Held loose Dialog `.ogg` entries (inner below
    /// `Dialog/`, bytes) whose disk file is gone.
    pub held: Vec<(String, std::sync::Arc<[u8]>)>,
}

/// One loose `Data/` file taking part in the pack, with
/// the `Data/` root it was found under (destination and
/// source roots differ for import/Export-as). Only
/// destination loose files are removed after packing;
/// the source tree is never touched.
pub(super) struct LooseFile {
    pub file: PathBuf,
    pub root: PathBuf,
    pub remove_after: bool,
    /// Held bytes when the disk file is gone (full-load
    /// loose hold): packs exactly like the disk file,
    /// never removed after (there is no file), and the
    /// claim hash is the held bytes' fingerprint — the
    /// same hash the disk file would have claimed.
    pub held: Option<std::sync::Arc<[u8]>>,
    /// Inner path for a held file (`file`/`root` are then
    /// only nominal).
    pub held_rel: Option<String>,
}

impl LooseFile {
    fn rel(&self) -> String {
        if let Some(rel) = &self.held_rel {
            return rel.clone();
        }
        self.file
            .strip_prefix(&self.root)
            .unwrap_or(&self.file)
            .to_string_lossy()
            .replace('\\', "/")
    }
    fn fingerprint(&self) -> Result<Fingerprint> {
        match &self.held {
            Some(bytes) => Ok(Fingerprint::of_bytes(bytes)),
            None => hash_file(&self.file),
        }
    }
    fn included(&self, rel: &str) -> bool {
        match &self.held {
            Some(bytes) => loose_data_included_size(rel, Some(bytes.len() as u64)),
            None => loose_data_included(&self.root, rel),
        }
    }
}

/// One loose file parsed content overrides, preserved in
/// `modforge-loose-backups/`: a disk file to copy, or held
/// bytes whose disk file is gone.
pub(super) struct LooseConflict {
    pub file: Option<PathBuf>,
    pub held: Option<std::sync::Arc<[u8]>>,
    pub rel: PathBuf,
}

/// Loose `Data/` outcome: pack the listed files into
/// `data.pak`, or no loose files (an existing `data.pak`
/// is then a carried pak like any other).
pub(super) enum LooseData {
    Pack {
        dest: PathBuf,
        files: Vec<LooseFile>,
    },
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CarriedKind {
    Data,
    Localization,
}

/// A pak no staged/localization/voice phase regenerates
/// (the fast-forward shape: only Lua + profile XML), whose
/// unrepresented entries export generates into the
/// destination pak. Without this, export wrote nothing
/// for such a mod and a fresh destination lost the pak.
/// One carried source pak with its own stem (represented
/// checks are per-stem: `data.pak` table XML carries,
/// `Tables.pak` table XML regenerates).
pub(super) struct CarriedSource {
    pub pak: PathBuf,
    pub stem: String,
}

pub(super) struct CarriedPak {
    pub dest: PathBuf,
    /// Destination pak first, source pak(s) last (source wins).
    pub sources: Vec<CarriedSource>,
    pub kind: CarriedKind,
    pub stem: String,
    /// In-memory carried entries for this pak: they fill
    /// whatever the disk sources no longer have (source
    /// folder deleted after a full load). Disk wins a
    /// differing duplicate.
    pub memory: Vec<CarriedEntry>,
}

pub(super) struct ExportSources {
    /// Raw staged stems (items, icons, duplicate-row `_dup<N>`,
    /// starting inventory), deduped in discovery order.
    pub staged_stems: Vec<String>,
    pub localization: Vec<LocSource>,
    pub voiceovers: Vec<VoiceSource>,
    pub loose: LooseData,
    pub carried: Vec<CarriedPak>,
    /// In-memory entries that land as loose files (root
    /// files and origin-less Localization copies from a
    /// merged mod): written only where the destination
    /// does not already have the file.
    pub memory_loose: Vec<CarriedEntry>,
    /// Source loose files parsed content overrides (stale
    /// loose patch beside the parsed rows): excluded from
    /// packing, preserved in `modforge-loose-backups/` in
    /// the destination with a warning. `(file, dest rel)`.
    pub loose_conflicts: Vec<LooseConflict>,
    /// Discovery warnings (unreadable in-place pak left
    /// untouched), surfaced in plan and outcome.
    pub warnings: Vec<String>,
    /// Folder the mod was loaded from (== destination for
    /// an installed mod).
    pub source_folder: PathBuf,
    /// Single-Data-pak export (Steam Workshop form): every
    /// staged/loose/carried Data entry lands in
    /// `Data/<modid>.pak`, other Data paks prune.
    pub single_data_pak: bool,
    /// Loose Data files pack into `zzz_<modid>_loose.pak`
    /// instead of `data.pak` (see [`loose_pak_stem`]).
    pub loose_overrides_last: bool,
    /// Old-identity pak stems renamed into `<modid>.pak`
    /// (see [`renamed_stems`]).
    pub renamed_stems: Vec<String>,
    /// Destination Data paks under a renamed-away stem:
    /// their entries land in `<modid>.pak`, then the old
    /// pak prunes (in-place rename leaves one pak, not a
    /// shadowing pair). Unreadable ones are excluded —
    /// left untouched with a warning instead.
    pub renamed_away_paks: Vec<PathBuf>,
    /// Starting-inventory names from the sidecar (read once).
    pub starting_inventory: Vec<String>,
}

impl ExportSources {
    fn writes(&self, mod_data: &ModData, game_dir: &str) -> Vec<PathBuf> {
        let data = mod_data.data_dir_in(game_dir);
        let mut writes: Vec<PathBuf> = if self.single_data_pak {
            // One Data destination however many stems/loosely
            // carried paks feed it (plan dedupes too).
            let has_data = !self.staged_stems.is_empty()
                || matches!(self.loose, LooseData::Pack { .. })
                || self.carried.iter().any(|c| c.kind == CarriedKind::Data);
            has_data
                .then(|| single_data_dest(mod_data, game_dir))
                .into_iter()
                .collect()
        } else {
            self.staged_stems
                .iter()
                .map(|stem| data.join(format!("{}.pak", sanitize_stem(stem))))
                .collect()
        };
        writes.extend(self.localization.iter().map(|l| l.dest.clone()));
        writes.extend(self.voiceovers.iter().map(|v| v.dest.clone()));
        if let LooseData::Pack { dest, .. } = &self.loose {
            writes.push(dest.clone());
        }
        writes.extend(self.carried.iter().map(|c| c.dest.clone()));
        let folder = mod_data.folder_in(game_dir);
        writes.extend(
            self.memory_loose
                .iter()
                .map(|entry| folder.join(&entry.dest)),
        );
        writes
    }
    fn preserved_loc(&self) -> Vec<(Language, PathBuf)> {
        self.localization
            .iter()
            .filter_map(|l| l.preserved.clone().map(|pak| (l.lang, pak)))
            .collect()
    }
}

/// Whether `pak` holds any entry export does not
/// represent. Name-only for most entries (central
/// directory, nothing decompressed); ambiguous XML is
/// read to decide. An unreadable pak counts as
/// unrepresented so export surfaces the error instead of
/// silently skipping/pruning it. A pak whose entries are
/// all represented is not carried: its content is
/// regenerated elsewhere, and removing the model content
/// must still prune it.
fn pak_has_unrepresented(
    mod_data: &ModData,
    kind: CarriedKind,
    stem: &str,
    pak: &Path,
    in_place: bool,
) -> bool {
    let Ok(index) = crate::pak::entry_index(pak) else {
        return true;
    };
    let origins = represented_origins(mod_data, stem);
    for (name, _) in &index {
        let name = canonical_inner_path(name);
        let represented = match kind {
            CarriedKind::Localization => {
                if in_place
                    && name.to_lowercase().starts_with("dialog/")
                    && crate::util::ends_with_ignore_case(&name, ".ogg")
                {
                    // Voiceover pak already in place: generated
                    // from loose Dialog sources; with those gone
                    // it is stale and prunes, not carried. From
                    // a source folder it carries (import /
                    // Export As must not drop voiceovers).
                    true
                } else if generated_loc_name(mod_data, &name) {
                    true
                } else if !crate::util::ends_with_ignore_case(&name, ".xml") {
                    false
                } else {
                    match crate::pak::read_entry(pak, &name) {
                        Ok(Some(data)) => represented_loc_entry(mod_data, None, &name, &data),
                        _ => false,
                    }
                }
            }
            CarriedKind::Data => {
                if origins.contains(&name.to_lowercase()) {
                    true
                } else if !crate::util::ends_with_ignore_case(&name, ".xml") {
                    false
                } else {
                    let lower = name.to_lowercase();
                    if stem.eq_ignore_ascii_case("data") {
                        false
                    } else if lower.starts_with("libs/tables/") || lower.starts_with("libs/storm/")
                    {
                        true
                    } else if ["animations", "sounds", "shaders"]
                        .iter()
                        .any(|ignored| stem.eq_ignore_ascii_case(ignored))
                    {
                        false
                    } else {
                        match crate::pak::read_entry(pak, &name) {
                            Ok(Some(data)) => represented_data_entry(&name, &data, &origins, stem),
                            _ => false,
                        }
                    }
                }
            }
        };
        if !represented {
            return true;
        }
    }
    false
}

/// Discover everything an export of `mod_data` will write,
/// without writing anything. The plan and the export both
/// start here; phases still read staged/loose content from
/// disk at pack time (that content is generated in between),
/// but *which* paks, languages, folders and files take part
/// is decided only here.
pub(super) fn export_sources(
    mod_data: &ModData,
    game_dir: &str,
    single_data_pak: bool,
    loose_overrides_last: bool,
) -> ExportSources {
    let folder = mod_data.folder_in(game_dir);
    // Staged stems, mirroring write_mod_items: duplicate
    // class+id rows stage into `<modid>_dup<N>` paks.
    let mut staged_stems: Vec<String> = Vec::new();
    let add_stem = |stem: String, stems: &mut Vec<String>| {
        if !stems.contains(&stem) {
            stems.push(stem);
        }
    };
    // Empty-id template placeholders never stage (mirror
    // of write_mod_items; load drops them, in-memory rows
    // are the defense case) — counted warning below.
    let templates = mod_data
        .items
        .iter()
        .filter(|item| item.has_empty_identity())
        .count();
    let mut items: Vec<&crate::model::ModItem> = mod_data
        .items
        .iter()
        .filter(|item| !item.has_empty_identity())
        .collect();
    items.sort_by(|a, b| (&a.path, &a.id).cmp(&(&b.path, &b.id)));
    let mut seen: HashMap<(PathBuf, &'static str, &str), usize> = HashMap::new();
    // Number first, name after: dup stems zero-pad to the
    // largest dup number (dup_pak_stem), mirroring
    // write_mod_items so plan and export agree.
    let mut numbered: Vec<(&crate::model::ModItem, usize)> = Vec::new();
    let mut max_n = 0usize;
    for item in items {
        if item.entry.is_file_handler() {
            add_stem(export_stem(&item.path, &mod_data.id), &mut staged_stems);
            continue;
        }
        let out = table_output_file(game_dir, mod_data, item);
        let n = seen
            .entry((out, item.entry.class, item.id.as_str()))
            .or_insert(0);
        *n += 1;
        max_n = max_n.max(*n);
        numbered.push((item, *n));
    }
    for (item, n) in numbered {
        if n > 1 {
            add_stem(dup_pak_stem(&mod_data.id, n, max_n), &mut staged_stems);
        } else {
            add_stem(export_stem(&item.path, &mod_data.id), &mut staged_stems);
        }
    }
    for icon in mod_data.icons() {
        add_stem(export_stem(&icon.path, &mod_data.id), &mut staged_stems);
    }
    // Preserved source dup stems pad like generated ones
    // (merge output kept small_perks_dup2..dup27 verbatim,
    // scrambling lexicographic pak order). Disk/carried
    // stems join the count so carried dup paks pad too.
    let remap = dup_stem_remap(
        staged_stems
            .iter()
            .cloned()
            .chain(
                mod_data
                    .carried
                    .iter()
                    .filter_map(|e| e.origin_stem().map(str::to_owned)),
            )
            .chain(
                [&folder, &source_folder(mod_data, game_dir)]
                    .into_iter()
                    .flat_map(|root| child_dirs_ci(root, "Data"))
                    .flat_map(|dir| pak_files_in(&dir))
                    .filter_map(|pak| pak.file_stem().map(|s| s.to_string_lossy().into_owned())),
            ),
        &mod_data.id,
        max_n,
    );
    if !remap.is_empty() {
        let mut remapped: Vec<String> = Vec::new();
        for stem in std::mem::take(&mut staged_stems) {
            add_stem(remapped_stem(stem, &remap), &mut remapped);
        }
        staged_stems = remapped;
    }
    let mut starting_inventory = starting_inventory_read(&source_folder(mod_data, game_dir));
    if starting_inventory.is_empty() {
        // Held sidecar fallback: the loose root file is
        // gone with the source folder, its bytes are not.
        if let Some(held) = mod_data.held_loose.iter().find(|held| {
            held.dest
                .eq_ignore_ascii_case("modforge-starting-items.txt")
        }) && let Ok(text) = std::str::from_utf8(&held.data)
        {
            starting_inventory = crate::util::sorted_unique(
                text.lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect(),
            );
        }
    }
    if !starting_inventory.is_empty() {
        add_stem(mod_data.id.clone(), &mut staged_stems);
    }
    let local = mod_data.local_dir_in(game_dir);
    let preserved = preserved_localization(mod_data, game_dir);
    let mut localization: Vec<LocSource> = mod_data
        .localizations
        .iter()
        .filter(|(_, e)| !e.is_empty())
        .map(|(lang, _)| {
            let kept = preserved
                .iter()
                .find(|(l, _)| l == lang)
                .map(|(_, pak)| pak.clone());
            let dest = kept
                .clone()
                .unwrap_or_else(|| local.join(format!("{}_xml.pak", lang.pak_stem())));
            LocSource {
                lang: *lang,
                dest,
                preserved: kept,
                held: Vec::new(),
            }
        })
        .collect();
    let source = source_folder(mod_data, game_dir);
    // Identity, not existence: after the source folder is
    // deleted (full-load hold), source_folder() falls back
    // to the destination and would flip export-as loose
    // handling (backups) into in-place handling (pack/
    // restore). The recorded source path decides.
    let dest_is_source = match &mod_data.source_folder {
        Some(recorded) => recorded == &folder || same_path(recorded, &folder),
        None => same_path(&source, &folder),
    };
    // Voiceovers from destination and source folders alike
    // (Export-as/import: the loose Dialog/ tree lives in
    // the source, the pak is generated in the destination).
    let mut voiceovers: Vec<VoiceSource> = Vec::new();
    let mut dialog_roots: Vec<PathBuf> = child_dirs_ci(&folder, "Localization");
    for dir in child_dirs_ci(&source, "Localization") {
        if !dialog_roots.iter().any(|d| same_path(d, &dir)) {
            dialog_roots.push(dir);
        }
    }
    for root in &dialog_roots {
        for (lang, dialog) in voiceover_sources(root) {
            if !any_file(&dialog, |f| {
                f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
            }) {
                continue;
            }
            match voiceovers.iter_mut().find(|v| v.lang == lang) {
                Some(voice) => {
                    if !voice.dialogs.iter().any(|d| same_path(d, &dialog)) {
                        voice.dialogs.push(dialog);
                    }
                }
                None => voiceovers.push(VoiceSource {
                    lang,
                    dest: local.join(format!("{}.pak", lang.pak_stem())),
                    dialogs: vec![dialog],
                    held: Vec::new(),
                }),
            }
        }
    }
    // Loose Data files from destination (removed after
    // packing) and source (packed, never touched).
    let data = mod_data.data_dir_in(game_dir);
    let generated = generated_inners(mod_data, game_dir);
    let mut loose_files: Vec<LooseFile> = Vec::new();
    let mut loose_conflicts: Vec<LooseConflict> = Vec::new();
    let mut data_roots: Vec<(PathBuf, bool)> = child_dirs_ci(&folder, "Data")
        .into_iter()
        .map(|d| (d, true))
        .collect();
    for dir in child_dirs_ci(&source, "Data") {
        if !data_roots.iter().any(|(d, _)| same_path(d, &dir)) {
            data_roots.push((dir, false));
        }
    }
    // Accepted loose files by raw + canonical spelling:
    // the pairwise `same_path` scan was O(n^2) with two
    // canonicalize syscalls per pair (2000 loose files:
    // ~45 s of export-plan in a debug build). Only accepted
    // files enter the sets, exactly as the scan only saw
    // `loose_files`.
    let mut loose_seen: crate::util::FastSet<PathBuf> = crate::util::FastSet::default();
    let mut loose_seen_canon: crate::util::FastSet<PathBuf> = crate::util::FastSet::default();
    for (root, is_dest) in &data_roots {
        let mut files = Vec::new();
        crate::pak::collect_files(root, &mut files);
        files.sort();
        for file in files {
            let canon = file.canonicalize().ok();
            if loose_seen.contains(&file)
                || canon.as_ref().is_some_and(|c| loose_seen_canon.contains(c))
            {
                continue;
            }
            let loose = LooseFile {
                file,
                root: root.clone(),
                remove_after: *is_dest,
                held: None,
                held_rel: None,
            };
            let rel = loose.rel();
            if !loose_data_included(root, &rel) {
                continue;
            }
            // A source loose file the parsed model
            // regenerates (stale loose patch) must not pack
            // beside the parsed version: parsed wins, the
            // loose copy is preserved as a backup + warning.
            if !is_dest && generated.contains(&canonical_inner_path(&rel).to_lowercase()) {
                loose_conflicts.push(LooseConflict {
                    file: Some(loose.file),
                    held: None,
                    rel: PathBuf::from("Data").join(&rel),
                });
                continue;
            }
            loose_seen.insert(loose.file.clone());
            if let Some(canon) = canon {
                loose_seen_canon.insert(canon);
            }
            loose_files.push(loose);
        }
    }
    // Source loose localization tables the model already
    // represents: same parsed-wins backup treatment.
    if !dest_is_source {
        for root in child_dirs_ci(&source, "Localization") {
            let mut files = Vec::new();
            crate::pak::collect_files(&root, &mut files);
            files.sort();
            for file in files {
                let Ok(rel) = file.strip_prefix(&root) else {
                    continue;
                };
                let rel_str = crate::util::slash_path(rel);
                let in_lang_folder = rel_str.split('/').next().is_some_and(|first| {
                    first
                        .to_lowercase()
                        .strip_suffix("_xml")
                        .is_some_and(|stem| Language::from_any(stem).is_some())
                });
                if in_lang_folder
                    && crate::util::ends_with_ignore_case(&rel_str, ".xml")
                    && std::fs::read(&file)
                        .is_ok_and(|bytes| represented_loc_entry(mod_data, None, &rel_str, &bytes))
                {
                    let dest_rel = PathBuf::from("Localization").join(rel);
                    loose_conflicts.push(LooseConflict {
                        file: Some(file),
                        held: None,
                        rel: dest_rel,
                    });
                }
            }
        }
    }

    // Held loose fallback (full-load loose hold): a held
    // file takes part only when its disk file is gone —
    // from the source folder, and for packing phases from
    // the destination too (a destination loose file
    // already packs; adding the held copy would double-
    // pack or collide). Disk present = precedence exactly
    // as before the hold existed. Classification mirrors
    // the disk paths above: Data packable packs, generated
    // collisions back up (export-as) or pack (in place),
    // language-folder tables pack into the loc pak,
    // Dialog oggs into the voice pak, everything else
    // restores/carries as a loose file.
    let mut held_memory_loose: Vec<CarriedEntry> = Vec::new();
    if !mod_data.held_loose.is_empty() {
        let disk_dests = |root: &Path| -> HashSet<String> {
            let mut files = Vec::new();
            crate::pak::collect_files(root, &mut files);
            files
                .iter()
                .filter_map(|file| file.strip_prefix(root).ok())
                .map(|rel| crate::util::slash_path(rel).to_lowercase())
                .collect()
        };
        let source_dests = disk_dests(&source);
        let dest_dests = if dest_is_source {
            HashSet::new()
        } else {
            disk_dests(&folder)
        };
        for held in &mod_data.held_loose {
            let key = held.dest.to_lowercase();
            if source_dests.contains(&key) {
                continue;
            }
            let on_dest = dest_dests.contains(&key);
            let restore_loose = |held: &HeldLooseFile| CarriedEntry {
                dest: held.dest.clone(),
                origin: None,
                data: std::sync::Arc::clone(&held.data),
            };
            match held.top() {
                "Data" => {
                    let rel = held.inner().to_owned();
                    if loose_data_included_size(&rel, Some(held.data.len() as u64)) {
                        if on_dest {
                            continue;
                        }
                        if !dest_is_source
                            && generated.contains(&canonical_inner_path(&rel).to_lowercase())
                        {
                            loose_conflicts.push(LooseConflict {
                                file: None,
                                held: Some(std::sync::Arc::clone(&held.data)),
                                rel: PathBuf::from("Data").join(&rel),
                            });
                        } else {
                            loose_files.push(LooseFile {
                                file: source.join(&held.dest),
                                root: source.join("Data"),
                                remove_after: false,
                                held: Some(std::sync::Arc::clone(&held.data)),
                                held_rel: Some(rel),
                            });
                        }
                    } else if rel.contains('/') {
                        // Excluded binary (non-empty .tbl,
                        // nested shape): carries/restores
                        // loose, like carry_nonloadable_loose.
                        held_memory_loose.push(restore_loose(held));
                    }
                    // Top-level excluded Data files are
                    // dropped by export-as and left in
                    // place on disk; held mirrors that.
                }
                "Localization" => {
                    let inner = held.inner().to_owned();
                    let first = inner.split('/').next().unwrap_or_default().to_owned();
                    let lang_folder = first
                        .to_lowercase()
                        .strip_suffix("_xml")
                        .and_then(Language::from_any);
                    let dialog_lang = if first.eq_ignore_ascii_case("Dialog") {
                        Some(Language::ENGLISH)
                    } else {
                        Language::from_any(&first).filter(|_| {
                            inner
                                .split('/')
                                .nth(1)
                                .is_some_and(|seg| seg.eq_ignore_ascii_case("Dialog"))
                        })
                    };
                    if let Some(lang) = lang_folder {
                        let rel = inner[first.len() + 1..].to_owned();
                        let represented = crate::util::ends_with_ignore_case(&rel, ".xml")
                            && represented_loc_entry(mod_data, None, &inner, &held.data);
                        if represented {
                            if on_dest {
                                continue;
                            }
                            if dest_is_source {
                                held_memory_loose.push(restore_loose(held));
                            } else {
                                loose_conflicts.push(LooseConflict {
                                    file: None,
                                    held: Some(std::sync::Arc::clone(&held.data)),
                                    rel: PathBuf::from(&held.dest),
                                });
                            }
                        } else if !on_dest
                            && let Some(loc) = localization.iter_mut().find(|loc| loc.lang == lang)
                        {
                            loc.held.push((rel, std::sync::Arc::clone(&held.data)));
                        } else if dest_is_source {
                            held_memory_loose.push(restore_loose(held));
                        }
                        // No pool language: export-as drops
                        // the folder on disk too; mirror it.
                    } else if let Some(lang) = dialog_lang
                        && crate::util::ends_with_ignore_case(&inner, ".ogg")
                    {
                        if on_dest {
                            continue;
                        }
                        let lower = inner.to_lowercase();
                        let rel = lower
                            .find("/dialog/")
                            .map(|at| inner[at + "/dialog/".len()..].to_owned())
                            .or_else(|| {
                                lower
                                    .starts_with("dialog/")
                                    .then(|| inner["dialog/".len()..].to_owned())
                            })
                            .unwrap_or_else(|| inner.clone());
                        match voiceovers.iter_mut().find(|v| v.lang == lang) {
                            Some(voice) => {
                                voice.held.push((rel, std::sync::Arc::clone(&held.data)));
                            }
                            None => voiceovers.push(VoiceSource {
                                lang,
                                dest: local.join(format!("{}.pak", lang.pak_stem())),
                                dialogs: Vec::new(),
                                held: vec![(rel, std::sync::Arc::clone(&held.data))],
                            }),
                        }
                    } else {
                        held_memory_loose.push(restore_loose(held));
                    }
                }
                _ => held_memory_loose.push(restore_loose(held)),
            }
        }
    }
    let loose_stem = loose_pak_stem(&mod_data.id, loose_overrides_last);
    // The other loose-pak name: entries packed under it by
    // an earlier export (option toggled since) carry into
    // the current name, and the old destination pak
    // prunes — toggling never ships both copies racing.
    let loose_alt_stem = loose_pak_stem(&mod_data.id, !loose_overrides_last);
    let loose = if loose_files.is_empty() {
        LooseData::None
    } else {
        LooseData::Pack {
            dest: if single_data_pak {
                single_data_dest(mod_data, game_dir)
            } else {
                data.join(format!("{loose_stem}.pak"))
            },
            files: loose_files,
        }
    };
    // Carried paks: every other top-level Data/Localization
    // pak in destination or source holding unrepresented
    // entries. Claimed destinations (staged, loose,
    // localization, voice) already generate their pak and
    // carry source entries through write_pak_carrying.
    let mut claimed: HashSet<String> = HashSet::new();
    if !single_data_pak {
        // Single-Data-pak: carried Data paks all merge into
        // the one destination, claimed stems included —
        // claiming them would drop their unrepresented
        // entries when no staged/loose phase writes first.
        for stem in &staged_stems {
            claimed.insert(format!("data/{}.pak", sanitize_stem(stem).to_lowercase()));
        }
        if let LooseData::Pack { .. } = &loose {
            claimed.insert(format!("data/{}.pak", loose_stem.to_lowercase()));
            claimed.insert(format!("data/{}.pak", loose_alt_stem.to_lowercase()));
        }
    }
    for dest in localization
        .iter()
        .map(|l| &l.dest)
        .chain(voiceovers.iter().map(|v| &v.dest))
    {
        if let Ok(rel) = dest.strip_prefix(&folder) {
            claimed.insert(crate::util::slash_path(rel).to_lowercase());
        }
    }
    let renamed = renamed_stems(mod_data);
    let is_renamed = |stem: &str| renamed.iter().any(|s| s.eq_ignore_ascii_case(stem));
    let mut carried: Vec<CarriedPak> = Vec::new();
    let mut renamed_away_paks: Vec<PathBuf> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if let Some(warning) = super::template_rows_warning(templates) {
        warnings.push(warning);
    }
    for (root, is_source) in [(&folder, false), (&source, true)] {
        if is_source && dest_is_source {
            continue;
        }
        for (kind, rel_dir) in [
            (CarriedKind::Data, "Data"),
            (CarriedKind::Localization, "Localization"),
        ] {
            for dir in child_dirs_ci(root, rel_dir) {
                for pak in pak_files_in(&dir) {
                    let stem = pak
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    // Old-identity stem: this pak is the
                    // mod's own from before the rename; its
                    // entries land in `<modid>.pak`.
                    let renamed_away = kind == CarriedKind::Data && is_renamed(&stem);
                    // Unpadded dup stem in place: entries land
                    // in the padded pak, this copy prunes.
                    let stem_remapped = kind == CarriedKind::Data && remap.contains_key(&stem);
                    let effective_stem = if renamed_away {
                        sanitize_stem(&mod_data.id)
                    } else if kind == CarriedKind::Data
                        && loose_overrides_last
                        && stem.eq_ignore_ascii_case("data")
                        && matches!(loose, LooseData::None)
                    {
                        // No loose files to pack: the existing
                        // data.pak *is* the loose pak, so it
                        // renames to the zzz form (entries
                        // carried, old name prunes below).
                        loose_stem.clone()
                    } else if kind == CarriedKind::Data {
                        remapped_stem(stem.clone(), &remap)
                    } else {
                        stem.clone()
                    };
                    let key = format!(
                        "{}/{}.pak",
                        rel_dir.to_lowercase(),
                        effective_stem.to_lowercase()
                    );
                    if claimed.contains(&key) {
                        // Staged phase writes `<modid>.pak`
                        // and carries this pak's entries
                        // (create_mod_paks); the destination
                        // copy then prunes.
                        let loose_alt = kind == CarriedKind::Data
                            && matches!(loose, LooseData::Pack { .. })
                            && stem.eq_ignore_ascii_case(&loose_alt_stem);
                        if (renamed_away || stem_remapped || loose_alt)
                            && !is_source
                            && crate::pak::entry_index(&pak).is_ok()
                            && !renamed_away_paks.iter().any(|p| same_path(p, &pak))
                        {
                            renamed_away_paks.push(pak);
                        }
                        continue;
                    }
                    if !is_source && crate::pak::entry_index(&pak).is_err() {
                        // Unreadable pak already in place:
                        // leave its bytes untouched and warn,
                        // instead of failing the whole export
                        // trying to regenerate it. (An
                        // unreadable source pak exporting to a
                        // fresh destination still errors: its
                        // entries cannot be carried.)
                        warnings.push(format!("unreadable pak left untouched: {}", pak.display()));
                        continue;
                    }
                    let loose_renamed = kind == CarriedKind::Data
                        && loose_overrides_last
                        && stem.eq_ignore_ascii_case("data")
                        && matches!(loose, LooseData::None);
                    if (renamed_away || stem_remapped || loose_renamed)
                        && !is_source
                        && !renamed_away_paks.iter().any(|p| same_path(p, &pak))
                    {
                        renamed_away_paks.push(pak.clone());
                    }
                    let merge_into_existing = carried.iter_mut().find(|c| {
                        c.kind == kind
                            && ((single_data_pak && kind == CarriedKind::Data)
                                || c.stem.eq_ignore_ascii_case(&effective_stem))
                    });
                    if let Some(existing) = merge_into_existing {
                        if !existing.sources.iter().any(|s| same_path(&s.pak, &pak)) {
                            existing.sources.push(CarriedSource {
                                pak,
                                stem: stem.clone(),
                            });
                            if is_source
                                && !renamed_away
                                && (kind != CarriedKind::Data || !single_data_pak)
                                && !existing.stem.eq_ignore_ascii_case(&loose_stem)
                            {
                                // Source spelling wins for
                                // the generated pak name
                                // (canonical vanilla stems
                                // still canonicalize).
                                existing.stem = remapped_stem(
                                    crate::paths::canonical_pak_stem(&stem)
                                        .map_or(stem, str::to_owned),
                                    &remap,
                                );
                                existing.dest =
                                    folder.join(rel_dir).join(format!("{}.pak", existing.stem));
                            }
                        }
                    } else if pak_has_unrepresented(mod_data, kind, &stem, &pak, !is_source) {
                        let dest_stem =
                            if (single_data_pak && kind == CarriedKind::Data) || renamed_away {
                                sanitize_stem(&mod_data.id)
                            } else if kind == CarriedKind::Data
                                && loose_overrides_last
                                && stem.eq_ignore_ascii_case("data")
                                && matches!(loose, LooseData::None)
                            {
                                loose_stem.clone()
                            } else {
                                remapped_stem(
                                    crate::paths::canonical_pak_stem(&stem)
                                        .map_or_else(|| stem.clone(), str::to_owned),
                                    &remap,
                                )
                            };
                        carried.push(CarriedPak {
                            dest: folder.join(rel_dir).join(format!("{dest_stem}.pak")),
                            sources: vec![CarriedSource { pak, stem }],
                            kind,
                            stem: dest_stem,
                            memory: Vec::new(),
                        });
                    }
                }
            }
        }
    }
    // In-memory carried entries: group into the pak they
    // came from (origin stem), merging into a disk-
    // discovered carried pak of that stem or creating a
    // memory-only one when disk no longer has it (source
    // folder deleted after a full load). Claimed stems
    // are filled by their own phase instead. Root and
    // origin-less Localization entries land as loose
    // files. Represented-only groups create nothing:
    // their content regenerates from the pools.
    let mut memory_loose: Vec<CarriedEntry> = held_memory_loose;
    for entry in &mod_data.carried {
        let (kind, rel_dir, dest_stem) = match entry.top() {
            "Data" => {
                let origin_stem = entry.origin_stem().unwrap_or("data");
                let dest_stem = if single_data_pak || is_renamed(origin_stem) {
                    sanitize_stem(&mod_data.id)
                } else if loose_overrides_last
                    && origin_stem.eq_ignore_ascii_case("data")
                    && matches!(loose, LooseData::None)
                {
                    loose_stem.clone()
                } else {
                    remapped_stem(
                        crate::paths::canonical_pak_stem(origin_stem)
                            .map_or_else(|| origin_stem.to_owned(), str::to_owned),
                        &remap,
                    )
                };
                (CarriedKind::Data, "Data", dest_stem)
            }
            "Localization" => {
                if let Some(stem) = entry.origin_stem() {
                    (CarriedKind::Localization, "Localization", stem.to_owned())
                } else {
                    memory_loose.push(entry.clone());
                    continue;
                }
            }
            _ => {
                memory_loose.push(entry.clone());
                continue;
            }
        };
        if claimed.contains(&format!(
            "{}/{}.pak",
            rel_dir.to_lowercase(),
            dest_stem.to_lowercase()
        )) {
            continue;
        }
        if let Some(existing) = carried.iter_mut().find(|c| {
            c.kind == kind
                && ((single_data_pak && kind == CarriedKind::Data)
                    || c.stem.eq_ignore_ascii_case(&dest_stem))
        }) {
            existing.memory.push(entry.clone());
            continue;
        }
        let origin_stem = entry.origin_stem().unwrap_or("data");
        let represented = match kind {
            CarriedKind::Data => represented_data_entry(
                &canonical_inner_path(entry.inner()),
                &entry.data,
                &represented_origins(mod_data, origin_stem),
                origin_stem,
            ),
            CarriedKind::Localization => {
                represented_loc_entry(mod_data, None, entry.inner(), &entry.data)
            }
        };
        if !represented {
            carried.push(CarriedPak {
                dest: folder.join(rel_dir).join(format!("{dest_stem}.pak")),
                sources: Vec::new(),
                kind,
                stem: dest_stem,
                memory: vec![entry.clone()],
            });
        }
    }
    // Patch .tbl suffix renames this export will apply
    // (carried pak entries, in-memory entries, loose
    // files): one aggregated warning so the preview/result
    // names them instead of silently renaming. Discovery
    // only reads central directories + file lists.
    {
        let mut renames: Vec<(String, String)> = Vec::new();
        let mut note = |inner: &str| {
            if let Some(new) = patch_tbl_renamed(&canonical_inner_path(inner), &mod_data.id) {
                let pair = (canonical_inner_path(inner), new);
                if !renames.contains(&pair) {
                    renames.push(pair);
                }
            }
        };
        for root in [&folder, &source] {
            for dir in child_dirs_ci(root, "Data") {
                for pak in pak_files_in(&dir) {
                    if let Ok(entries) = crate::pak::entry_index(&pak) {
                        for (inner, _) in &entries {
                            note(inner);
                        }
                    }
                }
                let mut files = Vec::new();
                crate::pak::collect_files(&dir, &mut files);
                for file in files {
                    if let Ok(rel) = file.strip_prefix(&dir) {
                        note(&crate::util::slash_path(rel));
                    }
                }
            }
        }
        for entry in &mod_data.carried {
            if entry.top() == "Data" {
                note(entry.inner());
            }
        }
        for held in &mod_data.held_loose {
            if held.top() == "Data" {
                note(held.inner());
            }
        }
        if !renames.is_empty() {
            renames.sort();
            let shown: Vec<String> = renames
                .iter()
                .take(4)
                .map(|(old, new)| format!("{old} -> {new}"))
                .collect();
            warnings.push(format!(
                "{} patch .tbl file(s) renamed to the modid suffix (the game only loads <table>__<modid>.tbl): {}{}",
                renames.len(),
                shown.join(", "),
                if renames.len() > shown.len() { ", …" } else { "" }
            ));
        }
    }
    ExportSources {
        staged_stems,
        localization,
        voiceovers,
        loose,
        carried,
        memory_loose,
        loose_conflicts,
        warnings,
        source_folder: source,
        starting_inventory,
        single_data_pak,
        loose_overrides_last,
        renamed_stems: renamed,
        renamed_away_paks,
    }
}

/// Backstop for every export entry point: a metadata-only
/// mod's empty pools are "not loaded", and exporting from
/// them would drop represented table/localization entries
/// and prune their paks. Full-load a clone first; callers
/// that already loaded pay nothing.
fn ensured_clone(mod_data: &ModData) -> std::borrow::Cow<'_, ModData> {
    if mod_data.is_metadata() {
        let mut full = mod_data.clone();
        full.ensure_content_loaded(super::icons::IconLoading::All);
        std::borrow::Cow::Owned(full)
    } else {
        std::borrow::Cow::Borrowed(mod_data)
    }
}

#[must_use]
pub fn export_plan(mod_data: &ModData, game_dir: &str, config_dir: &Path) -> ExportPlan {
    export_plan_with_options(mod_data, game_dir, config_dir, ExportOptions::default())
}

#[must_use]
pub fn export_plan_with_options(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    options: ExportOptions,
) -> ExportPlan {
    let ensured = ensured_clone(mod_data);
    let mod_data = &*ensured;
    let folder = mod_data.folder_in(game_dir);
    // Same discovery the real export consumes: the plan cannot
    // drift from export's stems/languages/folders/files.
    let sources = export_sources(
        mod_data,
        game_dir,
        options.single_data_pak,
        options.loose_overrides_last,
    );
    let lossy_warnings = regeneration_lossy_warnings(mod_data, game_dir, &sources);
    let mut writes = sources.writes(mod_data, game_dir);
    writes.sort();
    writes.dedup();
    // Stale prunes: recorded last time, not written this time.
    let previous = read_exported_paks_record(&exported_paks_record(config_dir, &mod_data.id));
    let current = record_lines(&writes, &folder);
    let mut prunes = Vec::new();
    for rel in previous.iter().filter(|rel| !current.contains(rel)) {
        let Some(target) = stale_export_target(&folder, rel) else {
            continue;
        };
        if sources
            .renamed_away_paks
            .iter()
            .any(|pak| same_path(pak, &target))
        {
            // Entries land under the new name this export
            // (renamed stem / loose-pak toggle): pruned
            // whole, never rescued back beside it.
            prunes.push(target);
            continue;
        }
        if options.single_data_pak && rel.replace('\\', "/").to_lowercase().starts_with("data/") {
            // Recorded Data pak the single pak replaces:
            // pruned whole (entries carried or deleted from
            // the model), never rescued back into a second pak.
            prunes.push(target);
            continue;
        }
        // A stale pak holding unrepresented entries is not
        // deleted: it is rewritten without the represented
        // entries (a write), or kept as-is when it holds
        // nothing represented.
        match stale_pak_rescue(mod_data, rel, &target) {
            Some((total, keep)) => {
                if keep.len() < total {
                    writes.push(target);
                }
            }
            None => prunes.push(target),
        }
    }
    if options.single_data_pak {
        // Other Data paks already in the folder prune into
        // the single pak (their carried entries land there).
        let dest = single_data_dest(mod_data, game_dir);
        for dir in child_dirs_ci(&folder, "Data") {
            for pak in pak_files_in(&dir) {
                if !same_path(&pak, &dest) && !prunes.iter().any(|p| same_path(p, &pak)) {
                    prunes.push(pak);
                }
            }
        }
        prunes.sort();
    }
    // Renamed-away destination paks prune once their
    // entries land in `<modid>.pak`.
    for pak in &sources.renamed_away_paks {
        if !prunes.iter().any(|p| same_path(p, pak)) {
            prunes.push(pak.clone());
        }
    }
    writes.sort();
    writes.dedup();
    let mut warnings = sources.warnings;
    if let Some(limit) = options.pak_split_limit.filter(|n| *n > 0) {
        warnings.push(format!(
            "Data paks over {} MiB will export as <name>-part0.pak, -part1, ... (exact parts depend on compressed sizes)",
            limit / (1024 * 1024)
        ));
    }
    if options.single_data_pak && options.pak_split_limit.is_some() {
        warnings.push("pak splitting + single-Data-pak contradict; export will refuse".to_owned());
    }
    if options.loose_overrides_last {
        warnings.push(format!(
            "loose overrides load last: loose Data files pack into Data/{}.pak instead of data.pak (lexicographic pak order inference, unproven in game)",
            loose_pak_stem(&mod_data.id, true)
        ));
        if options.single_data_pak {
            warnings.push(
                "loose-overrides-last + single-Data-pak contradict; export will refuse".to_owned(),
            );
        }
        if options.pak_split_limit.is_some() {
            warnings.push(
                "pak splitting keeps the zzz_ prefix on every part; part order stays lexicographic"
                    .to_owned(),
            );
        }
    }
    if mod_data.is_metadata() {
        warnings.push(format!(
            "mod '{}' is not loaded into memory; export will refuse{}",
            mod_data.id,
            mod_data
                .load_warnings
                .last()
                .map_or_else(String::new, |w| format!(" — {w}"))
        ));
    }
    ExportPlan {
        writes,
        prunes,
        backup_dir: config_dir.join("Backups").join(&mod_data.id),
        lossy_warnings,
        warnings,
    }
}

/// Export switches that must be opted into explicitly.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ExportOptions {
    /// Export even though the mod load skipped unreadable pak
    /// entries. The GUI sets this only after the export
    /// preview showed the incomplete-load warning and the
    /// user confirmed; every other caller gets the refusal.
    pub allow_incomplete_load: bool,
    /// Steam Workshop form: every staged, loose and carried
    /// Data entry lands in exactly one `Data/<modid>.pak`
    /// (vanilla stems included), loose Data files pack in,
    /// and other Data paks prune (entries carried first;
    /// a pak whose entries cannot all land in the single
    /// pak is kept with a warning, never silently dropped).
    /// Pak merge exports this way automatically.
    pub single_data_pak: bool,
    /// Opt-in Data-pak size limit in bytes: a Data pak
    /// larger than this exports as `<stem>-part0.pak`,
    /// `-part1`, ... (index zero-padded when 10+ parts,
    /// so lexicographic pak order stays part order).
    /// `None` (default) never splits. Localisation paks
    /// are not split (language naming semantics), and
    /// combining with `single_data_pak` is refused.
    pub pak_split_limit: Option<u64>,
    /// Opt-in pak priority naming: loose `Data/` files
    /// pack into `zzz_<modid>_loose.pak` instead of
    /// `data.pak`, so under lexicographic pak order they
    /// apply after the mod's other Data paks (see
    /// [`loose_pak_stem`] — inference, unproven in game).
    /// Default off, existing naming unchanged. Combining
    /// with `single_data_pak` is refused (one pak has no
    /// order to win); pak splitting still applies and
    /// keeps the `zzz_` prefix on every part.
    pub loose_overrides_last: bool,
}

pub fn export_mod(mod_data: &ModData, game_dir: &str, config_dir: &Path) -> Result<ExportOutcome> {
    export_mod_with_options(mod_data, game_dir, config_dir, ExportOptions::default())
}

pub fn export_mod_with_options(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    options: ExportOptions,
) -> Result<ExportOutcome> {
    export_mod_with_options_progress(mod_data, game_dir, config_dir, options, None)
}

/// [`export_mod_with_options`] with progress/cancel
/// checkpoints between export phases.
pub fn export_mod_with_options_progress(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    options: ExportOptions,
    progress: Option<&ExportProgressSink>,
) -> Result<ExportOutcome> {
    let ensured = ensured_clone(mod_data);
    let mod_data = &*ensured;
    if mod_data.is_metadata() {
        // Ensure refused (folder deleted before full load,
        // or over the size guard unconfirmed): exporting
        // empty pools would prune real content.
        return Err(Error::msg(format!(
            "refusing to export {}: it is not loaded into memory{}",
            mod_data.id,
            mod_data
                .load_warnings
                .last()
                .map_or_else(String::new, |w| format!(" — {w}"))
        )));
    }
    if mod_data.skipped_pak_entries > 0 && !options.allow_incomplete_load {
        return Err(Error::msg(format!(
            "refusing to export {}: its load skipped {} unreadable pak entr{} (incomplete load) — exporting could prune the previously-good pak; fix the pak or confirm the export in the preview",
            mod_data.id,
            mod_data.skipped_pak_entries,
            if mod_data.skipped_pak_entries == 1 { "y" } else { "ies" }
        )));
    }
    if options.single_data_pak && options.pak_split_limit.is_some() {
        return Err(Error::msg(
            "pak splitting and single-Data-pak export contradict each other (one pak vs many); disable one",
        ));
    }
    if options.single_data_pak && options.loose_overrides_last {
        return Err(Error::msg(
            "loose-overrides-last and single-Data-pak export contradict each other (one pak has no load order to win); disable one",
        ));
    }
    if !crate::mods::mod_id_valid(&mod_data.id) {
        return Err(Error::msg(format!("invalid mod id: {}", mod_data.id)));
    }
    let folder = mod_data.folder_in(game_dir);
    let sources = export_sources(
        mod_data,
        game_dir,
        options.single_data_pak,
        options.loose_overrides_last,
    );
    // Before anything is overwritten: shapes in existing
    // regenerated entries that this export will not preserve.
    let lossy_warnings = regeneration_lossy_warnings(mod_data, game_dir, &sources);
    if !options.single_data_pak {
        // Single-Data-pak stems merge into one destination
        // on purpose; entry collisions still check below.
        check_staged_stem_collisions(&sources.staged_stems)?;
    }
    // fresh staging: leftovers from a crashed/older export must not be
    // re-packed (deleted items would resurrect). A cleanup failure
    // aborts: exporting over a wedged stage dir would silently
    // re-pack deleted rows/tables.
    delete_recursively(&mod_data.staging_in(game_dir))?;
    // A failed rollback backup must not block the export itself,
    // but it must not be silent either.
    let backup_warning = export_backup(&folder, &config_dir.join("Backups"), &mod_data.id, 5)
        .err()
        .map(|e| format!("rollback backup failed (export continued): {e}"));
    // Every pak written lands in `exported` as it is written
    // (the pack steps take the accumulator): a mid-sequence
    // failure at any step must still record the paks already
    // written, or they are never pruned later and keep loading.
    // (create_mod_paks/pack_* used to return their list only on
    // success, so a failure inside one lost its earlier paks.)
    let mut exported: Vec<PathBuf> = Vec::new();
    let mut warnings: Vec<String> = sources.warnings.clone();
    let sequence = |exported: &mut Vec<PathBuf>, warnings: &mut Vec<String>| -> Result<()> {
        export_checkpoint(progress, "Writing items", 0, 9)?;
        write_mod_items(mod_data, game_dir)?;
        starting_inventory_write_table(
            &mod_data.staging_in(game_dir).join(&mod_data.id),
            &mod_data.id,
            &sources.starting_inventory,
        )?;
        export_checkpoint(progress, "Writing icons", 1, 9)?;
        write_mod_icons(mod_data, game_dir)?;
        // Localization paks whose content already matches the
        // model are preserved byte-for-byte, not regenerated
        // (detected in the shared discovery). Recorded up
        // front: they are exported paks even if a later step
        // fails.
        exported.extend(sources.preserved_loc().into_iter().map(|(_, pak)| pak));
        export_checkpoint(progress, "Writing localization", 2, 9)?;
        write_mod_localization(mod_data, game_dir, &sources.localization)?;
        // Destination/entry collisions abort before any pak is
        // written (existing paks and loose sources stay untouched).
        check_export_collisions(mod_data, game_dir, &sources)?;
        export_checkpoint(progress, "Packing Data paks", 3, 9)?;
        create_mod_paks(mod_data, game_dir, &sources, exported)?;
        export_checkpoint(progress, "Packing localization", 4, 9)?;
        pack_localization(mod_data, game_dir, &sources.localization, exported)?;
        export_checkpoint(progress, "Packing voiceovers", 5, 9)?;
        pack_voiceovers(mod_data, game_dir, &sources.voiceovers, exported)?;
        export_checkpoint(progress, "Packing loose files", 6, 9)?;
        pack_loose_data(mod_data, game_dir, &sources, exported)?;
        rename_loose_patch_tbls(mod_data, &folder, warnings);
        export_checkpoint(progress, "Packing carried paks", 7, 9)?;
        pack_carried_paks(mod_data, &sources, exported)?;
        // Renamed-away destination paks: entries landed in
        // `<modid>.pak` above; the old pak must not stay
        // and shadow it.
        for pak in &sources.renamed_away_paks {
            if pak.is_file() && !exported.iter().any(|p| same_path(p, pak)) {
                std::fs::remove_file(pak)?;
            }
        }
        if sources.single_data_pak {
            prune_single_data_paks(mod_data, game_dir, warnings)?;
        }
        // Loose files parsed content overrode: preserved in
        // the destination backups folder, named in warnings.
        for conflict in &sources.loose_conflicts {
            let rel = &conflict.rel;
            let target = folder.join("modforge-loose-backups").join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let held_fingerprint = conflict
                .held
                .as_ref()
                .map(|bytes| Fingerprint::of_bytes(bytes));
            let differs = target.exists()
                && match (&conflict.file, &held_fingerprint) {
                    (Some(file), _) => hash_file(&target).ok() != hash_file(file).ok(),
                    (None, Some(fingerprint)) => hash_file(&target).ok() != Some(*fingerprint),
                    (None, None) => false,
                };
            let target = if differs {
                unique_sibling(&target)
            } else {
                target
            };
            match (&conflict.file, &conflict.held) {
                (Some(file), _) => {
                    std::fs::copy(file, &target)?;
                }
                (None, Some(bytes)) => std::fs::write(&target, bytes)?,
                (None, None) => {}
            }
            warnings.push(format!(
                "loose file {} collides with parsed content; parsed version wins, loose copy preserved in {}",
                rel.display(),
                target.display()
            ));
        }
        // Non-loadable loose files (readme, mod.xml,
        // translator notes, excluded binaries) carry as
        // files when the destination is not the source
        // folder. Everything loadable above was generated
        // into paks, never tree-copied.
        if !same_path(&sources.source_folder, &folder) {
            warnings.extend(carry_nonloadable_loose(
                mod_data,
                &sources.source_folder,
                &folder,
            )?);
        }
        // In-memory loose entries (merged copies): write
        // where the destination does not already have the
        // file; a differing destination file wins and the
        // memory copy is preserved beside it, never lost.
        for entry in &sources.memory_loose {
            // Merged copies already carry the merged modid;
            // a later rename of the mod still renames a
            // patch .tbl dest onto the current id.
            let dest_rel = entry
                .dest
                .strip_prefix("Data/")
                .map(|inner| {
                    format!(
                        "Data/{}",
                        renamed_entry_name(inner, &mod_data.id, &sources.renamed_stems)
                    )
                })
                .unwrap_or_else(|| entry.dest.clone());
            let target = folder.join(&dest_rel);
            if target.is_file() {
                if std::fs::read(&target).is_ok_and(|bytes| bytes == entry.data.as_ref()) {
                    continue;
                }
                let renamed = unique_sibling(&target);
                if let Some(parent) = renamed.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&renamed, &entry.data)?;
                warnings.push(format!(
                    "{} differs in destination; in-memory copy preserved as {}",
                    entry.dest,
                    renamed.display()
                ));
            } else {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&target, &entry.data)?;
            }
        }
        if let Some(limit) = options.pak_split_limit.filter(|n| *n > 0) {
            split_oversize_data_paks(mod_data, &folder, config_dir, limit, exported, warnings)?;
        }
        export_checkpoint(progress, "Pruning stale paks", 8, 9)?;
        prune_stale_exported_paks(
            mod_data,
            game_dir,
            config_dir,
            options.single_data_pak,
            exported,
        )
    };
    if let Err(e) = sequence(&mut exported, &mut warnings) {
        if !exported.is_empty() {
            let _ = record_exported_paks(mod_data, game_dir, config_dir, &exported);
        }
        return Err(e);
    }
    // No empty dirs left behind: pruning the last stale pak,
    // packing loose files, or removing generated localization
    // folders can empty `Data/`/`Localization/` (or a subdir),
    // and an empty `Data/` reads as "export ate my pak".
    // Success only — a failed export must not tidy away the
    // evidence (e.g. a folder blocking a pak destination).
    prune_empty_export_dirs(&folder);
    if options.single_data_pak {
        // Post-export verify: exactly one Data pak, or say
        // so loudly (a kept pak above already warned why).
        let mut data_paks: Vec<PathBuf> = Vec::new();
        for dir in child_dirs_ci(&folder, "Data") {
            data_paks.extend(pak_files_in(&dir));
        }
        if data_paks.len() != 1 {
            warnings.push(format!(
                "single-Data-pak export left {} Data pak(s) ({}); Steam Workshop allows exactly one Data/<modid>.pak",
                data_paks.len(),
                data_paks
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    warnings.sort();
    warnings.dedup();
    Ok(ExportOutcome {
        backup_warning,
        lossy_warnings,
        warnings,
    })
}

/// Merged loose files a merge hands to the merged mod's first
/// export (copied in before packing, provenance alongside).
#[derive(Debug, Clone, Copy)]
pub struct MergePrefiles<'a> {
    pub copies: &'a [crate::mod_merge::LooseCopy],
    pub provenance: &'a str,
}

/// Result of [`export_mod_full`]: the packing outcome plus the
/// version the manifest was bumped to, when it was.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FullExportOutcome {
    pub outcome: ExportOutcome,
    pub bumped_version: Option<String>,
}

/// The whole export the GUI's Export button runs, in one core
/// call so headless export cannot silently differ: manifest
/// first (a refusal aborts instead of shipping stale
/// metadata), then `mod.cfg`, merge prefiles, packing
/// ([`export_mod_with_options`]), and the automatic version
/// bump when the exported paks actually changed. A merge
/// export also runs the folder checker over the folder it
/// just wrote and summarises it in the warnings. The caller
/// keeps only its own gates (game-running prompt, jobs).
///
/// Version-bump semantics, pinned by tests: no bump on a
/// first export (no paks before), no bump when the pak
/// fingerprint is unchanged, no bump on a failed export; a
/// bump whose manifest write fails is reported in
/// `backup_warning` and `mod_data.mod_version` is restored.
pub fn export_mod_full(
    mod_data: &mut ModData,
    game_dir: &str,
    config_dir: &Path,
    options: ExportOptions,
    prefiles: Option<MergePrefiles<'_>>,
) -> Result<FullExportOutcome> {
    export_mod_full_progress(mod_data, game_dir, config_dir, options, prefiles, None)
}

/// [`export_mod_full`] with export-phase progress/cancel.
pub fn export_mod_full_progress(
    mod_data: &mut ModData,
    game_dir: &str,
    config_dir: &Path,
    options: ExportOptions,
    prefiles: Option<MergePrefiles<'_>>,
    progress: Option<&ExportProgressSink>,
) -> Result<FullExportOutcome> {
    // In place: the caller's mod becomes the full one, so
    // its pools/badges are truthful after the export too.
    mod_data.ensure_content_loaded(super::icons::IconLoading::All);
    if mod_data.is_metadata() {
        return Err(Error::msg(format!(
            "refusing to export {}: it is not loaded into memory{}",
            mod_data.id,
            mod_data
                .load_warnings
                .last()
                .map_or_else(String::new, |w| format!(" — {w}"))
        )));
    }
    let mut lossy_warnings = crate::services::write_manifest(game_dir, mod_data)
        .map_err(|e| Error::msg(format!("Export aborted, manifest not written: {e}")))?;
    let folder = mod_data.folder_in(game_dir);
    crate::cfg::save_mod_config(&folder, &mod_data.id, &mod_data.config)
        .map_err(|e| Error::msg(format!("Export aborted, mod.cfg not written: {e}")))?;
    // Merged loose files first; a copy failure aborts the
    // export (rolled back) instead of silently shipping a
    // half-merged mod.
    if let Some(pending) = prefiles {
        crate::mod_merge::apply_copies(&folder, pending.copies, pending.provenance)
            .map_err(|e| Error::msg(format!("merge file copy failed, export aborted: {e}")))?;
    }
    let before = pak_fingerprint(&folder);
    let had_paks = before != pak_fingerprint(&folder.join("does-not-exist"));
    export_checkpoint(progress, "Manifest and config", 0, 1)?;
    let mut outcome =
        export_mod_with_options_progress(mod_data, game_dir, config_dir, options, progress)?;
    let after = pak_fingerprint(&folder);
    let mut bumped_version = None;
    if had_paks && after != before {
        let bumped = bump_version(&mod_data.mod_version);
        let old_version = std::mem::replace(&mut mod_data.mod_version, bumped);
        match crate::services::write_manifest(game_dir, mod_data) {
            Ok(lossy) => {
                lossy_warnings.extend(lossy);
                bumped_version = Some(mod_data.mod_version.clone());
            }
            Err(e) => {
                mod_data.mod_version = old_version;
                outcome.backup_warning = Some(format!(
                    "exported, but version bump not saved to manifest: {e}"
                ));
            }
        }
    }
    // Post-merge validation: exact entries stay in the folder
    // checker; this is the summary.
    if prefiles.is_some() {
        match crate::validate::validate_mod_folder(&folder) {
            Ok(report) => {
                let (errors, warnings, infos) = report.counts();
                outcome.warnings.push(format!(
                    "Post-merge check: {errors} error(s), {warnings} warning(s), {infos} info — Mod Editor → Check mod folder shows the exact entries"
                ));
                for dep in &report.frameworks {
                    outcome
                        .warnings
                        .push(format!("Merged mod depends on {}", dep.summary()));
                }
            }
            Err(e) => outcome.warnings.push(format!(
                "Post-merge check could not scan the merged folder: {e}"
            )),
        }
    }
    lossy_warnings.extend(outcome.lossy_warnings);
    outcome.lossy_warnings = lossy_warnings;
    Ok(FullExportOutcome {
        outcome,
        bumped_version,
    })
}

/// Where a merge to a chosen output folder lands:
/// `<output_root>/<modid>/`. Refuses, without writing
/// anything, an invalid modid (it becomes a path
/// component), a file as output root or destination, a
/// non-empty destination (a merge never overwrites an
/// existing folder's content), and a destination inside
/// the game folder — that is an install, which the plain
/// merge (no output folder) already does; a chosen folder
/// is for a bundle outside the game. The GUI shows this
/// error as the merge problem before anything runs, and
/// [`export_merged_to_folder`] re-checks it at write time.
pub fn merge_output_dest(game_dir: &str, output_root: &Path, mod_id: &str) -> Result<PathBuf> {
    if !crate::mods::mod_id_valid(mod_id) {
        return Err(Error::msg(format!(
            "merged mod id {mod_id:?} is not a valid mod id, so it cannot name the output folder"
        )));
    }
    if output_root.as_os_str().is_empty() {
        return Err(Error::msg("merge output folder is empty"));
    }
    if output_root.is_file() {
        return Err(Error::msg(format!(
            "merge output folder {} is a file, not a folder",
            output_root.display()
        )));
    }
    let dest = output_root.join(mod_id);
    if !game_dir.trim().is_empty() && crate::paths::path_is_within(&dest, Path::new(game_dir)) {
        return Err(Error::msg(format!(
            "merge output {} is inside the game folder; pick a folder outside it, or clear the output folder to install the merged mod into the game",
            dest.display()
        )));
    }
    if dest.is_file() {
        return Err(Error::msg(format!(
            "merge output {} already exists as a file",
            dest.display()
        )));
    }
    if dest.is_dir() && std::fs::read_dir(&dest).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(Error::msg(format!(
            "merge output {} already exists and is not empty; refusing to overwrite it — pick another output folder or empty that one",
            dest.display()
        )));
    }
    Ok(dest)
}

/// Result of [`export_merged_to_folder`]: where the merged
/// mod landed, plus the export outcome (its warnings
/// include the post-merge check summary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedFolderExport {
    pub dest: PathBuf,
    pub outcome: FullExportOutcome,
}

/// Export a freshly merged mod into `<output_root>/<modid>/`
/// instead of installing it into the game's `Mods/`: the
/// same [`export_mod_full`] pipeline (manifest, config,
/// merge prefiles, packing, post-merge check) aimed at the
/// chosen folder, which must be absent or empty (see
/// [`merge_output_dest`]). The merged model plus its
/// prefiles are authoritative — no source folder is read —
/// and the exported-paks record is scoped per destination
/// like export-as, so the installed mods' records are
/// untouched. The caller's `mod_data` is not mutated. A
/// failure after writing started leaves the partial folder
/// in place and says so: it is evidence, and the non-empty
/// refusal keeps a retry from silently merging into it.
pub fn export_merged_to_folder(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    output_root: &Path,
    prefiles: MergePrefiles<'_>,
    options: ExportOptions,
) -> Result<MergedFolderExport> {
    export_merged_to_folder_progress(
        mod_data,
        game_dir,
        config_dir,
        output_root,
        prefiles,
        options,
        None,
    )
}

/// [`export_merged_to_folder`] with export-phase
/// progress/cancel (cancel leaves the partial folder,
/// named in the error like any mid-export failure).
#[allow(clippy::too_many_arguments, reason = "one argument per export input")]
pub fn export_merged_to_folder_progress(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    output_root: &Path,
    prefiles: MergePrefiles<'_>,
    options: ExportOptions,
    progress: Option<&ExportProgressSink>,
) -> Result<MergedFolderExport> {
    let dest = merge_output_dest(game_dir, output_root, &mod_data.id)?;
    std::fs::create_dir_all(&dest)?;
    let mut target = mod_data.clone();
    target.source_folder = None;
    target.target_folder = Some(dest.clone());
    let scoped_config = export_as::scoped_export_config(config_dir, &dest);
    match export_mod_full_progress(
        &mut target,
        game_dir,
        &scoped_config,
        options,
        Some(prefiles),
        progress,
    ) {
        Ok(outcome) => Ok(MergedFolderExport { dest, outcome }),
        Err(e)
            if std::fs::read_dir(&dest).is_ok_and(|mut entries| entries.next().is_some()) =>
        {
            Err(Error::msg(format!(
                "{e} (partial merged folder left at {}; delete it or pick another output folder to retry)",
                dest.display()
            )))
        }
        Err(e) => Err(e),
    }
}

/// Validate a merged mod *before* it is exported anywhere:
/// export it through the exact merge pipeline into a
/// scratch folder under the config dir, run the folder
/// checker over what export actually produced, delete the
/// scratch, and return the report. Nothing is installed
/// and no chosen output folder is touched; the cost is one
/// throwaway export's disk writes. The report's `mod_dir`
/// names the (deleted) scratch folder — findings carry
/// mod-relative locations, which is what callers show.
pub fn validate_merged_output(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    prefiles: MergePrefiles<'_>,
    options: ExportOptions,
) -> Result<crate::validate::ValidationReport> {
    let scratch = config_dir.join("merge-validate").join(format!(
        "{}-{}",
        std::process::id(),
        crate::util::random_string(12)
    ));
    let result = export_merged_to_folder(
        mod_data,
        game_dir,
        &scratch.join("config"),
        &scratch,
        prefiles,
        options,
    )
    .and_then(|exported| crate::validate::validate_mod_folder(&exported.dest));
    // Best effort: a locked scratch file must not turn a
    // finished check into a failure. What remains is one
    // clearly named folder under the config dir.
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

/// The exported-paks record: one slash-relative pak path
/// per line under the config dir, so a later export can
/// prune paks it wrote before but no longer writes.
fn exported_paks_record(config_dir: &Path, mod_id: &str) -> PathBuf {
    config_dir
        .join("exported-paks")
        .join(format!("{mod_id}.txt"))
}

fn read_exported_paks_record(record: &Path) -> Vec<String> {
    std::fs::read_to_string(record)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Pak paths as record lines (slash-relative to the mod
/// folder; anything outside it is not recordable).
fn record_lines(paks: &[PathBuf], folder: &Path) -> Vec<String> {
    paks.iter()
        .filter_map(|p| crate::util::rel_slash(p, folder))
        .collect()
}

/// Split exported Data paks over `limit` bytes into
/// `<stem>-part<N>.pak` parts. Entries keep a
/// deterministic order (inner name, case-insensitive then
/// exact) and greedy-pack by uncompressed size plus a
/// per-entry overhead estimate, so parts stay at or under
/// the limit conservatively; a single entry larger than
/// the limit ships alone in its part with a named warning
/// (it cannot be split further), as does a part that
/// still compresses over the limit. The manifest is
/// untouched (it never listed paks); the game opens Data
/// paks lexicographically, which is part order because
/// the index is zero-padded when there are 10+ parts.
/// Localisation paks never split. A part destination that
/// exists but was not exported by ModForge last time is
/// never clobbered: that pak stays unsplit, warned.
pub(super) fn split_oversize_data_paks(
    mod_data: &ModData,
    folder: &Path,
    config_dir: &Path,
    limit: u64,
    exported: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let previous = read_exported_paks_record(&exported_paks_record(config_dir, &mod_data.id));
    let previous_lower: Vec<String> = previous.iter().map(|r| r.to_ascii_lowercase()).collect();
    let mut out: Vec<PathBuf> = Vec::new();
    for pak in exported.drain(..) {
        let is_data = pak
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n.eq_ignore_ascii_case("Data"));
        let size = std::fs::metadata(&pak).map_or(0, |m| m.len());
        if !is_data || size <= limit {
            out.push(pak);
            continue;
        }
        let mut entries: Vec<(String, Vec<u8>)> = read_entries(&pak)?
            .into_iter()
            .map(|e| (e.name, e.data))
            .collect();
        entries.sort_by(|a, b| {
            a.0.to_ascii_lowercase()
                .cmp(&b.0.to_ascii_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        // Greedy parts by estimated stored size.
        let mut parts: Vec<Vec<(String, Vec<u8>)>> = Vec::new();
        let mut current: Vec<(String, Vec<u8>)> = Vec::new();
        let mut current_size: u64 = 0;
        for (name, data) in entries {
            let entry_size = data.len() as u64 + 128;
            if entry_size > limit {
                warnings.push(format!(
                    "entry {name} is {} bytes, over the {limit}-byte pak split limit; it ships alone in its part",
                    data.len()
                ));
            }
            if !current.is_empty() && current_size + entry_size > limit {
                parts.push(std::mem::take(&mut current));
                current_size = 0;
            }
            current_size += entry_size;
            current.push((name, data));
        }
        if !current.is_empty() {
            parts.push(current);
        }
        if parts.len() < 2 {
            // Compressed over, estimated under (stored
            // media): splitting would not shrink it.
            warnings.push(format!(
                "{} is {size} bytes, over the {limit}-byte split limit, but its entries pack into one part; left unsplit",
                pak.display()
            ));
            out.push(pak);
            continue;
        }
        let stem = pak
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let width = if parts.len() >= 10 { 2 } else { 1 };
        let dests: Vec<PathBuf> = (0..parts.len())
            .map(|i| pak.with_file_name(format!("{stem}-part{i:0width$}.pak")))
            .collect();
        let clobber = dests.iter().find(|dest| {
            dest.exists()
                && !previous_lower.contains(
                    &crate::util::rel_slash(dest, folder)
                        .unwrap_or_default()
                        .to_ascii_lowercase(),
                )
                && !same_path(dest, &pak)
        });
        if let Some(dest) = clobber {
            warnings.push(format!(
                "{} not split: {} already exists and was not exported by ModForge last time; refusing to overwrite it",
                pak.display(),
                dest.display()
            ));
            out.push(pak);
            continue;
        }
        for (dest, part) in dests.iter().zip(&parts) {
            write_pak(dest, part)?;
            let part_size = std::fs::metadata(dest).map_or(0, |m| m.len());
            if part_size > limit {
                warnings.push(format!(
                    "split part {} is {part_size} bytes, still over the {limit}-byte limit (incompressible entries)",
                    dest.display()
                ));
            }
        }
        std::fs::remove_file(&pak)?;
        warnings.push(format!(
            "{} split into {} parts ({}-part0.pak ...)",
            pak.display(),
            dests.len(),
            stem
        ));
        out.extend(dests);
    }
    *exported = out;
    Ok(())
}

/// Paks `ModForge` itself exported last time but not this time are stale
/// (their content was removed from the mod) and would keep loading in
/// game. Only previously-recorded paks are pruned, never user-placed ones.
pub(super) fn prune_stale_exported_paks(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    single_data_pak: bool,
    exported: &[PathBuf],
) -> Result<()> {
    let record = exported_paks_record(config_dir, &mod_data.id);
    let previous = read_exported_paks_record(&record);
    let folder = mod_data.folder_in(game_dir);
    let mut current = record_lines(exported, &folder);
    current.sort();
    current.dedup();
    for rel in &previous {
        if current.contains(rel) {
            continue;
        }
        // The record is just a text file: a crafted one (shared or
        // restored config, hand edit) must not turn pruning into
        // arbitrary file deletion. Only a validated .pak inside
        // this mod's folder is ever removed; anything else in the
        // record is ignored, not acted on.
        let Some(target) = stale_export_target(&folder, rel) else {
            continue;
        };
        // Single-Data-pak: a recorded Data pak the single
        // pak replaces prunes whole — its unrepresented
        // entries already carried into the single pak, and
        // rescuing it would resurrect a second Data pak.
        if single_data_pak && rel.replace('\\', "/").to_lowercase().starts_with("data/") {
            match std::fs::remove_file(&target) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            continue;
        }
        // No-loss: a stale pak still holding unrepresented
        // entries (the user deleted the last item, but the
        // pak also carries textures/scripts) is rewritten
        // without the represented entries and stays recorded,
        // never deleted whole.
        if let Some((total, keep)) = stale_pak_rescue(mod_data, rel, &target) {
            if keep.len() < total {
                write_pak(&target, &keep)?;
            }
            current.push(rel.clone());
            continue;
        }
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Atomic + surfaced: a silently lost record means stale paks
    // are never pruned again, so the user must hear about it.
    crate::util::write_atomic(&record, current.join("\n").as_bytes())
}

/// Union `exported` into the exported-paks record without pruning
/// (failed-export path: record what was written so a later export
/// can prune it; never delete previous good paks on failure).
fn record_exported_paks(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    exported: &[PathBuf],
) -> Result<()> {
    let record = exported_paks_record(config_dir, &mod_data.id);
    let folder = mod_data.folder_in(game_dir);
    let mut current = read_exported_paks_record(&record);
    for rel in record_lines(exported, &folder) {
        if !current.contains(&rel) {
            current.push(rel);
        }
    }
    crate::util::write_atomic(&record, current.join("\n").as_bytes())
}

/// Single-Data-pak prune: delete every other top-level
/// Data pak whose entries all landed in the single pak
/// (by name: regenerated/carried/packed entries are there;
/// content may differ where the model regenerated it). A
/// pak holding an entry that did not land — or unreadable
/// — is kept with a warning, never silently dropped; the
/// post-export verify then reports the extra pak.
fn prune_single_data_paks(
    mod_data: &ModData,
    game_dir: &str,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let folder = mod_data.folder_in(game_dir);
    let dest = single_data_dest(mod_data, game_dir);
    let landed: HashSet<String> = existing_pak(&dest)
        .and_then(|pak| crate::pak::entry_index(&pak).ok())
        .map(|entries| {
            entries
                .iter()
                .map(|(name, _)| canonical_inner_path(name).to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    for dir in child_dirs_ci(&folder, "Data") {
        for pak in pak_files_in(&dir) {
            if same_path(&pak, &dest) {
                continue;
            }
            let missing = match crate::pak::entry_index(&pak) {
                Ok(entries) => entries
                    .iter()
                    .map(|(name, _)| canonical_inner_path(name))
                    .find(|name| !landed.contains(&name.to_lowercase())),
                Err(e) => {
                    warnings.push(format!(
                        "single-Data-pak export kept unreadable pak {} ({e}); remove or fix it for the Workshop form",
                        pak.display()
                    ));
                    continue;
                }
            };
            match missing {
                None => std::fs::remove_file(&pak)?,
                Some(entry) => warnings.push(format!(
                    "single-Data-pak export kept {}: entry {entry} did not land in {} (not represented by the model and not carried); merge or remove it manually for the Workshop form",
                    pak.display(),
                    dest.display()
                )),
            }
        }
    }
    Ok(())
}

/// Unrepresented entries of a stale pak, when it has any:
/// `(total entries, entries to keep)`. `None` when the pak is
/// unreadable, outside `Data/`/`Localization/`, or holds only
/// represented entries (safe to prune).
fn stale_pak_rescue(mod_data: &ModData, rel: &str, target: &Path) -> Option<(usize, PakEntries)> {
    let rel_lower = rel.replace('\\', "/").to_lowercase();
    let in_data = rel_lower.starts_with("data/");
    let in_local = rel_lower.starts_with("localization/");
    if !in_data && !in_local {
        return None;
    }
    let entries = read_entries(target).ok()?;
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let origins = represented_origins(mod_data, &stem);
    let mut seen: HashSet<String> = HashSet::new();
    let mut keep = Vec::new();
    for entry in &entries {
        let name = if in_data {
            renamed_entry_name(&entry.name, &mod_data.id, &renamed_stems(mod_data))
        } else {
            canonical_inner_path(&entry.name)
        };
        let represented = if in_data {
            represented_data_entry(&name, &entry.data, &origins, &stem)
        } else {
            represented_loc_entry(mod_data, None, &name, &entry.data)
                || (name
                    .get(.."dialog/".len())
                    .is_some_and(|p| p.eq_ignore_ascii_case("dialog/"))
                    && crate::util::ends_with_ignore_case(&name, ".ogg"))
        };
        if !represented && seen.insert(name.to_lowercase()) {
            keep.push((name, entry.data.clone()));
        }
    }
    (!keep.is_empty()).then_some((entries.len(), keep))
}

/// Resolve one previous-export record line to a deletable path, or
/// `None` when it is not exactly what export itself records: a
/// relative `.pak` path inside `folder`. Absolute paths, drive
/// letters, `..`, non-pak files, directories, and paths escaping
/// through a symlinked directory are all rejected.
fn stale_export_target(folder: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim();
    if rel.is_empty()
        || rel.starts_with(['/', '\\'])
        || rel.as_bytes().get(1) == Some(&b':')
        || !crate::util::ends_with_ignore_case(rel, ".pak")
    {
        return None;
    }
    let target = safe_join(folder, rel)?;
    if let Ok(meta) = target.symlink_metadata() {
        if meta.is_dir() {
            return None;
        }
        // Lexical containment is not enough if a directory inside
        // the mod folder is a symlink pointing out of it.
        let folder_real = folder.canonicalize().ok()?;
        let parent_real = target.parent()?.canonicalize().ok()?;
        if !parent_real.starts_with(&folder_real) {
            return None;
        }
    }
    Some(target)
}

/// Localization paks whose on-disk content already matches
/// the model and which have no loose source folder: export
/// preserves them byte-for-byte (other entries, extra cells,
/// comments, row order) instead of regenerating.
fn preserved_localization(mod_data: &ModData, game_dir: &str) -> Vec<(Language, PathBuf)> {
    let local = mod_data.local_dir_in(game_dir);
    let mut preserved = Vec::new();
    for (lang, entries) in mod_data.localizations.iter().filter(|(_, e)| !e.is_empty()) {
        if !lang_xml_folders(std::slice::from_ref(&local), *lang).is_empty() {
            continue;
        }
        // Case-variant duplicate language paks consolidate
        // into the canonical spelling instead of preserving
        // one and shadowing the other.
        if crate::localization::loc_paks(&mod_data.folder_in(game_dir), *lang).len() > 1 {
            continue;
        }
        let dest = local.join(format!("{}_xml.pak", lang.pak_stem()));
        let Some(existing) = existing_pak(&dest) else {
            continue;
        };
        let Ok(pak_entries) = read_entries(&existing) else {
            continue;
        };
        if has_duplicate_keys(pak_entries.iter().map(|e| e.data.as_slice())) {
            // Same keys in several files: regenerate once
            // instead of preserving the duplication.
            continue;
        }
        let union: std::collections::BTreeMap<String, String> = merge_table_entries(
            pak_entries
                .iter()
                .map(|entry| (entry.name.as_str(), entry.data.as_slice())),
        )
        .into_iter()
        .collect();
        let model: std::collections::BTreeMap<_, _> = entries.iter().collect();
        let model: std::collections::BTreeMap<String, String> = model
            .into_iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if union == model {
            preserved.push((*lang, existing));
        }
    }
    preserved
}

fn write_mod_localization(
    mod_data: &ModData,
    game_dir: &str,
    localization: &[LocSource],
) -> Result<()> {
    let local = mod_data.local_dir_in(game_dir);
    for loc in localization.iter().filter(|l| l.preserved.is_none()) {
        let lang = &loc.lang;
        let Some(entries) = mod_data.localizations.get(lang).filter(|e| !e.is_empty()) else {
            continue;
        };
        let dir = lang_xml_folders(std::slice::from_ref(&local), *lang)
            .into_iter()
            .next()
            .unwrap_or_else(|| local.join(format!("{}_xml", lang.pak_stem())));
        // One file, items-style name: writing the
        // `<language>_xml__<modid>.xml` twin as well
        // duplicated every key in the pak.
        let out = dir.join(format!("text__{}.xml", mod_data.id));
        // Stage 4: a single-source backing patches only
        // edited rows into the source table (comments,
        // row order, unused cells survive); anything else
        // regenerates the canonical sorted table.
        match mod_data
            .localization_trivia
            .get(lang)
            .and_then(|trivia| render_table_trivia(trivia, entries))
        {
            Some(bytes) => crate::util::write_atomic(&out, &bytes)?,
            None => write_table(entries, &out)?,
        }
    }
    Ok(())
}

fn create_mod_paks(
    mod_data: &ModData,
    game_dir: &str,
    sources: &ExportSources,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    if sources.single_data_pak {
        return create_single_data_pak(mod_data, game_dir, exported);
    }
    let stage_root = mod_data.staging_in(game_dir);
    // Staging is ModForge-owned: a symlinked stage dir is never a
    // legitimate setup, and packing through it would pull outside
    // files into the pak. Plain dirs only.
    let stage_dirs: Vec<PathBuf> = sorted_dir_entries(&stage_root)
        .into_iter()
        .filter(|p| is_plain_dir(p))
        .collect();
    for stage_dir in stage_dirs {
        let entries = folder_entries(&stage_dir, |_| true)?;
        if entries.is_empty() {
            continue;
        }
        let stem = os_string(stage_dir.file_name());
        let dest = mod_data.data_dir_in(game_dir).join(format!("{stem}.pak"));
        let origins = represented_origins(mod_data, &stem);
        let mut source_paks = source_paks_for(mod_data, game_dir, "Data", &stem);
        // Renamed-away old-identity paks fold into
        // `<modid>.pak`: carry their unrepresented entries
        // here (source and destination copies alike), the
        // destination old pak prunes afterwards.
        let mut memory = memory_entries(mod_data, "Data", Some(&stem));
        if stem.eq_ignore_ascii_case(&sanitize_stem(&mod_data.id)) {
            for old in &sources.renamed_stems {
                for pak in source_paks_for(mod_data, game_dir, "Data", old) {
                    if !source_paks.iter().any(|p| same_path(p, &pak)) {
                        source_paks.push(pak);
                    }
                }
                memory.extend(memory_entries(mod_data, "Data", Some(old)));
            }
            for pak in &sources.renamed_away_paks {
                if !source_paks.iter().any(|p| same_path(p, pak)) {
                    source_paks.push(pak.clone());
                }
            }
        }
        let dest = write_pak_carrying(
            &dest,
            entries,
            &|name, data| represented_data_entry(name, data, &origins, &stem),
            &source_paks,
            &memory,
            &mod_data.id,
            &sources.renamed_stems,
        )?;
        exported.push(dest);
    }
    // Best-effort staging cleanup; a leftover stage dir is cleared
    // at the start of the next export.
    let _ = delete_recursively(&stage_root);
    Ok(())
}

/// Any file under `dir` (recursive) matching `pred`.
fn any_file(dir: &Path, pred: impl Fn(&Path) -> bool) -> bool {
    let mut files = Vec::new();
    crate::pak::collect_files(dir, &mut files);
    files.iter().any(|f| pred(f))
}

/// Single-Data-pak staged phase: every staging stem's
/// entries into `Data/<modid>.pak`, carrying unrepresented
/// entries from every existing Data pak (per-pak stem
/// represented checks, alphabetical load order, staged
/// entries win). Loose/carried phases merge into the same
/// destination afterwards.
fn create_single_data_pak(
    mod_data: &ModData,
    game_dir: &str,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    let stage_root = mod_data.staging_in(game_dir);
    let mut entries: PakEntries = Vec::new();
    for stage_dir in sorted_dir_entries(&stage_root)
        .into_iter()
        .filter(|p| is_plain_dir(p))
    {
        entries.extend(folder_entries(&stage_dir, |_| true)?);
    }
    let _ = delete_recursively(&stage_root);
    if entries.is_empty() {
        // Loose/carried phases write the single pak.
        return Ok(());
    }
    let dest = single_data_dest(mod_data, game_dir);
    let entries = dedupe_entries(entries, &dest)?;
    let overriding: Vec<String> = entries.iter().map(|(n, _)| n.clone()).collect();
    let origins = represented_origins_all(mod_data);
    let mut combined: PakEntries = Vec::new();
    for pak in all_data_paks(mod_data, game_dir) {
        let stem = pak
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let carried = carried_entries_from(
            &[pak],
            &overriding,
            &|name, data| represented_data_entry(name, data, &origins, &stem),
            &mod_data.id,
            &renamed_stems(mod_data),
        )?;
        combined = merge_entries_later_wins(vec![combined, carried]);
    }
    combined.extend(entries);
    let combined = dedupe_entries(combined, &dest)?;
    let existing = existing_pak(&dest);
    write_pak(&dest, &combined)?;
    if let Some(existing) = existing
        && !same_path(&existing, &dest)
    {
        std::fs::remove_file(&existing)?;
    }
    exported.push(dest);
    Ok(())
}

fn pack_localization(
    mod_data: &ModData,
    game_dir: &str,
    localization: &[LocSource],
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    let local = mod_data.local_dir_in(game_dir);
    // only languages this mod actually has entries for (the
    // shared discovery); other Localization/<Lang>_xml
    // folders may be the user's own sources
    for loc in localization.iter().filter(|l| l.preserved.is_none()) {
        let lang = loc.lang;
        // Source loose folders too (import/Export-as), every
        // casing variant: their unrepresented entries pack,
        // represented ones were sidelined as loose conflicts
        // in discovery. Destination folders last: the
        // generated table wins.
        let source = source_folder(mod_data, game_dir);
        let dest_folders = lang_xml_folders(std::slice::from_ref(&local), lang);
        let mut folders: Vec<PathBuf> = Vec::new();
        for folder in lang_xml_folders(&child_dirs_ci(&source, "Localization"), lang) {
            if !dest_folders.iter().any(|f| same_path(f, &folder))
                && !folders.iter().any(|f| same_path(f, &folder))
            {
                folders.push(folder);
            }
        }
        folders.extend(dest_folders.iter().cloned());
        if !folders.is_empty() || !loc.held.is_empty() {
            // Loose duplicates of the model (hand-named table
            // beside the generated one) stay loose, not packed
            // as a second copy of every key. Destination
            // staging folder last: the generated table wins.
            let generated = format!("text__{}.xml", mod_data.id);
            let mut lists = Vec::new();
            if !loc.held.is_empty() {
                // Held loose tables first: destination
                // staging (generated) still wins, exactly
                // like a source loose folder.
                let generated = format!("text__{}.xml", mod_data.id);
                lists.push(
                    loc.held
                        .iter()
                        .filter(|(name, data)| {
                            name.rsplit('/')
                                .next()
                                .unwrap_or(name)
                                .eq_ignore_ascii_case(&generated)
                                || !represented_loc_entry(mod_data, Some(lang), name, data)
                        })
                        .map(|(name, data)| (canonical_inner_path(name), data.to_vec()))
                        .collect::<PakEntries>(),
                );
            }
            for folder in &folders {
                lists.push(
                    folder_entries(folder, |_| true)?
                        .into_iter()
                        .filter(|(name, data)| {
                            name.rsplit('/')
                                .next()
                                .unwrap_or(name)
                                .eq_ignore_ascii_case(&generated)
                                || !represented_loc_entry(mod_data, Some(lang), name, data)
                        })
                        .collect::<PakEntries>(),
                );
            }
            let entries = merge_entries_later_wins(lists);
            let dest = loc.dest.clone();
            // Other entries in destination/source paks carry
            // forward; only generated tables regenerate.
            let stem = dest
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Alias-spelled language paks carry too
            // (`chinese_simplified_xml.pak` consolidates
            // into the canonical `Chineses_xml.pak`).
            let mut source_paks = source_paks_for(mod_data, game_dir, "Localization", &stem);
            for pak in crate::localization::loc_paks(&source, lang)
                .into_iter()
                .chain(crate::localization::loc_paks(
                    &mod_data.folder_in(game_dir),
                    lang,
                ))
            {
                if !source_paks.iter().any(|p| same_path(p, &pak)) {
                    source_paks.push(pak);
                }
            }
            let dest = write_pak_carrying(
                &dest,
                entries,
                &|name, data| represented_loc_entry(mod_data, Some(lang), name, data),
                &source_paks,
                &memory_entries(mod_data, "Localization", Some(&stem)),
                &mod_data.id,
                &[],
            )?;
            exported.push(dest);
            // Remove only the generated tables; user files in the
            // folder (notes, extra XML) keep their loose copy.
            // A symlinked folder (deliberate dev setup) is packed
            // but never touched.
            for folder in &dest_folders {
                if !is_plain_dir(folder) {
                    continue;
                }
                let generated_names = [
                    format!("text__{}.xml", mod_data.id),
                    format!(
                        "{}_xml__{}.xml",
                        lang.pak_stem().to_lowercase(),
                        mod_data.id
                    ),
                ];
                if let Ok(rd) = std::fs::read_dir(folder) {
                    for entry in rd.filter_map(|e| e.ok().map(|e| e.path())) {
                        if entry.file_name().is_some_and(|n| {
                            generated_names
                                .iter()
                                .any(|g| n.to_string_lossy().eq_ignore_ascii_case(g))
                        }) {
                            let _ = std::fs::remove_file(&entry);
                        }
                    }
                }
                let _ = std::fs::remove_dir(folder);
            }
        }
    }
    Ok(())
}

/// Voiceover sources: `Localization/<Language>/Dialog/`
/// (folder names matched case-insensitively), or a bare
/// `Localization/Dialog/` which packs as English.
fn voiceover_sources(local: &Path) -> Vec<(Language, PathBuf)> {
    let mut sources: Vec<(Language, PathBuf)> = Vec::new();
    let bare = existing_child_ci(local, "Dialog");
    if bare.is_dir() {
        sources.push((Language::ENGLISH, bare));
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(local)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    for path in dirs {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(lang) = Language::from_any(&name) {
            let dialog = existing_child_ci(&path, "Dialog");
            if dialog.is_dir() {
                sources.push((lang, dialog));
            }
        }
    }
    sources
}

/// Official-tool parity: voiceover `.ogg` files pack into
/// `Localization/<Language>.pak` (text goes to `<Language>_xml.pak`).
/// Packed entries with no loose counterpart (other voice
/// lines, non-ogg files) carry forward instead of being lost.
fn pack_voiceovers(
    mod_data: &ModData,
    game_dir: &str,
    voiceovers: &[VoiceSource],
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    for voice in voiceovers {
        // All folders for the language in one write (bare
        // Dialog/ + <Language>/Dialog/): identical duplicates
        // dedupe, differing ones already failed the collision
        // check before any pak was written.
        let mut entries: PakEntries = voice
            .held
            .iter()
            .map(|(inner, bytes)| {
                (
                    canonical_inner_path(&format!("Dialog/{inner}")),
                    bytes.to_vec(),
                )
            })
            .collect();
        for dialog in &voice.dialogs {
            entries.extend(folder_entries(dialog, |rel| {
                crate::util::ends_with_ignore_case(rel, ".ogg")
            })?);
        }
        if entries.is_empty() {
            continue;
        }
        // Held entries already carry the Dialog/ prefix;
        // disk folder entries get it here.
        for (name, _) in entries.iter_mut().skip(voice.held.len()) {
            *name = canonical_inner_path(&format!("Dialog/{name}"));
        }
        let source_paks =
            source_paks_for(mod_data, game_dir, "Localization", voice.lang.pak_stem());
        exported.push(write_pak_carrying(
            &voice.dest,
            entries,
            &|_, _| false,
            &source_paks,
            &memory_entries(mod_data, "Localization", Some(voice.lang.pak_stem())),
            &mod_data.id,
            &[],
        )?);
    }
    Ok(())
}

/// Loose files under the mod's `Data/` pack into `Data/data.pak`
/// (existing paks/staging left alone). Table XML under
/// `Libs/Tables` packs too. A 0-byte `.tbl` shadow is generated
/// beside patch-table XML only: beside a vanilla-named table it
/// crashes startup on game 1.5.6 (verified 2026-12-17 with
/// `perk2perk_exclusivity` — the loader picks the empty `.tbl`
/// over the XML and the database load fails, no XML fallback),
/// so vanilla-named table XML packs XML-only and a loose
/// vanilla-named 0-byte `.tbl` is left out of the pak entirely.
/// Non-empty loose `.tbl` stays excluded so real binary tables
/// never pack by accident.
fn loose_data_included(data: &Path, rel: &str) -> bool {
    loose_data_included_size(rel, std::fs::metadata(data.join(rel)).ok().map(|m| m.len()))
}

/// [`loose_data_included`] with the file size known (held
/// bytes): the 0-byte patch-`.tbl` rule needs it.
fn loose_data_included_size(rel: &str, size: Option<u64>) -> bool {
    let starts_ci = |prefix: &str| {
        rel.get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    };
    if is_stage_inner(rel) || crate::util::ends_with_ignore_case(rel, ".pak") {
        return false;
    }
    if starts_ci("libs/tables/") {
        return crate::util::ends_with_ignore_case(rel, ".xml")
            || (crate::util::ends_with_ignore_case(rel, ".tbl")
                && is_patch_table_name(rel)
                && size == Some(0));
    }
    true
}

fn pack_loose_data(
    mod_data: &ModData,
    game_dir: &str,
    sources: &ExportSources,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    let data = mod_data.data_dir_in(game_dir);
    let (dest, files) = match &sources.loose {
        LooseData::None => return Ok(()),
        LooseData::Pack { dest, files } => (dest.clone(), files),
    };
    // Collect entries ourselves so each loose patch-table XML
    // gets its 0-byte .tbl shadow generated into the pak (unless
    // the mod already ships one). Vanilla-named table XML gets
    // no shadow: it crashes startup (see loose_data_included).
    // File list from the shared discovery (one walk total).
    // Carry entries packed by an earlier export (their loose
    // sources are gone); new loose files override by path.
    // An unreadable existing pak is an error, not a silent
    // overwrite (carried_entries).
    let loose_names: Vec<String> = files
        .iter()
        .filter_map(|loose_file| {
            let rel = loose_file.rel();
            loose_file
                .included(&rel)
                .then(|| renamed_entry_name(&rel, &mod_data.id, &sources.renamed_stems))
        })
        .collect();
    // Destination data.pak first, source data.pak last
    // (source wins): entries packed by an earlier export
    // carry into the generated pak.
    let existing = existing_pak(&dest);
    let mut paks: Vec<PathBuf> = Vec::new();
    if sources.single_data_pak {
        // Source data.pak first, the staged single pak
        // last: regenerated entries win over carried ones.
        for pak in source_paks_for(mod_data, game_dir, "Data", "data") {
            if !paks.iter().any(|p| same_path(p, &pak)) {
                paks.push(pak);
            }
        }
        if let Some(existing) = &existing
            && !paks.iter().any(|p| same_path(p, existing))
        {
            paks.push(existing.clone());
        }
    } else {
        if let Some(existing) = &existing {
            paks.push(existing.clone());
        }
        // Both loose-pak names: entries packed under the
        // other name by an earlier export carry into the
        // current one (option toggled since).
        for stem in [
            loose_pak_stem(&mod_data.id, !sources.loose_overrides_last),
            loose_pak_stem(&mod_data.id, sources.loose_overrides_last),
        ] {
            for pak in source_paks_for(mod_data, game_dir, "Data", &stem) {
                if !paks.iter().any(|p| same_path(p, &pak)) {
                    paks.push(pak);
                }
            }
        }
    }
    let disk = carried_entries_from(
        &paks,
        &loose_names,
        &|_, _| false,
        &mod_data.id,
        &sources.renamed_stems,
    )?;
    let held_entries: Vec<&CarriedEntry> = [
        loose_pak_stem(&mod_data.id, !sources.loose_overrides_last),
        loose_pak_stem(&mod_data.id, sources.loose_overrides_last),
    ]
    .iter()
    .flat_map(|stem| memory_entries(mod_data, "Data", Some(stem)))
    .collect();
    let held = memory_pak_entries(
        &held_entries,
        &loose_names,
        &|_| false,
        &mod_data.id,
        &sources.renamed_stems,
    );
    let mut entries = merge_entries_later_wins(vec![held, disk]);
    for loose_file in files {
        let rel = loose_file.rel();
        if loose_file.included(&rel) {
            entries.push((
                renamed_entry_name(&rel, &mod_data.id, &sources.renamed_stems),
                match &loose_file.held {
                    Some(bytes) => bytes.to_vec(),
                    None => std::fs::read(&loose_file.file)?,
                },
            ));
        }
    }
    // Set, not Vec: the .tbl probe below is one lookup per patch
    // table against every entry name (was O(tables x entries)).
    let existing_names: HashSet<String> = entries.iter().map(|(n, _)| n.to_lowercase()).collect();
    let table_xmls: Vec<String> = entries
        .iter()
        .filter(|(n, _)| {
            n.get(.."libs/tables/".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("libs/tables/"))
                && crate::util::ends_with_ignore_case(n, ".xml")
                && is_patch_table_name(n)
        })
        .map(|(n, _)| n.clone())
        .collect();
    entries.extend(
        table_xmls
            .iter()
            .map(|n| format!("{}.tbl", &n[..n.len() - 4]))
            .filter(|tbl| !existing_names.contains(&tbl.to_lowercase()))
            .map(|tbl| (tbl, Vec::new())),
    );
    let entries = dedupe_entries(entries, &dest)?;
    write_pak(&dest, &entries)?;
    if let Some(existing) = &existing
        && !same_path(existing, &dest)
    {
        std::fs::remove_file(existing)?;
    }
    // Packed loose sources are removed (like localization
    // staging): the pak is the copy now, leaving both duplicates
    // every DDS/script in the folder. Only files that went into
    // the pak; excluded files (binary .tbl etc.) stay.
    for loose_file in files {
        if !loose_file.remove_after {
            continue;
        }
        let rel = loose_file.rel();
        if loose_file.held.is_none() && loose_file.included(&rel) {
            let _ = std::fs::remove_file(&loose_file.file);
        }
    }
    prune_empty_dirs(&data);
    exported.push(dest);
    Ok(())
}

/// Loose patch .tbl files left in the destination Data
/// tree (non-empty binary tables export does not pack)
/// rename onto the current modid, like carried entries:
/// under a source suffix they are inert. Identical
/// destination copy dedupes (old name removed); differing
/// copy stays and warns — never overwritten silently.
fn rename_loose_patch_tbls(mod_data: &ModData, folder: &Path, warnings: &mut Vec<String>) {
    for dir in child_dirs_ci(folder, "Data") {
        let mut files = Vec::new();
        crate::pak::collect_files(&dir, &mut files);
        files.sort();
        for file in files {
            let Ok(rel) = file.strip_prefix(&dir) else {
                continue;
            };
            let rel_s = crate::util::slash_path(rel);
            let Some(new_rel) = patch_tbl_renamed(&rel_s, &mod_data.id) else {
                continue;
            };
            let target = dir.join(&new_rel);
            if target.exists() {
                if hash_file(&target).ok() == hash_file(&file).ok() {
                    let _ = std::fs::remove_file(&file);
                } else {
                    warnings.push(format!(
                        "loose patch .tbl {rel_s} was not renamed to {new_rel}: a different file already exists there"
                    ));
                }
                continue;
            }
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = std::fs::rename(&file, &target) {
                warnings.push(format!(
                    "loose patch .tbl {rel_s} could not be renamed to {new_rel}: {e}"
                ));
            }
        }
    }
}

/// Generate carried paks: unrepresented entries from
/// destination/source paks, represented entries dropped
/// (regenerated by their own phase or deleted from the
/// model). An in-place pak already holding exactly those
/// entries stays byte-identical — export still records
/// and plans it, so the Lua/XML are visibly exported —
/// while a fresh destination gets a newly generated pak,
/// never a tree copy of the source file.
fn pack_carried_paks(
    mod_data: &ModData,
    sources: &ExportSources,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    for carried in &sources.carried {
        // Memory first, disk sources later winning a
        // differing duplicate: disk is authoritative when
        // present, memory fills what deletion took.
        let memory_refs: Vec<&CarriedEntry> = carried.memory.iter().collect();
        let mut entries: PakEntries = memory_pak_entries(
            &memory_refs,
            &[],
            &|entry| {
                let origin_stem = entry.origin_stem().unwrap_or("data");
                match carried.kind {
                    CarriedKind::Data => represented_data_entry(
                        &canonical_inner_path(entry.inner()),
                        &entry.data,
                        &represented_origins(mod_data, origin_stem),
                        origin_stem,
                    ),
                    CarriedKind::Localization => {
                        represented_loc_entry(mod_data, None, entry.inner(), &entry.data)
                    }
                }
            },
            &mod_data.id,
            &sources.renamed_stems,
        );
        // Per-source stem represented checks, later sources
        // winning a differing duplicate (destination first,
        // source last in discovery order).
        for source in &carried.sources {
            let origins = represented_origins(mod_data, &source.stem);
            let represented = |name: &str, data: &[u8]| match carried.kind {
                CarriedKind::Data => represented_data_entry(name, data, &origins, &source.stem),
                CarriedKind::Localization => represented_loc_entry(mod_data, None, name, data),
            };
            let carried_entries = carried_entries_from(
                std::slice::from_ref(&source.pak),
                &[],
                &represented,
                &mod_data.id,
                &sources.renamed_stems,
            )?;
            entries = merge_entries_later_wins(vec![entries, carried_entries]);
        }
        if entries.is_empty() {
            continue;
        }
        // Single-Data-pak: staged/loose phases may already
        // have written the destination; their generated
        // entries win over carried duplicates.
        let dest_already_exported = exported.iter().any(|p| same_path(p, &carried.dest));
        if dest_already_exported && let Some(existing) = existing_pak(&carried.dest) {
            let existing_entries: PakEntries = read_entries(&existing)?
                .into_iter()
                .map(|e| (canonical_inner_path(&e.name), e.data))
                .collect();
            entries = merge_entries_later_wins(vec![entries, existing_entries]);
        }
        let in_place_unchanged = !dest_already_exported
            && carried.sources.len() == 1
            && same_path(&carried.sources[0].pak, &carried.dest)
            && read_entries(&carried.dest).is_ok_and(|existing| {
                let mut existing: PakEntries = existing
                    .into_iter()
                    .map(|e| (canonical_inner_path(&e.name), e.data))
                    .collect();
                let mut generated = entries.clone();
                existing.sort();
                generated.sort();
                existing == generated
            });
        if !in_place_unchanged {
            write_pak(&carried.dest, &entries)?;
            // Case-variant destination pak merged into the
            // canonical one: remove the old spelling when it
            // lives in the destination folder (source folder
            // files are never touched). Single-Data-pak:
            // other Data source paks in the destination are
            // pruned by prune_single_data_paks instead,
            // which verifies every entry landed first.
            if !sources.single_data_pak {
                let dest_folder = carried
                    .dest
                    .parent()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                for source in &carried.sources {
                    if !same_path(&source.pak, &carried.dest)
                        && dest_folder.as_ref().is_some_and(|folder| {
                            source
                                .pak
                                .parent()
                                .and_then(|p| p.parent())
                                .is_some_and(|parent| same_path(parent, folder))
                        })
                    {
                        let _ = std::fs::remove_file(&source.pak);
                    }
                }
            }
        }
        exported.push(carried.dest.clone());
    }
    Ok(())
}

mod export_as;

use export_as::{
    carry_nonloadable_loose, generated_inners, prune_empty_dirs, prune_empty_export_dirs,
    unique_sibling,
};
pub use export_as::{export_as_plan, export_as_plan_with_options, export_mod_as};
