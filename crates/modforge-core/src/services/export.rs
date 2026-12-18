use super::items::sorted_dir_entries;
use crate::error::Result;
use crate::language::Language;
use crate::localization::write_table;
use crate::model::ModData;
use crate::mods::{export_backup, starting_inventory_read, starting_inventory_write_table};
use crate::pak::{delete_recursively, is_plain_dir, pack_folder, safe_join};
use crate::paths::{loc_export, mod_data_dir, mod_folder, mod_local_dir, mod_staging};
use crate::util::os_string;
use std::path::{Path, PathBuf};

use super::icons::write_mod_icons;
use super::items::{export_stem, write_mod_items};

// ── Export ────────────────────────────────────────────────────────────────

/// Result of a successful export. A failed rollback backup does
/// not fail the export, but it is reported here so the GUI can
/// warn instead of letting the user believe a rollback copy
/// exists when it may not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub backup_warning: Option<String>,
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
}

#[must_use]
pub fn export_plan(mod_data: &ModData, game_dir: &str, config_dir: &Path) -> ExportPlan {
    let folder = mod_folder(game_dir, &mod_data.id);
    let mut writes: Vec<PathBuf> = Vec::new();
    // Staged table/icon paks: one per origin-pak stem.
    if !mod_data.items.is_empty() || !mod_data.icons.is_empty() {
        let mut stems: Vec<String> = Vec::new();
        let mut add_stem = |path: &crate::model::ItemPath| {
            let stem = export_stem(path, &mod_data.id)
                .chars()
                .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
                .collect::<String>();
            if !stems.contains(&stem) {
                stems.push(stem);
            }
        };
        for item in &mod_data.items {
            add_stem(&item.path);
        }
        for icon in &mod_data.icons {
            add_stem(&icon.path);
        }
        if !starting_inventory_read(&folder).is_empty() && !stems.contains(&mod_data.id) {
            stems.push(mod_data.id.clone());
        }
        for stem in stems {
            writes.push(mod_data_dir(game_dir, &mod_data.id).join(format!("{stem}.pak")));
        }
    }
    // Localization text paks.
    for lang in mod_data
        .localizations
        .iter()
        .filter(|(_, e)| !e.is_empty())
        .map(|(l, _)| l)
    {
        let folder = mod_local_dir(game_dir, &mod_data.id).join(format!("{}_xml", lang.pak_stem()));
        writes.push(PathBuf::from(format!("{}.pak", folder.display())));
    }
    // Voiceover paks (same source detection as pack_voiceovers).
    let local = mod_local_dir(game_dir, &mod_data.id);
    let mut voice_langs: Vec<Language> = Vec::new();
    if local.join("Dialog").is_dir() {
        voice_langs.push(Language::ENGLISH);
    }
    if let Ok(rd) = std::fs::read_dir(&local) {
        for entry in rd.filter_map(std::result::Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(lang) = Language::valid()
                .find(|l| l.name() == name || l.pak_stem() == name || l.display_name() == name)
                && path.join("Dialog").is_dir()
                && !voice_langs.contains(&lang)
            {
                voice_langs.push(lang);
            }
        }
    }
    for lang in voice_langs {
        let dialog = if lang == Language::ENGLISH && local.join("Dialog").is_dir() {
            local.join("Dialog")
        } else {
            local.join(lang.pak_stem()).join("Dialog")
        };
        if any_file(&dialog, |f| {
            f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
        }) {
            writes.push(local.join(format!("{}.pak", lang.pak_stem())));
        }
    }
    // Loose Data/ files pack into data.pak.
    let data = mod_data_dir(game_dir, &mod_data.id);
    if data.join("data.pak").is_file()
        || (data.is_dir()
            && any_file(&data, |f| {
                f.strip_prefix(&data).is_ok_and(|r| {
                    loose_data_included(&data, &r.to_string_lossy().replace('\\', "/"))
                })
            }))
    {
        writes.push(data.join("data.pak"));
    }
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
    let prunes = previous
        .iter()
        .filter(|rel| !current.contains(rel))
        .filter_map(|rel| stale_export_target(&folder, rel))
        .collect();
    ExportPlan {
        writes,
        prunes,
        backup_dir: config_dir.join("Backups").join(&mod_data.id),
    }
}

pub fn export_mod(mod_data: &ModData, game_dir: &str, config_dir: &Path) -> Result<ExportOutcome> {
    if !crate::mods::mod_id_valid(&mod_data.id) {
        return Err(crate::error::Error::msg(format!(
            "invalid mod id: {}",
            mod_data.id
        )));
    }
    let folder = mod_folder(game_dir, &mod_data.id);
    // fresh staging: leftovers from a crashed/older export must not be
    // re-packed (deleted items would resurrect)
    // Staging cleanup is best-effort: leftovers are re-staged over
    // below and the stage dir is deleted again after packing.
    let _ = delete_recursively(&mod_staging(game_dir, &mod_data.id));
    // A failed rollback backup must not block the export itself,
    // but it must not be silent either.
    let backup_warning = export_backup(&folder, &config_dir.join("Backups"), &mod_data.id, 5)
        .err()
        .map(|e| format!("rollback backup failed (export continued): {e}"));
    write_mod_items(mod_data, game_dir)?;
    let flagged = starting_inventory_read(&folder);
    starting_inventory_write_table(
        &mod_staging(game_dir, &mod_data.id).join(&mod_data.id),
        &mod_data.id,
        &flagged,
    )?;
    write_mod_icons(mod_data, game_dir)?;
    write_mod_localization(mod_data, game_dir)?;
    let mut exported = create_mod_paks(mod_data, game_dir)?;
    exported.extend(pack_localization(mod_data, game_dir)?);
    exported.extend(pack_voiceovers(mod_data, game_dir)?);
    exported.extend(pack_loose_data(mod_data, game_dir)?);
    prune_stale_exported_paks(mod_data, game_dir, config_dir, &exported)?;
    Ok(ExportOutcome { backup_warning })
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
    let folder = mod_folder(game_dir, &mod_data.id);
    let current: Vec<String> = exported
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

fn write_mod_localization(mod_data: &ModData, game_dir: &str) -> Result<()> {
    for (lang, entries) in mod_data.localizations.iter().filter(|(_, e)| !e.is_empty()) {
        let path = loc_export(game_dir, *lang, &mod_data.id);
        write_table(entries, &path)?;
        // game >= 1.3 inner name: <language>_xml__<modid>.xml
        // (legacy text__<modid>.xml kept for older versions)
        if let Some(dir) = path.parent() {
            let current = dir.join(format!(
                "{}_xml__{}.xml",
                lang.pak_stem().to_lowercase(),
                mod_data.id
            ));
            write_table(entries, &current)?;
        }
    }
    Ok(())
}

fn create_mod_paks(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let mut exported = Vec::new();
    if mod_data.items.is_empty() && mod_data.icons.is_empty() {
        // Java skipped packing entirely with no items (icon-only mods never
        // packed); packing staged icons too is the fix.
        return Ok(exported);
    }
    let stage_root = mod_staging(game_dir, &mod_data.id);
    // Staging is ModForge-owned: a symlinked stage dir is never a
    // legitimate setup, and packing through it would pull outside
    // files into the pak. Plain dirs only.
    let stage_dirs: Vec<PathBuf> = sorted_dir_entries(&stage_root)
        .into_iter()
        .filter(|p| is_plain_dir(p))
        .collect();
    for stage_dir in stage_dirs {
        let stem = os_string(stage_dir.file_name());
        let dest = mod_data_dir(game_dir, &mod_data.id).join(format!("{stem}.pak"));
        pack_folder(&stage_dir, &dest, |_| true)?;
        exported.push(dest);
    }
    // Best-effort staging cleanup; a leftover stage dir is cleared
    // at the start of the next export.
    let _ = delete_recursively(&stage_root);
    Ok(exported)
}

/// Pack `folder` to `dest` and record `dest` as exported.
fn pack_recorded(
    folder: &Path,
    dest: PathBuf,
    filter: impl Fn(&str) -> bool,
    exported: &mut Vec<PathBuf>,
) -> Result<()> {
    pack_folder(folder, &dest, filter)?;
    exported.push(dest);
    Ok(())
}

/// Any file under `dir` (recursive) matching `pred`.
fn any_file(dir: &Path, pred: impl Fn(&Path) -> bool) -> bool {
    let mut files = Vec::new();
    crate::pak::collect_files(dir, &mut files);
    files.iter().any(|f| pred(f))
}

fn pack_localization(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let mut exported = Vec::new();
    if mod_data.localizations.is_empty() {
        return Ok(exported);
    }
    // only languages this mod actually has entries for; other
    // Localization/<Lang>_xml folders may be the user's own sources
    for lang in mod_data
        .localizations
        .iter()
        .filter(|(_, e)| !e.is_empty())
        .map(|(l, _)| *l)
    {
        let folder = mod_local_dir(game_dir, &mod_data.id).join(format!("{}_xml", lang.pak_stem()));
        if folder.is_dir() {
            let dest = PathBuf::from(format!("{}.pak", folder.display()));
            pack_recorded(&folder, dest, |_| true, &mut exported)?;
            // Best-effort: the loose source folder is re-staged on
            // the next export either way. A symlinked folder (a
            // deliberate dev setup) is packed but never deleted —
            // deleting would unlink the user's link.
            if is_plain_dir(&folder) {
                let _ = delete_recursively(&folder);
            }
        }
    }
    Ok(exported)
}

/// Official-tool parity: voiceover `.ogg` files pack into
/// `Localization/<Language>.pak` (text goes to `<Language>_xml.pak`).
/// Sources: `Localization/<Language>/Dialog/**.ogg`, or a bare
/// `Localization/Dialog/**.ogg` which packs as English.
fn pack_voiceovers(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let local = mod_local_dir(game_dir, &mod_data.id);
    let mut exported = Vec::new();
    let mut sources: Vec<(Language, PathBuf)> = Vec::new();
    if local.join("Dialog").is_dir() {
        sources.push((Language::ENGLISH, local.join("Dialog")));
    }
    if let Ok(rd) = std::fs::read_dir(&local) {
        for entry in rd.filter_map(std::result::Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(lang) = Language::valid()
                .find(|l| l.name() == name || l.pak_stem() == name || l.display_name() == name)
            {
                let dialog = path.join("Dialog");
                if dialog.is_dir() {
                    sources.push((lang, dialog));
                }
            }
        }
    }
    for (lang, dialog) in sources {
        if !any_file(&dialog, |f| {
            f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
        }) {
            continue;
        }
        let dest = local.join(format!("{}.pak", lang.pak_stem()));
        let parent = dialog.parent().unwrap_or(&local).to_path_buf();
        pack_recorded(
            &parent,
            dest,
            |rel| {
                rel.get(.."dialog/".len())
                    .is_some_and(|p| p.eq_ignore_ascii_case("dialog/"))
                    && crate::util::ends_with_ignore_case(rel, ".ogg")
            },
            &mut exported,
        )?;
    }
    Ok(exported)
}

/// PTF patch-table file name: `<table>__<mod>.xml` (or `.tbl`).
/// Anything else under `Libs/Tables` carries a vanilla table
/// name and shadows the base game's table of that name.
fn is_patch_table_name(rel: &str) -> bool {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    stem.contains("__")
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

fn pack_loose_data(mod_data: &ModData, game_dir: &str) -> Result<Vec<PathBuf>> {
    let data = mod_data_dir(game_dir, &mod_data.id);
    if !data.is_dir() {
        return Ok(Vec::new());
    }
    let has_loose = any_file(&data, |f| {
        f.strip_prefix(&data)
            .is_ok_and(|r| loose_data_included(&data, &r.to_string_lossy().replace('\\', "/")))
    });
    if !has_loose {
        // Already packed by an earlier export (loose sources are
        // removed after packing): carry data.pak so stale-prune
        // does not delete the mod's only copy.
        let dest = data.join("data.pak");
        return Ok(if dest.is_file() {
            vec![dest]
        } else {
            Vec::new()
        });
    }
    // Collect entries ourselves so each loose patch-table XML
    // gets its 0-byte .tbl shadow generated into the pak (unless
    // the mod already ships one). Vanilla-named table XML gets
    // no shadow: it crashes startup (see loose_data_included).
    let mut files = Vec::new();
    crate::pak::collect_files(&data, &mut files);
    files.sort();
    let dest = data.join("data.pak");
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    // Carry entries packed by an earlier export (their loose
    // sources are gone); new loose files override by path.
    if dest.is_file() {
        let mut carried = Vec::new();
        let _ = crate::pak::read_entries_each(
            &dest,
            |_| true,
            |name, data| {
                if let Some(Ok(data)) = data {
                    carried.push((name.to_owned(), data));
                }
            },
        );
        entries.extend(carried);
    }
    for file in &files {
        if *file == dest {
            continue;
        }
        let rel = file
            .strip_prefix(&data)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        if loose_data_included(&data, &rel) {
            entries.retain(|(n, _)| !n.eq_ignore_ascii_case(&rel));
            entries.push((rel, std::fs::read(file)?));
        }
    }
    let existing: Vec<String> = entries.iter().map(|(n, _)| n.to_lowercase()).collect();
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
            .filter(|tbl| !existing.contains(&tbl.to_lowercase()))
            .map(|tbl| (tbl, Vec::new())),
    );
    crate::pak::write_pak(&dest, &entries)?;
    // Packed loose sources are removed (like localization
    // staging): the pak is the copy now, leaving both duplicates
    // every DDS/script in the folder. Only files that went into
    // the pak; excluded files (binary .tbl etc.) stay.
    for file in &files {
        if *file == dest {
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
    Ok(vec![dest])
}

fn prune_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.filter_map(|e| e.ok().map(|e| e.path())) {
            if entry.is_dir() {
                prune_empty_dirs(&entry);
                let _ = std::fs::remove_dir(&entry);
            }
        }
    }
}
