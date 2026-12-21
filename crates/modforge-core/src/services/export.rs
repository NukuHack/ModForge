use super::items::sorted_dir_entries;
use crate::error::{Error, Result};
use crate::language::Language;
use crate::localization::{has_duplicate_keys, merge_table_entries, parse_table, write_table};
use crate::model::ModData;
use crate::mods::{
    bump_version, export_backup, pak_fingerprint, starting_inventory_read,
    starting_inventory_write_table,
};
use crate::pak::{delete_recursively, is_plain_dir, read_entries, safe_join, write_pak};
use crate::paths::{
    canonical_inner_path, child_dirs_ci, existing_child_ci, is_stage_inner, is_stage_rel,
};
use crate::util::{hash_file, os_string, same_path};
use crate::validate::is_patch_table_name;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::icons::write_mod_icons;
use super::items::{
    export_stem, read_items_from_xml, sanitize_stem, table_output_file, write_mod_items,
};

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
            let name = canonical_inner_path(&entry.name);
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
    let mut combined = carried_entries_from(&paks, &overriding, represented)?;
    combined.extend(entries);
    write_pak(dest, &combined)?;
    // Differently-cased existing pak: remove the old
    // spelling, unless it is the same file on a
    // case-insensitive filesystem (tables.pak ==
    // Tables.pak on macOS/Windows), where removing it
    // would delete the pak just written.
    if let Some(existing) = existing
        && !same_path(&existing, dest)
    {
        std::fs::remove_file(&existing)?;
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
type EntryClaims = Vec<(String, String, (u64, u64))>;

fn check_entry_claims(dest: &Path, claims: EntryClaims) -> Result<()> {
    let mut seen: HashMap<String, (String, String, (u64, u64))> = HashMap::new();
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
    // for the deliberate loose merge check below.
    let stage_root = mod_data.staging_in(game_dir);
    let mut staged_data: EntryClaims = Vec::new();
    for stage_dir in sorted_dir_entries(&stage_root)
        .into_iter()
        .filter(|p| is_plain_dir(p))
    {
        let stem = os_string(stage_dir.file_name());
        let dest = data.join(format!("{stem}.pak"));
        let claims = folder_claims(&stage_dir, "", "staged", |_| true)?;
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

    // Loose Data/ files merge deliberately with staged `data`
    // entries; same inner path with different content errors.
    // File list from the shared discovery (no second walk).
    {
        let mut loose = Vec::new();
        if let LooseData::Pack { files, .. } = &sources.loose {
            for loose_file in files {
                let rel = loose_file.rel();
                if loose_data_included(&loose_file.root, &rel) {
                    loose.push((
                        canonical_inner_path(&rel),
                        "loose Data file".to_owned(),
                        hash_file(&loose_file.file)?,
                    ));
                }
            }
        }
        if !loose.is_empty() || !staged_data.is_empty() {
            claim_dest("data/data.pak".to_owned(), "loose Data files")?;
            let mut claims = staged_data;
            claims.extend(loose);
            check_entry_claims(&data.join("data.pak"), claims)?;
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
        let folder = existing_child_ci(&local, &format!("{}_xml", lang.pak_stem()));
        if folder.is_dir() {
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
        claim_dest(
            format!("{rel_dir}/{}.pak", carried.stem.to_lowercase()),
            "carried pak entries",
        )?;
    }
    Ok(())
}

/// Inner paths (lowercased, canonical) the model loaded from
/// the pak exporting to `stem`: those entries are regenerated
/// from the model, everything else in that pak is carried.
fn represented_origins(mod_data: &ModData, stem: &str) -> HashSet<String> {
    let mut origins = HashSet::new();
    for path in mod_data
        .items
        .iter()
        .map(|i| &i.path)
        .chain(mod_data.icons().iter().map(|i| &i.path))
    {
        if export_stem(path, &mod_data.id).eq_ignore_ascii_case(stem) {
            origins.insert(canonical_inner_path(path.inner()).to_lowercase());
        }
    }
    origins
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
    let file = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    file == format!("text__{}.xml", mod_data.id)
        || (file.ends_with(&format!("_xml__{}.xml", mod_data.id)))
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
    for stem in &sources.staged_stems {
        let origins = represented_origins(mod_data, stem);
        scan(
            &data.join(format!("{}.pak", sanitize_stem(stem))),
            &|name, bytes| represented_data_entry(name, bytes, &origins, stem),
        );
    }
    for loc in sources
        .localization
        .iter()
        .filter(|l| l.preserved.is_none())
    {
        scan(&loc.dest, &|name, bytes| {
            represented_loc_entry(mod_data, Some(loc.lang), name, bytes)
        });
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
}

/// Voiceover folders for one language, packed together into
/// `<Language>.pak` in one write (bare `Dialog/` plus
/// `<Language>/Dialog/` used to rewrite the pak per folder).
pub(super) struct VoiceSource {
    pub lang: Language,
    pub dest: PathBuf,
    pub dialogs: Vec<PathBuf>,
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
}

impl LooseFile {
    fn rel(&self) -> String {
        self.file
            .strip_prefix(&self.root)
            .unwrap_or(&self.file)
            .to_string_lossy()
            .replace('\\', "/")
    }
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
pub(super) struct CarriedPak {
    pub dest: PathBuf,
    /// Destination pak first, source pak(s) last (source wins).
    pub sources: Vec<PathBuf>,
    pub kind: CarriedKind,
    pub stem: String,
}

pub(super) struct ExportSources {
    /// Raw staged stems (items, icons, duplicate-row `_dup<N>`,
    /// starting inventory), deduped in discovery order.
    pub staged_stems: Vec<String>,
    pub localization: Vec<LocSource>,
    pub voiceovers: Vec<VoiceSource>,
    pub loose: LooseData,
    pub carried: Vec<CarriedPak>,
    /// Source loose files parsed content overrides (stale
    /// loose patch beside the parsed rows): excluded from
    /// packing, preserved in `modforge-loose-backups/` in
    /// the destination with a warning. `(file, dest rel)`.
    pub loose_conflicts: Vec<(PathBuf, PathBuf)>,
    /// Discovery warnings (unreadable in-place pak left
    /// untouched), surfaced in plan and outcome.
    pub warnings: Vec<String>,
    /// Folder the mod was loaded from (== destination for
    /// an installed mod).
    pub source_folder: PathBuf,
    /// Starting-inventory names from the sidecar (read once).
    pub starting_inventory: Vec<String>,
}

impl ExportSources {
    fn writes(&self, mod_data: &ModData, game_dir: &str) -> Vec<PathBuf> {
        let data = mod_data.data_dir_in(game_dir);
        let mut writes: Vec<PathBuf> = self
            .staged_stems
            .iter()
            .map(|stem| data.join(format!("{}.pak", sanitize_stem(stem))))
            .collect();
        writes.extend(self.localization.iter().map(|l| l.dest.clone()));
        writes.extend(self.voiceovers.iter().map(|v| v.dest.clone()));
        if let LooseData::Pack { dest, .. } = &self.loose {
            writes.push(dest.clone());
        }
        writes.extend(self.carried.iter().map(|c| c.dest.clone()));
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
pub(super) fn export_sources(mod_data: &ModData, game_dir: &str) -> ExportSources {
    let folder = mod_data.folder_in(game_dir);
    // Staged stems, mirroring write_mod_items: duplicate
    // class+id rows stage into `<modid>_dup<N>` paks.
    let mut staged_stems: Vec<String> = Vec::new();
    let add_stem = |stem: String, stems: &mut Vec<String>| {
        if !stems.contains(&stem) {
            stems.push(stem);
        }
    };
    let mut items: Vec<&crate::model::ModItem> = mod_data.items.iter().collect();
    items.sort_by(|a, b| (&a.path, &a.id).cmp(&(&b.path, &b.id)));
    let mut seen: HashMap<(PathBuf, &'static str, &str), usize> = HashMap::new();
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
        if *n > 1 {
            add_stem(format!("{}_dup{}", mod_data.id, *n), &mut staged_stems);
        } else {
            add_stem(export_stem(&item.path, &mod_data.id), &mut staged_stems);
        }
    }
    for icon in mod_data.icons() {
        add_stem(export_stem(&icon.path, &mod_data.id), &mut staged_stems);
    }
    let starting_inventory = starting_inventory_read(&source_folder(mod_data, game_dir));
    if !starting_inventory.is_empty() {
        add_stem(mod_data.id.clone(), &mut staged_stems);
    }
    let local = mod_data.local_dir_in(game_dir);
    let preserved = preserved_localization(mod_data, game_dir);
    let localization: Vec<LocSource> = mod_data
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
            }
        })
        .collect();
    let source = source_folder(mod_data, game_dir);
    let dest_is_source = same_path(&source, &folder);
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
                }),
            }
        }
    }
    // Loose Data files from destination (removed after
    // packing) and source (packed, never touched).
    let data = mod_data.data_dir_in(game_dir);
    let generated = generated_inners(mod_data, game_dir);
    let mut loose_files: Vec<LooseFile> = Vec::new();
    let mut loose_conflicts: Vec<(PathBuf, PathBuf)> = Vec::new();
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
                loose_conflicts.push((loose.file, PathBuf::from("Data").join(&rel)));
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
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let in_lang_folder = rel_str.split('/').next().is_some_and(|first| {
                    first
                        .to_lowercase()
                        .strip_suffix("_xml")
                        .is_some_and(|stem| {
                            Language::valid().any(|l| l.pak_stem().eq_ignore_ascii_case(stem))
                        })
                });
                if in_lang_folder
                    && crate::util::ends_with_ignore_case(&rel_str, ".xml")
                    && std::fs::read(&file)
                        .is_ok_and(|bytes| represented_loc_entry(mod_data, None, &rel_str, &bytes))
                {
                    let dest_rel = PathBuf::from("Localization").join(rel);
                    loose_conflicts.push((file, dest_rel));
                }
            }
        }
    }
    let loose = if loose_files.is_empty() {
        LooseData::None
    } else {
        LooseData::Pack {
            dest: data.join("data.pak"),
            files: loose_files,
        }
    };
    // Carried paks: every other top-level Data/Localization
    // pak in destination or source holding unrepresented
    // entries. Claimed destinations (staged, loose,
    // localization, voice) already generate their pak and
    // carry source entries through write_pak_carrying.
    let mut claimed: HashSet<String> = HashSet::new();
    for stem in &staged_stems {
        claimed.insert(format!("data/{}.pak", sanitize_stem(stem).to_lowercase()));
    }
    if let LooseData::Pack { .. } = &loose {
        claimed.insert("data/data.pak".to_owned());
    }
    for dest in localization
        .iter()
        .map(|l| &l.dest)
        .chain(voiceovers.iter().map(|v| &v.dest))
    {
        if let Ok(rel) = dest.strip_prefix(&folder) {
            claimed.insert(rel.to_string_lossy().replace('\\', "/").to_lowercase());
        }
    }
    let mut carried: Vec<CarriedPak> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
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
                    let key = format!("{}/{}.pak", rel_dir.to_lowercase(), stem.to_lowercase());
                    if claimed.contains(&key) {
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
                    if let Some(existing) = carried
                        .iter_mut()
                        .find(|c| c.kind == kind && c.stem.eq_ignore_ascii_case(&stem))
                    {
                        if !existing.sources.iter().any(|p| same_path(p, &pak)) {
                            existing.sources.push(pak);
                            if is_source {
                                // Source spelling wins for
                                // the generated pak name
                                // (canonical vanilla stems
                                // still canonicalize).
                                existing.stem = crate::paths::canonical_pak_stem(&stem)
                                    .map_or(stem, str::to_owned);
                                existing.dest =
                                    folder.join(rel_dir).join(format!("{}.pak", existing.stem));
                            }
                        }
                    } else if pak_has_unrepresented(mod_data, kind, &stem, &pak, !is_source) {
                        let dest_stem = crate::paths::canonical_pak_stem(&stem)
                            .map_or_else(|| stem.clone(), str::to_owned);
                        carried.push(CarriedPak {
                            dest: folder.join(rel_dir).join(format!("{dest_stem}.pak")),
                            sources: vec![pak],
                            kind,
                            stem: dest_stem,
                        });
                    }
                }
            }
        }
    }
    ExportSources {
        staged_stems,
        localization,
        voiceovers,
        loose,
        carried,
        loose_conflicts,
        warnings,
        source_folder: source,
        starting_inventory,
    }
}

#[must_use]
pub fn export_plan(mod_data: &ModData, game_dir: &str, config_dir: &Path) -> ExportPlan {
    let folder = mod_data.folder_in(game_dir);
    // Same discovery the real export consumes: the plan cannot
    // drift from export's stems/languages/folders/files.
    let sources = export_sources(mod_data, game_dir);
    let lossy_warnings = regeneration_lossy_warnings(mod_data, game_dir, &sources);
    let mut writes = sources.writes(mod_data, game_dir);
    writes.sort();
    writes.dedup();
    // Stale prunes: recorded last time, not written this time.
    let record = config_dir
        .join("exported-paks")
        .join(format!("{}.txt", mod_data.id));
    let previous: Vec<String> = std::fs::read_to_string(&record)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    let current: Vec<String> = writes
        .iter()
        .filter_map(|p| {
            p.strip_prefix(&folder)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    let mut prunes = Vec::new();
    for rel in previous.iter().filter(|rel| !current.contains(rel)) {
        let Some(target) = stale_export_target(&folder, rel) else {
            continue;
        };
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
    writes.sort();
    writes.dedup();
    ExportPlan {
        writes,
        prunes,
        backup_dir: config_dir.join("Backups").join(&mod_data.id),
        lossy_warnings,
        warnings: sources.warnings,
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
    if mod_data.skipped_pak_entries > 0 && !options.allow_incomplete_load {
        return Err(Error::msg(format!(
            "refusing to export {}: its load skipped {} unreadable pak entr{} (incomplete load) — exporting could prune the previously-good pak; fix the pak or confirm the export in the preview",
            mod_data.id,
            mod_data.skipped_pak_entries,
            if mod_data.skipped_pak_entries == 1 { "y" } else { "ies" }
        )));
    }
    if !crate::mods::mod_id_valid(&mod_data.id) {
        return Err(Error::msg(format!("invalid mod id: {}", mod_data.id)));
    }
    let folder = mod_data.folder_in(game_dir);
    let sources = export_sources(mod_data, game_dir);
    // Before anything is overwritten: shapes in existing
    // regenerated entries that this export will not preserve.
    let lossy_warnings = regeneration_lossy_warnings(mod_data, game_dir, &sources);
    check_staged_stem_collisions(&sources.staged_stems)?;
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
        write_mod_items(mod_data, game_dir)?;
        starting_inventory_write_table(
            &mod_data.staging_in(game_dir).join(&mod_data.id),
            &mod_data.id,
            &sources.starting_inventory,
        )?;
        write_mod_icons(mod_data, game_dir)?;
        // Localization paks whose content already matches the
        // model are preserved byte-for-byte, not regenerated
        // (detected in the shared discovery). Recorded up
        // front: they are exported paks even if a later step
        // fails.
        exported.extend(sources.preserved_loc().into_iter().map(|(_, pak)| pak));
        write_mod_localization(mod_data, game_dir, &sources.localization)?;
        // Destination/entry collisions abort before any pak is
        // written (existing paks and loose sources stay untouched).
        check_export_collisions(mod_data, game_dir, &sources)?;
        create_mod_paks(mod_data, game_dir, exported)?;
        pack_localization(mod_data, game_dir, &sources.localization, exported)?;
        pack_voiceovers(mod_data, game_dir, &sources.voiceovers, exported)?;
        pack_loose_data(mod_data, game_dir, &sources.loose, exported)?;
        pack_carried_paks(mod_data, &sources, exported)?;
        // Loose files parsed content overrode: preserved in
        // the destination backups folder, named in warnings.
        for (file, rel) in &sources.loose_conflicts {
            let target = folder.join("modforge-loose-backups").join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let target = if target.exists() && hash_file(&target).ok() != hash_file(file).ok() {
                unique_sibling(&target)
            } else {
                target
            };
            std::fs::copy(file, &target)?;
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
        prune_stale_exported_paks(mod_data, game_dir, config_dir, exported)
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
    let mut outcome = export_mod_with_options(mod_data, game_dir, config_dir, options)?;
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

/// Paks `ModForge` itself exported last time but not this time are stale
/// (their content was removed from the mod) and would keep loading in
/// game. Only previously-recorded paks are pruned, never user-placed ones.
pub(super) fn prune_stale_exported_paks(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    exported: &[PathBuf],
) -> Result<()> {
    let record = config_dir
        .join("exported-paks")
        .join(format!("{}.txt", mod_data.id));
    let previous: Vec<String> = std::fs::read_to_string(&record)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    let folder = mod_data.folder_in(game_dir);
    let mut current: Vec<String> = exported
        .iter()
        .filter_map(|p| {
            p.strip_prefix(&folder)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect();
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
    let record = config_dir
        .join("exported-paks")
        .join(format!("{}.txt", mod_data.id));
    let folder = mod_data.folder_in(game_dir);
    let mut current: Vec<String> = std::fs::read_to_string(&record)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    for p in exported {
        if let Ok(rel) = p.strip_prefix(&folder) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !current.contains(&rel) {
                current.push(rel);
            }
        }
    }
    crate::util::write_atomic(&record, current.join("\n").as_bytes())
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
        let name = canonical_inner_path(&entry.name);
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
        let folder = existing_child_ci(&local, &format!("{}_xml", lang.pak_stem()));
        if folder.is_dir() {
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
        let dir = existing_child_ci(&local, &format!("{}_xml", lang.pak_stem()));
        // One file, items-style name: writing the
        // `<language>_xml__<modid>.xml` twin as well
        // duplicated every key in the pak.
        write_table(entries, &dir.join(format!("text__{}.xml", mod_data.id)))?;
    }
    Ok(())
}

fn create_mod_paks(mod_data: &ModData, game_dir: &str, exported: &mut Vec<PathBuf>) -> Result<()> {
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
        let source_paks = source_paks_for(mod_data, game_dir, "Data", &stem);
        let dest = write_pak_carrying(
            &dest,
            entries,
            &|name, data| represented_data_entry(name, data, &origins, &stem),
            &source_paks,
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
        let folder = existing_child_ci(&local, &format!("{}_xml", lang.pak_stem()));
        // Source loose folder too (import/Export-as): its
        // unrepresented entries pack, represented ones were
        // sidelined as loose conflicts in discovery.
        let source = source_folder(mod_data, game_dir);
        let mut folders: Vec<PathBuf> = Vec::new();
        for root in child_dirs_ci(&source, "Localization") {
            let candidate = existing_child_ci(&root, &format!("{}_xml", lang.pak_stem()));
            if candidate.is_dir()
                && !same_path(&candidate, &folder)
                && !folders.iter().any(|f| same_path(f, &candidate))
            {
                folders.push(candidate);
            }
        }
        if folder.is_dir() {
            folders.push(folder.clone());
        }
        if !folders.is_empty() {
            // Loose duplicates of the model (hand-named table
            // beside the generated one) stay loose, not packed
            // as a second copy of every key. Destination
            // staging folder last: the generated table wins.
            let generated = format!("text__{}.xml", mod_data.id);
            let mut lists = Vec::new();
            for folder in &folders {
                lists.push(
                    folder_entries(folder, |_| true)?
                        .into_iter()
                        .filter(|(name, data)| {
                            name.rsplit('/').next().unwrap_or(name) == generated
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
            let source_paks = source_paks_for(mod_data, game_dir, "Localization", &stem);
            let dest = write_pak_carrying(
                &dest,
                entries,
                &|name, data| represented_loc_entry(mod_data, Some(lang), name, data),
                &source_paks,
            )?;
            exported.push(dest);
            // Remove only the generated tables; user files in the
            // folder (notes, extra XML) keep their loose copy.
            // A symlinked folder (deliberate dev setup) is packed
            // but never touched.
            if is_plain_dir(&folder) {
                for name in [
                    format!("text__{}.xml", mod_data.id),
                    format!(
                        "{}_xml__{}.xml",
                        lang.pak_stem().to_lowercase(),
                        mod_data.id
                    ),
                ] {
                    let _ = std::fs::remove_file(folder.join(name));
                }
                let _ = std::fs::remove_dir(&folder);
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
        if let Some(lang) = Language::valid().find(|l| {
            l.name().eq_ignore_ascii_case(&name)
                || l.pak_stem().eq_ignore_ascii_case(&name)
                || l.display_name().eq_ignore_ascii_case(&name)
        }) {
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
        let mut entries = Vec::new();
        for dialog in &voice.dialogs {
            entries.extend(folder_entries(dialog, |rel| {
                crate::util::ends_with_ignore_case(rel, ".ogg")
            })?);
        }
        if entries.is_empty() {
            continue;
        }
        for (name, _) in &mut entries {
            *name = canonical_inner_path(&format!("Dialog/{name}"));
        }
        let source_paks =
            source_paks_for(mod_data, game_dir, "Localization", voice.lang.pak_stem());
        exported.push(write_pak_carrying(
            &voice.dest,
            entries,
            &|_, _| false,
            &source_paks,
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
                && std::fs::metadata(data.join(rel)).is_ok_and(|m| m.len() == 0));
    }
    true
}

fn pack_loose_data(
    mod_data: &ModData,
    game_dir: &str,
    loose: &LooseData,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    let data = mod_data.data_dir_in(game_dir);
    let (dest, files) = match loose {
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
            loose_data_included(&loose_file.root, &rel).then(|| canonical_inner_path(&rel))
        })
        .collect();
    // Destination data.pak first, source data.pak last
    // (source wins): entries packed by an earlier export
    // carry into the generated pak.
    let existing = existing_pak(&dest);
    let mut paks: Vec<PathBuf> = Vec::new();
    if let Some(existing) = &existing {
        paks.push(existing.clone());
    }
    for pak in source_paks_for(mod_data, game_dir, "Data", "data") {
        if !paks.iter().any(|p| same_path(p, &pak)) {
            paks.push(pak);
        }
    }
    let mut entries = carried_entries_from(&paks, &loose_names, &|_, _| false)?;
    for loose_file in files {
        let rel = loose_file.rel();
        if loose_data_included(&loose_file.root, &rel) {
            entries.push((canonical_inner_path(&rel), std::fs::read(&loose_file.file)?));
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
        if loose_data_included(&loose_file.root, &rel) {
            let _ = std::fs::remove_file(&loose_file.file);
        }
    }
    prune_empty_dirs(&data);
    exported.push(dest);
    Ok(())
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
        let origins = represented_origins(mod_data, &carried.stem);
        let represented = |name: &str, data: &[u8]| match carried.kind {
            CarriedKind::Data => represented_data_entry(name, data, &origins, &carried.stem),
            CarriedKind::Localization => represented_loc_entry(mod_data, None, name, data),
        };
        let entries = carried_entries_from(&carried.sources, &[], &represented)?;
        if entries.is_empty() {
            continue;
        }
        let in_place_unchanged = carried.sources.len() == 1
            && same_path(&carried.sources[0], &carried.dest)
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
            // files are never touched).
            let dest_folder = carried
                .dest
                .parent()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf);
            for source in &carried.sources {
                if !same_path(source, &carried.dest)
                    && dest_folder.as_ref().is_some_and(|folder| {
                        source
                            .parent()
                            .and_then(|p| p.parent())
                            .is_some_and(|parent| same_path(parent, folder))
                    })
                {
                    let _ = std::fs::remove_file(source);
                }
            }
        }
        exported.push(carried.dest.clone());
    }
    Ok(())
}

/// Carry non-loadable loose files from the source folder
/// into a different destination folder: readme/mod.xml
/// and other root files, translator notes, excluded
/// binaries (non-empty `.tbl`, nested paks). Loadable
/// content is generated into paks by the export phases
/// and never copied as a tree; manifest/config are
/// generated from the model. Destination collisions are
/// preserved under another name, never overwritten.
fn carry_nonloadable_loose(mod_data: &ModData, source: &Path, dest: &Path) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let (sources, walk_warnings) = export_as_sources(source);
    warnings.extend(walk_warnings);
    for (file, rel) in &sources {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let lower = rel_str.to_lowercase();
        let carry = if is_metadata_file(rel) {
            false // manifest/config generated; mod.xml below
        } else if lower == "mod.xml" {
            true
        } else if let Some(inner) = rel_str.strip_prefix("Data/") {
            // Packed by the loose phase when included;
            // excluded files (binary .tbl, nested .pak)
            // carry loose so nothing is lost.
            let root = file
                .ancestors()
                .find(|a| {
                    a.file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("Data"))
                })
                .unwrap_or(source);
            // Top-level paks are generated by the export
            // phases, never copied; only nested paks and
            // other excluded files carry loose.
            !loose_data_included(root, inner) && inner.contains('/') && !is_stage_inner(inner)
        } else if let Some(inner) = rel_str.strip_prefix("Localization/") {
            let first = inner.split('/').next().unwrap_or_default();
            let in_lang_folder = first
                .to_lowercase()
                .strip_suffix("_xml")
                .is_some_and(|stem| {
                    Language::valid().any(|l| l.pak_stem().eq_ignore_ascii_case(stem))
                });
            let in_dialog = inner.to_lowercase().split('/').any(|part| part == "dialog");
            // Language-folder tables pack (or were sidelined
            // as loose conflicts); Dialog oggs pack as
            // voiceovers. Notes and the rest carry loose.
            !(in_lang_folder
                || (in_dialog && crate::util::ends_with_ignore_case(inner, ".ogg"))
                || crate::util::ends_with_ignore_case(inner, ".pak"))
        } else {
            true
        };
        if carry {
            warnings.extend(copy_export_as_file(file, rel, dest)?);
        }
    }
    let _ = mod_data;
    Ok(warnings)
}

/// Remove empty plain directories under `dir`, bottom-up.
/// Symlinked dirs are never entered or removed: their target
/// may live outside the mod folder.
fn prune_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.filter_map(|e| e.ok().map(|e| e.path())) {
            if is_plain_dir(&entry) {
                prune_empty_dirs(&entry);
                let _ = std::fs::remove_dir(&entry);
            }
        }
    }
}

/// Empty `Data/`/`Localization/` trees (either casing — a
/// canonical empty `Data/` beside a shipped lowercase
/// `data/` is exactly the confusing leftover) go away after
/// a successful export. The mod folder itself stays.
fn prune_empty_export_dirs(folder: &Path) {
    for name in ["Data", "data", "Localization", "localization"] {
        let root = folder.join(name);
        if is_plain_dir(&root) {
            prune_empty_dirs(&root);
            let _ = std::fs::remove_dir(&root);
        }
    }
}

// ── Export as ─────────────────────────────────────────────────────────────
//
// Export to a chosen folder instead of the installed one.
// This is the normal load+export pipeline aimed at the
// destination, not a tree copy: paks are generated from
// parsed content plus unrepresented source entries
// (Lua/profile XML/adb/…), loose Data files are packed,
// localization is generated once, manifest/config come
// from the model, and only non-loadable loose files
// (readme, mod.xml, notes) carry as files. Parsed content
// always wins over loose files: a colliding loose file is
// preserved in `modforge-loose-backups/` in the
// destination and named in the warnings, never silently
// dropped or left to shadow the parsed version.
// Destination collisions are likewise preserved (paks are
// entry-merged by generation, other files renamed), never
// overwritten silently; manifest/config are the
// exception, generated over the destination with a
// warning because the model is their source.

fn path_is_within(child: &Path, parent: &Path) -> bool {
    let canon = |p: &Path| {
        p.canonicalize().unwrap_or_else(|_| {
            // Non-existent destination: canonicalize the
            // nearest existing ancestor, keep the rest.
            let mut anc = p.to_path_buf();
            let mut rest = Vec::new();
            while !anc.exists() {
                match anc.file_name() {
                    Some(name) => {
                        rest.push(name.to_owned());
                        anc.pop();
                    }
                    None => break,
                }
            }
            let mut out = anc.canonicalize().unwrap_or(anc);
            for part in rest.iter().rev() {
                out.push(part);
            }
            out
        })
    };
    let (child, parent) = (canon(child), canon(parent));
    child == parent || child.starts_with(&parent)
}

/// Destination-relative path for a source file: top-level
/// `Data`/`Localization` (and known inner folders) take
/// canonical casing, so `data/x.pak` and `Data/loose.lua`
/// land in one `Data/`.
fn export_as_rel(rel: &Path) -> PathBuf {
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    let mut parts: Vec<&str> = rel_str.split('/').collect();
    if let Some(first) = parts.first_mut() {
        if first.eq_ignore_ascii_case("data") {
            *first = "Data";
        } else if first.eq_ignore_ascii_case("localization") {
            *first = "Localization";
        }
    }
    let joined = parts.join("/");
    // canonical_inner_path fixes known folder casing below
    // the top level too (Data/libs/tables -> Data/Libs/Tables).
    PathBuf::from(canonical_inner_path(&joined))
}

fn is_metadata_file(rel: &Path) -> bool {
    rel.parent().is_none_or(|p| p.as_os_str().is_empty())
        && rel.file_name().is_some_and(|n| {
            ["mod.manifest", "mod.cfg"]
                .iter()
                .any(|m| n.eq_ignore_ascii_case(m))
        })
}

/// Every source file with its destination-relative path,
/// canonical-cased folders first so they win collisions.
/// Symlinks are reported, not followed.
fn export_as_sources(source: &Path) -> (Vec<(PathBuf, PathBuf)>, Vec<String>) {
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    fn walk(dir: &Path, rel: &Path, files: &mut Vec<PathBuf>, warnings: &mut Vec<String>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        entries.sort();
        for path in entries {
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.file_type().is_symlink() {
                warnings.push(format!(
                    "symlink not copied (target could live outside the mod): {}",
                    path.display()
                ));
            } else if meta.is_dir() {
                let child_rel = rel.join(path.file_name().unwrap_or_default());
                // Only Data/_stage is export staging; a shipped
                // _stage folder anywhere else carries loose.
                if is_stage_rel(&format!(
                    "{}/x",
                    child_rel.to_string_lossy().replace('\\', "/")
                )) {
                    continue;
                }
                walk(&path, &child_rel, files, warnings);
            } else if meta.is_file() {
                files.push(path);
            }
        }
    }
    if source.is_dir() {
        walk(source, Path::new(""), &mut files, &mut warnings);
    }
    let mut mapped: Vec<(PathBuf, PathBuf)> = files
        .into_iter()
        .filter_map(|file| {
            let rel = export_as_rel(file.strip_prefix(source).ok()?);
            Some((file, rel))
        })
        .collect();
    // Canonical spelling first: `Data/x` before `data/x`.
    mapped.sort_by(|a, b| {
        let score = |rel: &PathBuf| {
            rel.components().next().map_or(1, |c| {
                usize::from(c.as_os_str() != "Data" && c.as_os_str() != "Localization")
            })
        };
        (score(&a.1), &a.1).cmp(&(score(&b.1), &b.1))
    });
    (mapped, warnings)
}

/// Inner paths the parsed model regenerates: loose files
/// at these paths lose to the parsed version.
fn generated_inners(mod_data: &ModData, game_dir: &str) -> HashSet<String> {
    let mut inners = HashSet::new();
    let staging = mod_data.staging_in(game_dir);
    for item in &mod_data.items {
        inners.insert(canonical_inner_path(item.path.inner()).to_lowercase());
        if !item.entry.is_file_handler() {
            let out = table_output_file(game_dir, mod_data, item);
            if let Ok(rel) = out.strip_prefix(&staging) {
                // _stage/<stem>/<inner>
                let inner: PathBuf = rel.components().skip(1).collect();
                inners.insert(
                    canonical_inner_path(&inner.to_string_lossy().replace('\\', "/"))
                        .to_lowercase(),
                );
            }
        }
    }
    for icon in mod_data.icons() {
        inners.insert(canonical_inner_path(icon.path.inner()).to_lowercase());
    }
    inners
}

/// Warnings (and hard errors) for an export-as, computed
/// without writing: destination state, case-variant
/// folders, collisions, loose files parsed content wins
/// over. The GUI preview shows these before confirming.
pub fn export_as_plan(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    dest: &Path,
) -> Result<ExportPlan> {
    let source = source_folder(mod_data, game_dir);
    validate_export_as_dest(mod_data, game_dir, &source, dest)?;
    let mut warnings = Vec::new();
    if dest.is_dir() {
        let mut existing = Vec::new();
        crate::pak::collect_files(dest, &mut existing);
        if !existing.is_empty() {
            warnings.push(format!(
                "destination {} already contains {} file(s); collisions are preserved/merged and named below, nothing is silently overwritten",
                dest.display(),
                existing.len()
            ));
        }
        if let Ok(bytes) = std::fs::read(existing_child_ci(dest, "mod.manifest"))
            && let Some(other) = crate::services::parse_manifest(&bytes)
            && other.id != mod_data.id
        {
            warnings.push(format!(
                "destination already holds mod '{}'; exporting '{}' over it",
                other.id, mod_data.id
            ));
        }
    }
    if !source.is_dir() {
        warnings.push(format!(
            "source folder {} does not exist; only parsed content is exported, no loose files to carry",
            source.display()
        ));
    }
    let (sources, walk_warnings) = export_as_sources(&source);
    warnings.extend(walk_warnings);
    // Case-variant top folders in the source.
    for canonical in ["Data", "Localization"] {
        let variants: Vec<String> = std::fs::read_dir(&source)
            .map(|rd| {
                rd.filter_map(std::result::Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.eq_ignore_ascii_case(canonical) && n != canonical)
                    .collect()
            })
            .unwrap_or_default();
        for variant in variants {
            warnings.push(format!(
                "case-variant folder {variant}/ merged into {canonical}/"
            ));
        }
    }
    let generated = generated_inners(mod_data, game_dir);
    let mut seen: HashMap<String, PathBuf> = HashMap::new();
    for (file, rel) in &sources {
        let key = rel.to_string_lossy().replace('\\', "/").to_lowercase();
        if let Some(first) = seen.get(&key) {
            warnings.push(format!(
                "collision: {} and {} both map to {}; the second is preserved under another name (paks are entry-merged)",
                first.display(),
                file.display(),
                rel.display()
            ));
        } else {
            seen.insert(key, file.clone());
        }
        let dest_file = dest.join(rel);
        if dest_file.is_file() && hash_file(&dest_file).ok() != hash_file(file).ok() {
            warnings.push(format!(
                "destination file {} differs from the source; {}",
                dest_file.display(),
                if is_metadata_file(rel) {
                    "parsed metadata wins and overwrites it"
                } else if crate::util::ends_with_ignore_case(&rel.to_string_lossy(), ".pak") {
                    "pak is generated entry-merged with the destination copy, parsed/source entries win"
                } else {
                    "the source copy is preserved under another name"
                }
            ));
        }
        // Loose file the parsed model regenerates.
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if let Some(inner) = rel_str.strip_prefix("Data/")
            && generated.contains(&canonical_inner_path(inner).to_lowercase())
        {
            warnings.push(format!(
                "loose file {rel_str} collides with parsed content; parsed version wins, loose copy preserved in modforge-loose-backups/"
            ));
        }
    }
    let mut target = mod_data.clone();
    target.target_folder = Some(dest.to_path_buf());
    let mut plan = export_plan(&target, game_dir, config_dir);
    plan.warnings = warnings;
    Ok(plan)
}

fn validate_export_as_dest(
    mod_data: &ModData,
    game_dir: &str,
    source: &Path,
    dest: &Path,
) -> Result<()> {
    if dest.is_file() {
        return Err(Error::msg(format!(
            "export-as destination {} is a file, not a folder",
            dest.display()
        )));
    }
    if source.is_dir() && path_is_within(dest, source) {
        return Err(Error::msg(
            "export-as destination is the mod folder itself or inside it; use plain Export for that",
        ));
    }
    if source.is_dir() && path_is_within(source, dest) && dest.is_dir() {
        return Err(Error::msg(
            "export-as destination contains the source mod folder; copying would recurse",
        ));
    }
    let game = Path::new(game_dir);
    if !game_dir.trim().is_empty()
        && (path_is_within(dest, game) && dest == game || dest == crate::paths::mods_dir(game_dir))
    {
        return Err(Error::msg(
            "export-as destination must be a mod folder, not the game folder or Mods/ itself",
        ));
    }
    let _ = mod_data;
    Ok(())
}

fn unique_sibling(path: &Path) -> PathBuf {
    let mut candidate = path.with_extension(match path.extension() {
        Some(ext) => format!("{}.modforge-export-as", ext.to_string_lossy()),
        None => "modforge-export-as".to_owned(),
    });
    let mut n = 2;
    while candidate.exists() {
        candidate = path.with_extension(format!("modforge-export-as-{n}"));
        n += 1;
    }
    candidate
}

/// Copy one source file to its destination, resolving
/// collisions without silent loss. Returns warnings.
fn copy_export_as_file(file: &Path, rel: &Path, dest: &Path) -> Result<Vec<String>> {
    let target = dest.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !target.exists() {
        std::fs::copy(file, &target)?;
        return Ok(Vec::new());
    }
    if target.is_dir() {
        let renamed = unique_sibling(&target);
        std::fs::copy(file, &renamed)?;
        return Ok(vec![format!(
            "{} collides with a destination folder; preserved as {}",
            rel.display(),
            renamed.display()
        )]);
    }
    if hash_file(&target).ok() == hash_file(file).ok() {
        return Ok(Vec::new()); // identical, already there
    }
    if is_metadata_file(rel) {
        std::fs::copy(file, &target)?;
        return Ok(vec![format!(
            "{} overwritten in destination (parsed metadata wins)",
            rel.display()
        )]);
    }
    if crate::util::ends_with_ignore_case(&rel.to_string_lossy(), ".pak") {
        // Entry-merge: destination entries first, source
        // wins the same inner path, parsed entries are
        // regenerated over both by the export itself.
        if let (Ok(dest_entries), Ok(source_entries)) = (read_entries(&target), read_entries(file))
        {
            let mut merged: PakEntries = dest_entries
                .into_iter()
                .map(|e| (canonical_inner_path(&e.name), e.data))
                .collect();
            let mut differing = 0usize;
            for entry in source_entries {
                let name = canonical_inner_path(&entry.name);
                match merged
                    .iter_mut()
                    .find(|(n, _)| n.eq_ignore_ascii_case(&name))
                {
                    Some(slot) if slot.1 != entry.data => {
                        differing += 1;
                        slot.1 = entry.data;
                    }
                    Some(_) => {}
                    None => merged.push((name, entry.data)),
                }
            }
            write_pak(&target, &merged)?;
            return Ok(vec![format!(
                    "pak {} entry-merged with destination copy ({differing} differing entr{} taken from source, parsed entries win)",
                    rel.display(),
                    if differing == 1 { "y" } else { "ies" }
                )]);
        }
        {
            let renamed = target.with_extension("pak.modforge-backup");
            let renamed = if renamed.exists() {
                unique_sibling(&renamed)
            } else {
                renamed
            };
            std::fs::copy(file, &renamed)?;
            return Ok(vec![format!(
                "pak {} could not be entry-merged (unreadable); source preserved as {}",
                rel.display(),
                renamed.display()
            )]);
        }
    }
    let renamed = unique_sibling(&target);
    std::fs::copy(file, &renamed)?;
    Ok(vec![format!(
        "{} differs in destination; source copy preserved as {}",
        rel.display(),
        renamed.display()
    )])
}

/// Move loose files in the destination that parsed
/// content regenerates into `modforge-loose-backups/`.
fn sideline_loose_conflicts(
    mod_data: &ModData,
    game_dir: &str,
    dest: &Path,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let generated = generated_inners(mod_data, game_dir);
    let backup_root = dest.join("modforge-loose-backups");
    let mut move_aside = |file: &Path, rel: &Path, why: &str| -> Result<()> {
        let target = backup_root.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let target = if target.exists() {
            unique_sibling(&target)
        } else {
            target
        };
        std::fs::rename(file, &target).or_else(|_| {
            std::fs::copy(file, &target)?;
            std::fs::remove_file(file)
        })?;
        warnings.push(format!(
            "loose file {} sidelined to {} ({why}; parsed content wins)",
            rel.display(),
            target.display()
        ));
        Ok(())
    };
    let data = existing_child_ci(dest, "Data");
    if data.is_dir() {
        let mut files = Vec::new();
        crate::pak::collect_files(&data, &mut files);
        files.sort();
        for file in files {
            let Ok(rel) = file.strip_prefix(dest) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let Some(inner) = rel_str.strip_prefix("Data/") else {
                continue;
            };
            if generated.contains(&canonical_inner_path(inner).to_lowercase())
                && loose_data_included(&data, inner)
            {
                move_aside(&file, rel, "collides with a generated entry")?;
            }
        }
    }
    let local = existing_child_ci(dest, "Localization");
    if local.is_dir() {
        let mut files = Vec::new();
        crate::pak::collect_files(&local, &mut files);
        files.sort();
        for file in files {
            let Ok(rel) = file.strip_prefix(dest) else {
                continue;
            };
            let name = rel.to_string_lossy().replace('\\', "/");
            // Generated staging table inside <Language>_xml/
            // is export's own; leave it.
            if name
                .rsplit('/')
                .next()
                .is_some_and(|f| f == format!("text__{}.xml", mod_data.id))
                && name.contains("_xml/")
            {
                continue;
            }
            if crate::util::ends_with_ignore_case(&name, ".xml")
                && std::fs::read(&file)
                    .is_ok_and(|bytes| represented_loc_entry(mod_data, None, &name, &bytes))
            {
                move_aside(&file, rel, "localization keys already in the parsed model")?;
            }
        }
    }
    Ok(warnings)
}

/// Export `mod_data` into the chosen destination folder
/// through the normal export pipeline (generated paks,
/// packed loose files, generated localization/manifest/
/// config; only non-loadable loose files carry as files).
/// The installed/source mod is untouched. Warnings name
/// everything not carried as-is.
pub fn export_mod_as(
    mod_data: &ModData,
    game_dir: &str,
    config_dir: &Path,
    dest: &Path,
    options: ExportOptions,
) -> Result<ExportOutcome> {
    let source = source_folder(mod_data, game_dir);
    validate_export_as_dest(mod_data, game_dir, &source, dest)?;
    let mut warnings = export_as_plan(mod_data, game_dir, config_dir, dest)?.warnings;
    std::fs::create_dir_all(dest)?;
    let mut target = mod_data.clone();
    target.target_folder = Some(dest.to_path_buf());
    warnings.extend(sideline_loose_conflicts(&target, game_dir, dest)?);
    // Parsed metadata wins in the destination.
    let lossy = crate::services::write_manifest(game_dir, &target)?;
    crate::cfg::save_mod_config(dest, &target.id, &target.config)?;
    // Separate exported-paks record/backup root per
    // destination: export-as must not corrupt the installed
    // mod's stale-prune record.
    let dest_key = format!(
        "{:016x}",
        crate::util::fnv1a(dest.to_string_lossy().as_bytes())
    );
    let scoped_config = config_dir.join("export-as").join(dest_key);
    let mut outcome = export_mod_with_options(&target, game_dir, &scoped_config, options)?;
    outcome.lossy_warnings.extend(lossy);
    warnings.extend(outcome.warnings);
    warnings.sort();
    warnings.dedup();
    outcome.warnings = warnings;
    Ok(outcome)
}
