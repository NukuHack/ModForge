//! Pak merge: consolidate one mod's many Data paks into a
//! single-pak mod (Steam Workshop allows one `.pak` in
//! `Data/` per mod; the game itself allows many).
//!
//! Each pak becomes a [`MergeSource`] with its own item/icon
//! pools parsed from that pak only, plus one loose-files
//! source (loose `Data/` files, loose `Localization/`
//! files, root files) so consolidation packs those in too.
//! Config, localization text and manifest fields belong to
//! the mod once and seed the output as base pools — they
//! never self-conflict per pak. Everything else is the
//! ordinary mod merge: item-attribute conflicts, detailed
//! .adb/XML/Lua merge, identical dedupe, split-DDS units,
//! the 0-byte `.tbl` guard, loose strategies, provenance.
//!
//! Source order is pak load order: Data paks alphabetical
//! by filename (case-insensitive; nested paks after
//! top-level ones, root paks after Data paks), loose files
//! last — so the *whatever* strategy's last-wins matches
//! what the game would load from the multi-pak mod.

use super::{
    build_sources_with_options_progress, plan_sources_with_options_progress, Choice, ConflictKey,
    LooseStrategy, MergeBuildError, MergeCancelled, MergeMeta, MergeOptions, MergeProgressSink,
};
use super::{MergeOutput, MergeSource, ModMergePlan, SourceRoot};
use crate::inventory::ModContentCounts;
use crate::model::{CarriedEntry, ModData};
use crate::paths::{child_dirs_ci, is_stage_inner, mod_folder};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What one pak-merge source is, for the GUI panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PakSourceKind {
    Pak,
    Loose,
}

/// One pak-merge source as listed before Analyze: label
/// (pak filename / "Loose files") and its all-kinds
/// inventory counts, from pak central directories only.
#[derive(Debug, Clone)]
pub struct PakSourceSummary {
    pub label: String,
    pub kind: PakSourceKind,
    pub content: ModContentCounts,
    /// Whether this source is part of what consolidation
    /// must merge: every pak, and loose files only when
    /// Data/root loose files exist (loose Localization
    /// alone does not make a single-pak mod multi-pak).
    pub consolidates: bool,
}

/// Is pak merge worth offering for these sources? Two or
/// more consolidating sources, or loose Data content with
/// no pak at all (consolidation creates the single pak).
#[must_use]
pub fn pak_merge_worthwhile(summary: &[PakSourceSummary]) -> bool {
    summary.iter().filter(|s| s.consolidates).count() >= 2
        || (summary.iter().all(|s| s.kind != PakSourceKind::Pak)
            && summary.iter().any(|s| s.consolidates))
}

/// Discovered pak-merge inputs for one mod folder.
struct Discovery {
    folder: PathBuf,
    /// Pak files in merge (load) order, with a nested flag
    /// (only `Data/*.pak` mounts in game; a nested pak is
    /// merged as a source and warned about, never dropped).
    paks: Vec<(PathBuf, bool)>,
    loose_roots: Vec<SourceRoot>,
    loose_inventory_roots: Vec<(PathBuf, String)>,
    has_loose: bool,
    loose_consolidates: bool,
}

fn is_pak(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The mod's folder: where it was loaded from, else the
/// installed folder resolved by id.
fn resolve_folder(mod_data: &ModData, game_dir: &str) -> PathBuf {
    match &mod_data.source_folder {
        Some(folder) if folder.is_dir() => folder.clone(),
        _ => mod_folder(game_dir, &mod_data.id),
    }
}

fn discover(mod_data: &ModData, game_dir: &str) -> Discovery {
    let folder = resolve_folder(mod_data, game_dir);
    let data_dirs = child_dirs_ci(&folder, "Data");
    let loc_dirs = child_dirs_ci(&folder, "Localization");

    // Data paks: top-level first (the ones the game
    // mounts), nested after; alphabetical by filename
    // within each group — pak load order.
    let mut top: Vec<PathBuf> = Vec::new();
    let mut nested: Vec<PathBuf> = Vec::new();
    let mut has_loose_data = false;
    for dir in &data_dirs {
        let mut files = Vec::new();
        crate::pak::collect_files(dir, &mut files);
        for file in files {
            let Ok(rel) = file.strip_prefix(dir) else {
                continue;
            };
            let rel_s = crate::util::slash_path(rel);
            if is_stage_inner(&rel_s) {
                continue;
            }
            if is_pak(&file) {
                if rel_s.contains('/') {
                    nested.push(file);
                } else {
                    top.push(file);
                }
            } else {
                has_loose_data = true;
            }
        }
    }
    let by_name = |a: &PathBuf, b: &PathBuf| {
        file_name(a)
            .to_ascii_lowercase()
            .cmp(&file_name(b).to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    };
    top.sort_by(by_name);
    nested.sort_by(by_name);
    let mut paks: Vec<(PathBuf, bool)> = top.into_iter().map(|p| (p, false)).collect();
    paks.extend(nested.into_iter().map(|p| (p, true)));
    // Root paks count as Data in merge discovery; merge
    // them as sources too rather than dropping them.
    let mut root_paks: Vec<PathBuf> = std::fs::read_dir(&folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && is_pak(p))
                .collect()
        })
        .unwrap_or_default();
    root_paks.sort_by(by_name);
    paks.extend(root_paks.into_iter().map(|p| (p, false)));

    // Loose roots: Data trees, Localization trees, root
    // files. Localization loose files ride along so
    // unrepresented localization entries are not lost;
    // they alone do not make the mod multi-pak.
    let mut loose_roots: Vec<SourceRoot> = Vec::new();
    let mut loose_inventory_roots: Vec<(PathBuf, String)> = Vec::new();
    for dir in &data_dirs {
        loose_roots.push(SourceRoot::LooseTree {
            top: "Data".into(),
            dir: dir.clone(),
        });
        loose_inventory_roots.push((dir.clone(), "Data".into()));
    }
    let mut has_loose_loc = false;
    for dir in &loc_dirs {
        let mut files = Vec::new();
        crate::pak::collect_files(dir, &mut files);
        has_loose_loc |= !files.is_empty();
        // Localization paks are not Data paks and stay as
        // they are; their unrepresented entries still need
        // a candidate root or consolidation would drop
        // them, so the tree root expands paks through the
        // loose source's candidate walk — represented
        // entries drop in classification as in mod merge.
        loose_roots.push(SourceRoot::PakTree {
            top: "Localization".into(),
            dir: dir.clone(),
        });
        loose_inventory_roots.push((dir.clone(), "Localization".into()));
    }
    let has_root_files = std::fs::read_dir(&folder).is_ok_and(|rd| {
        rd.filter_map(|e| e.ok().map(|e| e.path())).any(|p| {
            p.is_file()
                && !is_pak(&p)
                && !matches!(
                    file_name(&p).to_ascii_lowercase().as_str(),
                    "mod.manifest" | "mod.cfg" | "merge-provenance.txt"
                )
        })
    });
    loose_roots.push(SourceRoot::RootFiles {
        dir: folder.clone(),
    });
    loose_inventory_roots.push((folder.clone(), String::new()));

    Discovery {
        folder,
        paks,
        loose_roots,
        loose_inventory_roots,
        has_loose: has_loose_data || has_loose_loc || has_root_files,
        loose_consolidates: has_loose_data || has_root_files,
    }
}

/// The pak-merge sources of one mod as listed in the GUI
/// before Analyze (cheap: pak central directories only,
/// no pool parsing). Same order and labels as
/// [`pak_merge_sources`].
#[must_use]
pub fn pak_merge_summary(mod_data: &ModData, game_dir: &str) -> Vec<PakSourceSummary> {
    let discovery = discover(mod_data, game_dir);
    let mut summary: Vec<PakSourceSummary> = discovery
        .paks
        .iter()
        .map(|(pak, _)| PakSourceSummary {
            label: file_name(pak),
            kind: PakSourceKind::Pak,
            content: crate::inventory::collect_pak_inventory(pak, "Data").counts,
            consolidates: true,
        })
        .collect();
    // Paks disk no longer has but memory does (folder
    // deleted after a full load): reconstructed sources,
    // same order sources_from builds them.
    for name in memory_pak_names(mod_data) {
        if !summary.iter().any(|s| s.label.eq_ignore_ascii_case(&name)) {
            summary.push(PakSourceSummary {
                content: memory_pak_counts(mod_data, &name),
                label: name,
                kind: PakSourceKind::Pak,
                consolidates: true,
            });
        }
    }
    let memory_loose = mod_data.carried.iter().any(|entry| entry.top() != "Data");
    if discovery.has_loose || memory_loose {
        summary.push(PakSourceSummary {
            label: "Loose files".into(),
            kind: PakSourceKind::Loose,
            content: crate::inventory::collect_loose_inventory(&discovery.loose_inventory_roots)
                .counts,
            consolidates: discovery.loose_consolidates,
        });
    }
    summary
}

/// Data pak filenames the in-memory mod knows: carried
/// origins plus item/icon origin paks (pools track their
/// origin pak at load, so per-pak reconstruction after
/// folder deletion is exact, not a fallback).
fn memory_pak_names(base: &ModData) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name.to_owned());
        }
    };
    for entry in &base.carried {
        if entry.top() == "Data"
            && let Some(name) = entry.origin_pak_name()
        {
            push(name);
        }
    }
    for item in &base.items {
        if let Some(name) = item.path.pak() {
            push(name);
        }
    }
    for icon in base.icons() {
        if let Some(name) = icon.path.pak() {
            push(name);
        }
    }
    names.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(a, b));
    names
}

/// Inventory counts of one memory-reconstructed pak:
/// distinct dests across items/icons/carried, split-DDS
/// parts one unit, matching disk inventory counting.
fn memory_pak_counts(base: &ModData, pak_name: &str) -> ModContentCounts {
    let mut units: std::collections::BTreeMap<String, crate::inventory::ContentKind> =
        std::collections::BTreeMap::new();
    let mut add = |dest: &str| {
        let kind = crate::inventory::classify_content(dest);
        let key = crate::files::split_dds_base_ref(dest)
            .unwrap_or(dest)
            .to_lowercase();
        units.entry(key).or_insert(kind);
    };
    for item in &base.items {
        if item
            .path
            .pak()
            .is_some_and(|p| p.eq_ignore_ascii_case(pak_name))
        {
            add(&format!("Data/{}", item.path.inner()));
        }
    }
    for icon in base.icons() {
        if icon
            .path
            .pak()
            .is_some_and(|p| p.eq_ignore_ascii_case(pak_name))
        {
            add(&format!("Data/{}", icon.path.inner()));
        }
    }
    for entry in &base.carried {
        if entry.top() == "Data"
            && entry
                .origin_pak_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(pak_name))
        {
            add(&entry.dest);
        }
    }
    let mut counts = ModContentCounts::default();
    for kind in units.values() {
        counts.add(*kind);
    }
    counts
}

fn new_source_data(base: &ModData, id: &str, label: &str) -> ModData {
    let mut data = ModData::new(
        id,
        label,
        "",
        &base.author,
        &base.mod_version,
        &base.created_on,
    );
    data.supports_game_versions
        .clone_from(&base.supports_game_versions);
    data.modifies_level = base.modifies_level;
    data
}

fn distinct_source_id(used_ids: &mut Vec<String>, stem: &str) -> String {
    let mut id = super::sanitize_modid(stem);
    if used_ids.contains(&id) {
        let mut n = 2;
        while used_ids.contains(&format!("{id}_{n}")) {
            n += 1;
        }
        id = format!("{id}_{n}");
    }
    used_ids.push(id.clone());
    id
}

/// Full-loaded original: base pools + manifest fields.
fn pak_merge_base(mod_data: &ModData) -> ModData {
    let mut base = mod_data.clone();
    base.ensure_content_loaded(crate::services::IconLoading::All);
    base
}

/// Build the merge sources for one mod's paks: one source
/// per pak (items + icons parsed from that pak only,
/// inventory counts, unreadable pak warned + skipped
/// counted) plus the loose-files source when loose files
/// exist. Config/localization are NOT in any source;
/// [`plan_pak_merge`]/[`build_pak_merge`] seed them from
/// the full-loaded original.
#[must_use]
pub fn pak_merge_sources(mod_data: &ModData, game_dir: &str) -> Vec<MergeSource> {
    let base = pak_merge_base(mod_data);
    sources_from(&base, game_dir)
}

fn sources_from(base: &ModData, game_dir: &str) -> Vec<MergeSource> {
    let discovery = discover(base, game_dir);
    let mut sources: Vec<MergeSource> = Vec::new();
    let mut used_ids: Vec<String> = Vec::new();
    for (pak, nested) in &discovery.paks {
        let label = file_name(pak);
        let stem = pak
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "pak".into());
        // Distinct source id per pak (keep-all renames and
        // provenance refs derive from it): stem, deduped.
        let id = distinct_source_id(&mut used_ids, &stem);
        let mut data = new_source_data(base, &id, &label);
        let (items, skipped, templates) = crate::services::load_pak_items_counted(pak);
        data.items = items;
        data.set_icons(crate::services::index_icons_from_pak_mode(
            pak,
            crate::services::IconLoading::All,
        ));
        // Hold this pak's unrepresented entries too, so
        // analyze -> delete folder -> build still merges.
        let (carried, _, _) = crate::services::collect_carried_from_paks(
            &[(pak.clone(), "Data".into(), format!("Data/{label}"))],
            data.icons(),
        );
        data.carried = carried;
        let inventory = crate::inventory::collect_pak_inventory(pak, "Data");
        data.content = inventory.counts;
        data.pak_bytes = inventory.pak_bytes;
        data.largest_pak.clone_from(&inventory.largest_pak);
        data.skipped_pak_entries = skipped.max(inventory.unreadable_paks);
        let mut warnings = inventory.warnings;
        if let Some(warning) = crate::services::template_rows_warning(templates) {
            warnings.push(warning);
        }
        if let Some(warning) = crate::services::large_pak_warning(&inventory.largest_pak) {
            warnings.push(warning);
        }
        if *nested {
            warnings.push(format!(
                "'{label}' is nested under Data/ (only Data/*.pak mounts in game); its entries are merged as a pak source."
            ));
        }
        if skipped > 0 {
            warnings.push(format!(
                "'{label}': {skipped} pak entr{} could not be read and were skipped — the pak load is incomplete.",
                if skipped == 1 { "y" } else { "ies" }
            ));
        }
        sources.push(MergeSource {
            data,
            roots: vec![SourceRoot::Pak {
                top: "Data".into(),
                pak: pak.clone(),
            }],
            warnings,
        });
    }
    // Paks disk no longer has but memory does: rebuild
    // each source from its carried entries + the pool
    // rows whose origin pak it is. Exact split, no loss;
    // loose files ride the loose source's held bytes.
    let disk_labels: Vec<String> = discovery
        .paks
        .iter()
        .map(|(pak, _)| file_name(pak))
        .collect();
    for name in memory_pak_names(base) {
        if disk_labels.iter().any(|l| l.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let stem = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem)
            .to_owned();
        let id = distinct_source_id(&mut used_ids, &stem);
        let mut data = new_source_data(base, &id, &name);
        data.items = base
            .items
            .iter()
            .filter(|item| {
                item.path
                    .pak()
                    .is_some_and(|p| p.eq_ignore_ascii_case(&name))
            })
            .cloned()
            .collect();
        data.set_icons(
            base.icons()
                .iter()
                .filter(|icon| {
                    icon.path
                        .pak()
                        .is_some_and(|p| p.eq_ignore_ascii_case(&name))
                })
                .cloned()
                .collect(),
        );
        data.carried = base
            .carried
            .iter()
            .filter(|entry| {
                entry.top() == "Data"
                    && entry
                        .origin_pak_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(&name))
            })
            .cloned()
            .collect::<Vec<CarriedEntry>>();
        data.content = memory_pak_counts(base, &name);
        sources.push(MergeSource {
            data,
            roots: Vec::new(),
            warnings: vec![format!(
                "'{name}' was reconstructed from in-memory content (its folder is gone)."
            )],
        });
    }
    let memory_loose: Vec<CarriedEntry> = base
        .carried
        .iter()
        .filter(|entry| entry.top() != "Data")
        .cloned()
        .collect();
    if discovery.has_loose || !memory_loose.is_empty() || !base.held_loose.is_empty() {
        let mut data = new_source_data(base, "loose_files", "Loose files");
        data.content =
            crate::inventory::collect_loose_inventory(&discovery.loose_inventory_roots).counts;
        if data.content.is_empty() && !base.held_loose.is_empty() {
            // Folder gone: inventory from held dests.
            for held in &base.held_loose {
                data.content
                    .add(crate::inventory::classify_content(&held.dest));
            }
        }
        // Localization/root carried entries ride the loose
        // source: disk candidates win per dest, memory
        // fills a deleted Localization pak. Held loose
        // files ride it too, filling deleted loose files.
        data.carried = memory_loose;
        data.held_loose.clone_from(&base.held_loose);
        sources.push(MergeSource {
            data,
            roots: discovery.loose_roots,
            warnings: Vec::new(),
        });
    }
    let _ = &discovery.folder;
    sources
}

fn base_note(base: &ModData) -> String {
    let reconstructed = base
        .source_folder
        .as_ref()
        .is_some_and(|folder| !folder.is_dir())
        && (!base.carried.is_empty() || !base.held_loose.is_empty());
    format!(
        "Pak merge of '{}' ({}): config, localization and manifest carried from the original mod unchanged; the original folder was not modified.{}",
        base.title(),
        base.id,
        if reconstructed {
            " Pak sources were reconstructed from in-memory content (the folder is gone)."
        } else {
            ""
        }
    )
}

/// Analyze one mod's pak merge: what merges silently,
/// what conflicts between its paks, what looks odd.
#[must_use]
pub fn plan_pak_merge(mod_data: &ModData, game_dir: &str, loose: LooseStrategy) -> ModMergePlan {
    plan_pak_merge_with_progress(mod_data, game_dir, loose, None)
        .expect("no progress sink, cannot cancel")
}

/// [`plan_pak_merge`] with progress/cancel. Reading the
/// paks into sources is one step before the first
/// checkpoint (the merge phases checkpoint as usual).
pub fn plan_pak_merge_with_progress(
    mod_data: &ModData,
    game_dir: &str,
    loose: LooseStrategy,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    plan_pak_merge_with_options_progress(
        mod_data,
        game_dir,
        &MergeOptions::with_loose(loose),
        progress,
    )
}

/// [`plan_pak_merge_with_progress`] with [`MergeOptions`]
/// (fallback fill completes the base-seeded languages).
pub fn plan_pak_merge_with_options_progress(
    mod_data: &ModData,
    game_dir: &str,
    options: &MergeOptions,
    progress: Option<&MergeProgressSink>,
) -> Result<ModMergePlan, MergeCancelled> {
    let base = pak_merge_base(mod_data);
    let sources = sources_from(&base, game_dir);
    plan_sources_with_options_progress(&sources, game_dir, options, Some(&base), progress)
}

/// Build the consolidated single-pak mod. Fails while any
/// conflict is unresolved. The caller exports the output
/// with `single_data_pak` so it lands as exactly one
/// `Data/<modid>.pak`; the original mod is untouched.
pub fn build_pak_merge<S: std::hash::BuildHasher>(
    mod_data: &ModData,
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
) -> Result<MergeOutput, String> {
    match build_pak_merge_with_progress(mod_data, game_dir, choices, loose, meta, None) {
        Ok(out) => Ok(out),
        Err(MergeBuildError::Failed(message)) => Err(message),
        Err(MergeBuildError::Cancelled) => Err("merge cancelled".into()),
    }
}

/// [`build_pak_merge`] with progress/cancel.
pub fn build_pak_merge_with_progress<S: std::hash::BuildHasher>(
    mod_data: &ModData,
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    loose: LooseStrategy,
    meta: &MergeMeta,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    build_pak_merge_with_options_progress(
        mod_data,
        game_dir,
        choices,
        &MergeOptions::with_loose(loose),
        meta,
        progress,
    )
}

/// [`build_pak_merge_with_progress`] with [`MergeOptions`].
pub fn build_pak_merge_with_options_progress<S: std::hash::BuildHasher>(
    mod_data: &ModData,
    game_dir: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    options: &MergeOptions,
    meta: &MergeMeta,
    progress: Option<&MergeProgressSink>,
) -> Result<MergeOutput, MergeBuildError> {
    let base = pak_merge_base(mod_data);
    let sources = sources_from(&base, game_dir);
    if sources.is_empty() {
        return Err(format!(
            "'{}' has no Data paks or loose files to consolidate.",
            base.title()
        )
        .into());
    }
    build_sources_with_options_progress(
        &sources,
        game_dir,
        choices,
        options,
        meta,
        Some(&base),
        Some(&base_note(&base)),
        progress,
    )
}
