use super::items::sorted_dir_entries;
use crate::error::{Error, Result};
use crate::language::Language;
use crate::localization::{has_duplicate_keys, merge_table_entries, parse_table, write_table};
use crate::model::ModData;
use crate::mods::{export_backup, starting_inventory_read, starting_inventory_write_table};
use crate::pak::{delete_recursively, is_plain_dir, read_entries, safe_join, write_pak};
use crate::paths::{canonical_inner_path, existing_child_ci};
use crate::util::os_string;
use crate::validate::is_patch_table_name;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::icons::write_mod_icons;
use super::items::{export_stem, read_items_from_xml, table_output_file, write_mod_items};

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

/// Entries of the existing destination pak that export does
/// not represent and does not override, canonicalized and
/// deduped case-insensitively (first wins).
fn carried_entries(
    dest: &Path,
    overriding: &[String],
    represented: &dyn Fn(&str, &[u8]) -> bool,
) -> Result<(Option<PathBuf>, PakEntries)> {
    let Some(existing) = existing_pak(dest) else {
        return Ok((None, Vec::new()));
    };
    let entries = read_entries(&existing).map_err(|e| {
        Error::msg(format!(
            "refusing to overwrite unreadable pak {} (its entries would be lost): {e}",
            existing.display()
        ))
    })?;
    let overriding: HashSet<String> = overriding
        .iter()
        .map(|n| canonical_inner_path(n).to_lowercase())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut carried = Vec::new();
    for entry in entries {
        let name = canonical_inner_path(&entry.name);
        let key = name.to_lowercase();
        if overriding.contains(&key) || represented(&name, &entry.data) || !seen.insert(key) {
            continue;
        }
        carried.push((name, entry.data));
    }
    Ok((Some(existing), carried))
}

/// Write `entries` to `dest`, carrying forward unrepresented
/// entries of the pak already there. A differently-cased
/// existing pak (`tables.pak`) is removed after the canonical
/// `Tables.pak` lands, so the two never load side by side.
fn write_pak_carrying(
    dest: &Path,
    entries: PakEntries,
    represented: &dyn Fn(&str, &[u8]) -> bool,
) -> Result<PathBuf> {
    let entries = dedupe_entries(entries, dest)?;
    let overriding: Vec<String> = entries.iter().map(|(n, _)| n.clone()).collect();
    let (existing, mut combined) = carried_entries(dest, &overriding, represented)?;
    combined.extend(entries);
    write_pak(dest, &combined)?;
    if let Some(existing) = existing
        && existing != dest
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

/// `(len, fnv1a)` of a file, streamed: loose/voiceover sources
/// can be gigabytes and must not be read whole just to compare.
fn hash_file(path: &Path) -> Result<(u64, u64)> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hash = crate::util::fnv1a(&[]);
    let mut len = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hash = crate::util::fnv1a_update(hash, &buf[..n]);
    }
    Ok((len, hash))
}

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

/// Stem as it lands on disk (`output_file` sanitizes the same
/// way): destination pak and staging folder share this name.
fn sanitize_stem(stem: &str) -> String {
    stem.chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect()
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
            for file in files {
                let rel = file
                    .strip_prefix(&data)
                    .unwrap_or(file)
                    .to_string_lossy()
                    .replace('\\', "/");
                if loose_data_included(&data, &rel) {
                    loose.push((
                        canonical_inner_path(&rel),
                        "loose Data file".to_owned(),
                        hash_file(file)?,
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
        .chain(mod_data.icons.iter().map(|i| &i.path))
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

/// Loose `Data/` outcome: pack the listed files into
/// `data.pak`, carry an existing data pak (loose sources
/// already packed by an earlier export), or neither.
pub(super) enum LooseData {
    Pack { dest: PathBuf, files: Vec<PathBuf> },
    Carry(PathBuf),
    None,
}

pub(super) struct ExportSources {
    /// Raw staged stems (items, icons, duplicate-row `_dup<N>`,
    /// starting inventory), deduped in discovery order.
    pub staged_stems: Vec<String>,
    pub localization: Vec<LocSource>,
    pub voiceovers: Vec<VoiceSource>,
    pub loose: LooseData,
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
        match &self.loose {
            LooseData::Pack { dest, .. } => writes.push(dest.clone()),
            LooseData::Carry(pak) => writes.push(pak.clone()),
            LooseData::None => {}
        }
        writes
    }
    fn preserved_loc(&self) -> Vec<(Language, PathBuf)> {
        self.localization
            .iter()
            .filter_map(|l| l.preserved.clone().map(|pak| (l.lang, pak)))
            .collect()
    }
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
    for icon in &mod_data.icons {
        add_stem(export_stem(&icon.path, &mod_data.id), &mut staged_stems);
    }
    let starting_inventory = starting_inventory_read(&folder);
    if !starting_inventory.is_empty() {
        add_stem(mod_data.id.clone(), &mut staged_stems);
    }
    let local = mod_data.local_dir_in(game_dir);
    let preserved = preserved_localization(mod_data, game_dir);
    let localization = mod_data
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
    let mut voiceovers: Vec<VoiceSource> = Vec::new();
    for (lang, dialog) in voiceover_sources(&local) {
        if !any_file(&dialog, |f| {
            f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
        }) {
            continue;
        }
        match voiceovers.iter_mut().find(|v| v.lang == lang) {
            Some(voice) => voice.dialogs.push(dialog),
            None => voiceovers.push(VoiceSource {
                lang,
                dest: local.join(format!("{}.pak", lang.pak_stem())),
                dialogs: vec![dialog],
            }),
        }
    }
    let data = mod_data.data_dir_in(game_dir);
    let loose = if data.is_dir() {
        let mut files = Vec::new();
        crate::pak::collect_files(&data, &mut files);
        files.sort();
        let has_loose = files.iter().any(|f| {
            f.strip_prefix(&data)
                .is_ok_and(|r| loose_data_included(&data, &r.to_string_lossy().replace('\\', "/")))
        });
        if has_loose {
            LooseData::Pack {
                dest: data.join("data.pak"),
                files,
            }
        } else if let Some(existing) = existing_pak(&data.join("data.pak")) {
            LooseData::Carry(existing)
        } else {
            LooseData::None
        }
    } else {
        LooseData::None
    };
    ExportSources {
        staged_stems,
        localization,
        voiceovers,
        loose,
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
    let sequence = |exported: &mut Vec<PathBuf>| -> Result<()> {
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
        pack_voiceovers(&sources.voiceovers, exported)?;
        pack_loose_data(mod_data, game_dir, &sources.loose, exported)?;
        prune_stale_exported_paks(mod_data, game_dir, config_dir, exported)
    };
    if let Err(e) = sequence(&mut exported) {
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
    Ok(ExportOutcome {
        backup_warning,
        lossy_warnings,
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
        let dest = write_pak_carrying(&dest, entries, &|name, data| {
            represented_data_entry(name, data, &origins, &stem)
        })?;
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
        if folder.is_dir() {
            // Loose duplicates of the model (hand-named table
            // beside the generated one) stay loose, not packed
            // as a second copy of every key.
            let generated = format!("text__{}.xml", mod_data.id);
            let entries: PakEntries = folder_entries(&folder, |_| true)?
                .into_iter()
                .filter(|(name, data)| {
                    name.rsplit('/').next().unwrap_or(name) == generated
                        || !represented_loc_entry(mod_data, Some(lang), name, data)
                })
                .collect();
            let dest = loc.dest.clone();
            // Other entries already in the pak carry forward;
            // only the generated tables are regenerated.
            let dest = write_pak_carrying(&dest, entries, &|name, data| {
                represented_loc_entry(mod_data, Some(lang), name, data)
            })?;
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
fn pack_voiceovers(voiceovers: &[VoiceSource], exported: &mut Vec<PathBuf>) -> Result<()> {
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
        exported.push(write_pak_carrying(&voice.dest, entries, &|_, _| false)?);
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
    if starts_ci("_stage/") || crate::util::ends_with_ignore_case(rel, ".pak") {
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
        // Already packed by an earlier export (loose sources are
        // removed after packing): carry the existing data pak
        // (any casing, unrenamed) so stale-prune does not
        // delete the mod's only copy.
        LooseData::Carry(pak) => {
            exported.push(pak.clone());
            return Ok(());
        }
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
        .filter_map(|file| {
            let rel = file
                .strip_prefix(&data)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            loose_data_included(&data, &rel).then(|| canonical_inner_path(&rel))
        })
        .collect();
    let (existing, mut entries) = carried_entries(&dest, &loose_names, &|_, _| false)?;
    for file in files {
        if existing.as_deref() == Some(file.as_path()) {
            continue;
        }
        let rel = file
            .strip_prefix(&data)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        if loose_data_included(&data, &rel) {
            entries.push((canonical_inner_path(&rel), std::fs::read(file)?));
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
        && *existing != dest
    {
        std::fs::remove_file(existing)?;
    }
    // Packed loose sources are removed (like localization
    // staging): the pak is the copy now, leaving both duplicates
    // every DDS/script in the folder. Only files that went into
    // the pak; excluded files (binary .tbl etc.) stay.
    for file in files {
        if existing.as_deref() == Some(file.as_path()) {
            continue;
        }
        let rel = file
            .strip_prefix(&data)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        if loose_data_included(&data, &rel) {
            let _ = std::fs::remove_file(file);
        }
    }
    prune_empty_dirs(&data);
    exported.push(dest);
    Ok(())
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
