//! Conflict checker (`ConflictScanner/Report/Prefs`, `WorkshopTitles`).

use crate::error::Result;
use crate::pak::{collect_files, entry_names};
use crate::paths::{is_stage_inner, is_stage_rel};
use crate::props::Properties;
use crate::util::{datetime_string, os_string, unescape_xml};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub use crate::steam::KCD2_APP_ID_STR as KCD2_WORKSHOP_ID;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Local,
    Workshop,
}

impl Source {
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Source::Local => "Local",
            Source::Workshop => "Workshop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModRef {
    pub source: Source,
    pub folder: String,
    pub name: String,
}

impl ModRef {
    #[must_use]
    pub fn label(&self) -> String {
        format!("[{}] {}", self.source.label(), self.name)
    }
}

#[derive(Debug, Default, Clone)]
pub struct ScanResult {
    /// file -> sorted labels of mods shipping it (≥2 mods)
    pub conflicts: BTreeMap<String, Vec<String>>,
    pub mod_labels: Vec<String>,
    /// one label per scanned pak
    pub scanned_paks: Vec<String>,
    pub warnings: Vec<String>,
}

#[must_use]
pub fn workshop_dir(game_dir: &Path) -> Option<PathBuf> {
    let parent = game_dir.parent()?;
    if !parent
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("common"))
    {
        return None;
    }
    let dir = parent
        .parent()?
        .join("workshop/content")
        .join(KCD2_WORKSHOP_ID);
    dir.is_dir().then_some(dir)
}

#[must_use]
pub fn manifest_name(mod_dir: &Path) -> Option<String> {
    let bytes = std::fs::read(crate::paths::existing_child_ci(mod_dir, "mod.manifest")).ok()?;
    let text = crate::xml::decode_bytes(&bytes)?;
    // ascii-only: unicode lowercase can change byte lengths and break slicing
    let lo = text.to_ascii_lowercase();
    let start = lo.find("<name>")? + "<name>".len();
    let end = lo[start..].find("</name>")? + start;
    let name = unescape_xml(text[start..end].trim());
    (!name.is_empty()).then_some(name)
}

/// Scan roots; `resolve_name(source, folder, dir)` supplies display names
/// (manifest name / workshop title / fallback handled by caller).
/// Pak entries and loose files (under `Data/` / `Localization/`, outside
/// paks) both count; a loose `Data/Libs/Tables/x.xml` conflicts with a pak
/// entry `libs/tables/x.xml`.
pub fn scan(
    roots: &[(PathBuf, Source)],
    resolve_name: &dyn Fn(Source, &str, &Path) -> String,
) -> ScanResult {
    scan_inner(roots, resolve_name, None)
}

/// Scan only the named mod folders (loadout conflict check).
pub fn scan_only(
    roots: &[(PathBuf, Source)],
    only_folders: &BTreeSet<String>,
    resolve_name: &dyn Fn(Source, &str, &Path) -> String,
) -> ScanResult {
    scan_inner(roots, resolve_name, Some(only_folders))
}

fn scan_inner(
    roots: &[(PathBuf, Source)],
    resolve_name: &dyn Fn(Source, &str, &Path) -> String,
    only_folders: Option<&BTreeSet<String>>,
) -> ScanResult {
    let mut result = ScanResult::default();
    // file -> set of mod indices
    // FxHash map + small Vec per file (most files ship in one
    // mod): the BTreeMap/BTreeSet pair paid tree-node allocs
    // and string compares per entry at 100k-entry scale.
    // Conflicts land in a BTreeMap at the end, so output order
    // is unchanged.
    let mut by_file: crate::util::FastMap<String, Vec<usize>> = crate::util::FastMap::default();
    let mut mods: Vec<ModRef> = Vec::new();
    let mut pak_labels: Vec<(usize, String)> = Vec::new();

    for (root, source) in roots {
        let subdirs: Vec<PathBuf> = match std::fs::read_dir(root) {
            Ok(rd) => rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect(),
            Err(e) => {
                result
                    .warnings
                    .push(format!("Cannot read {}: {e}", root.display()));
                continue;
            }
        };
        let subdirs = crate::util::sorted_unique(subdirs);
        for mod_dir in subdirs {
            let folder = os_string(mod_dir.file_name());
            let folder_lo = folder.to_lowercase();
            if folder_lo == "ptf" || folder_lo.starts_with("ptf_") || folder_lo.ends_with("_ptf") {
                continue;
            }
            if only_folders.is_some_and(|only| !only.contains(&folder)) {
                continue;
            }
            let mut files = Vec::new();
            collect_files(&mod_dir, &mut files);
            // only paks the game actually mounts: Mods/<mod>/Data/*.pak and
            // Mods/<mod>/Localization/*.pak (not _stage, backups, nested)
            let paks: Vec<PathBuf> = files
                .iter()
                .filter(|f| {
                    if !f
                        .extension()
                        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("pak"))
                    {
                        return false;
                    }
                    let Ok(rel) = f.strip_prefix(&mod_dir) else {
                        return false;
                    };
                    let mut parts = rel.components();
                    let first = parts.next().map(std::path::Component::as_os_str);
                    parts.next().is_some()
                        && parts.next().is_none()
                        && first.is_some_and(|c| {
                            c.to_string_lossy().eq_ignore_ascii_case("data")
                                || c.to_string_lossy().eq_ignore_ascii_case("localization")
                        })
                })
                .cloned()
                .collect();
            let paks = crate::util::sorted_unique(paks);
            let mut mod_index: Option<usize> = None;
            macro_rules! mod_idx {
                () => {
                    *mod_index.get_or_insert_with(|| {
                        mods.push(ModRef {
                            source: *source,
                            folder: folder.clone(),
                            name: resolve_name(*source, &folder, &mod_dir),
                        });
                        mods.len() - 1
                    })
                };
            }
            for pak in paks {
                let entries = match entry_names(&pak) {
                    Ok(e) => e,
                    Err(e) => {
                        result
                            .warnings
                            .push(format!("Cannot read {}: {e}", os_string(pak.file_name())));
                        continue;
                    }
                };
                let mount = os_string(pak.parent().and_then(|d| d.file_name())).to_lowercase();
                let pak_stem_lo = os_string(pak.file_stem()).to_lowercase();
                // key by mount point so Data and Localization entries (and
                // different languages) never conflate; patch tables merge
                // in game, so they never conflict
                // Consume the owned entry names and normalize in
                // place instead of replace+trim+lowercase+format
                // allocating four strings per pak entry.
                let normalized: Vec<String> = entries
                    .into_iter()
                    .map(|mut n| {
                        if n.contains('\\') {
                            n = n.replace('\\', "/");
                        }
                        let trimmed = n.trim_start_matches("./").trim_start_matches('/').len();
                        if trimmed < n.len() {
                            n.drain(..n.len() - trimmed);
                        }
                        if n.is_ascii() {
                            n.make_ascii_lowercase();
                        } else {
                            n = n.to_lowercase();
                        }
                        n
                    })
                    .filter(|n| {
                        !n.is_empty()
                            && !is_patch_table(n)
                            && (mount == "localization" || !is_stage_inner(n))
                    })
                    .map(|mut n| {
                        // Prefix in place: format! allocated a
                        // second string and dropped the first.
                        if mount == "localization" {
                            n.insert_str(0, &format!("localization/{pak_stem_lo}/"));
                        } else {
                            n.insert_str(0, "data/");
                        }
                        n
                    })
                    .collect();
                if normalized.is_empty() {
                    continue;
                }
                let idx = mod_idx!();
                let stem = os_string(pak.file_stem());
                pak_labels.push((idx, stem));
                for entry in normalized {
                    let indices = by_file.entry(entry).or_default();
                    if !indices.contains(&idx) {
                        indices.push(idx);
                    }
                }
            }
            // loose files outside paks (roadmap: loose-file conflicts);
            // same walk as above, no second directory traversal
            for file in &files {
                let Ok(rel) = file.strip_prefix(&mod_dir) else {
                    continue;
                };
                // Normalize in place like pak entries above
                // (replace+lowercase allocated twice more).
                let mut rel = rel.to_string_lossy().into_owned();
                if rel.contains('\\') {
                    rel = rel.replace('\\', "/");
                }
                if rel.is_ascii() {
                    rel.make_ascii_lowercase();
                } else {
                    rel = rel.to_lowercase();
                }
                let Some(entry) = loose_entry(&rel) else {
                    continue;
                };
                let idx = mod_idx!();
                let indices = by_file.entry(entry).or_default();
                if !indices.contains(&idx) {
                    indices.push(idx);
                }
            }
        }
    }

    // disambiguate identical labels with {folder}
    let mut label_counts: crate::util::FastMap<String, usize> = crate::util::FastMap::default();
    for m in &mods {
        *label_counts.entry(m.label()).or_default() += 1;
    }
    let labels: Vec<String> = mods
        .iter()
        .map(|m| {
            let label = m.label();
            if label_counts[&label] > 1 {
                format!("{label} {{{}}}", m.folder)
            } else {
                label
            }
        })
        .collect();

    // Sort the conflict subset so output order never depends
    // on hash iteration (result.conflicts is a BTreeMap, but
    // keep the determinism explicit and local).
    let mut conflict_files: Vec<(String, Vec<usize>)> = by_file
        .into_iter()
        .filter(|(_, indices)| indices.len() >= 2)
        .collect();
    conflict_files.sort_by(|a, b| a.0.cmp(&b.0));
    for (file, indices) in conflict_files {
        let ls: Vec<String> = indices.iter().map(|i| labels[*i].clone()).collect();
        result
            .conflicts
            .insert(file, crate::util::sorted_unique(ls));
    }
    result.scanned_paks = crate::util::sorted_unique(
        pak_labels
            .iter()
            .map(|(idx, stem)| {
                let name_nospace = mods[*idx].name.replace(' ', "").to_lowercase();
                let stem_nospace = stem.replace(' ', "").to_lowercase();
                if stem_nospace.contains(&name_nospace) {
                    labels[*idx].clone()
                } else {
                    format!("{} ({stem})", labels[*idx])
                }
            })
            .collect(),
    );
    result.mod_labels = crate::util::sorted_unique(labels);
    result
}

/// Normalize a loose mod file to the pak-entry namespace, or `None` when
/// the game would not load it loose (root files, staging, patch tables
/// which merge instead of conflicting, the paks themselves).
fn loose_entry(rel_lower: &str) -> Option<String> {
    let mounted = rel_lower.starts_with("data/") || rel_lower.starts_with("localization/");
    (mounted
        && !crate::util::ends_with_ignore_case(rel_lower, ".pak")
        && !is_stage_rel(rel_lower)
        && !is_patch_table(rel_lower))
    .then(|| rel_lower.to_owned())
}

fn is_patch_table(normalized_entry: &str) -> bool {
    crate::validate::is_patch_table_name(normalized_entry)
        && crate::util::ends_with_ignore_case(normalized_entry, ".xml")
}

#[derive(Debug, Clone)]
pub struct ConflictReport {
    pub groups: Vec<(Vec<String>, Vec<String>)>, // (mods, files)
    pub mods_scanned: usize,
    pub conflicting_files: usize,
    pub conflicting_mods: usize,
    pub hidden_files: usize,
    pub all_mods: Vec<String>,
    pub whitelist: BTreeSet<String>,
}

impl ConflictReport {
    pub fn from_scan(scan: &ScanResult, whitelist: &BTreeSet<String>) -> Self {
        let mut hidden = 0;
        let mut by_mods: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();
        let mut conflicting_mods = BTreeSet::new();
        for (file, mods) in &scan.conflicts {
            if mods.iter().any(|m| whitelist.contains(m)) {
                hidden += 1;
                continue;
            }
            for m in mods {
                if !conflicting_mods.contains(m) {
                    conflicting_mods.insert(m.clone());
                }
            }
            match by_mods.get_mut(mods) {
                Some(files) => files.push(file.clone()),
                None => {
                    by_mods.insert(mods.clone(), vec![file.clone()]);
                }
            }
        }
        let conflicting_files: usize = by_mods.values().map(Vec::len).sum();
        let mut groups: Vec<(Vec<String>, Vec<String>)> = by_mods.into_iter().collect();
        for (_, files) in &mut groups {
            files.sort();
        }
        groups.sort_by(|a, b| {
            b.1.len()
                .cmp(&a.1.len())
                .then_with(|| a.0.join(",").cmp(&b.0.join(",")))
        });
        ConflictReport {
            groups,
            mods_scanned: scan.scanned_paks.len(),
            conflicting_files,
            conflicting_mods: conflicting_mods.len(),
            hidden_files: hidden,
            all_mods: scan.mod_labels.clone(),
            whitelist: whitelist.clone(),
        }
    }

    #[must_use]
    pub fn to_text(&self, generated_at: &str) -> String {
        let dashes = "-".repeat(60);
        let mut out = format!(
            "KCD2 Mod Conflict Report\nDate: {generated_at}\nMods scanned: {}\nConflicts: {} files\n",
            self.mods_scanned, self.conflicting_files
        );
        if self.hidden_files > 0 {
            let _ = writeln!(out, "Hidden by whitelist: {} files", self.hidden_files);
        }
        out.push_str(&dashes);
        out.push('\n');
        if self.groups.is_empty() {
            out.push_str("No conflicts detected.\n\nScanned mods:\n");
            for m in &self.all_mods {
                let tag = if self.whitelist.contains(m) {
                    "  (whitelisted)"
                } else {
                    ""
                };
                let _ = writeln!(out, "  - {m}{tag}");
            }
            return out;
        }
        let _ = writeln!(
            out,
            "{} conflicting mods, {} overlapping files",
            self.conflicting_mods, self.conflicting_files
        );
        for (i, (mods, files)) in self.groups.iter().enumerate() {
            out.push_str(&dashes);
            out.push('\n');
            let _ = writeln!(out, "Conflict group #{}", i + 1);
            for m in mods {
                let _ = writeln!(out, "  > {m}");
            }
            let _ = write!(out, "\n  Overlapping files ({}):\n", files.len());
            for f in files {
                let _ = writeln!(out, "    {f}");
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct ConflictPrefs {
    pub whitelist: BTreeSet<String>,
    pub lookup_workshop_names: bool,
}

impl Default for ConflictPrefs {
    fn default() -> Self {
        ConflictPrefs {
            whitelist: BTreeSet::new(),
            lookup_workshop_names: true,
        }
    }
}

impl ConflictPrefs {
    pub fn load(path: &Path) -> Self {
        let props = Properties::load(path);
        ConflictPrefs {
            whitelist: props.get("whitelist").map_or_else(BTreeSet::new, |w| {
                w.lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            }),
            lookup_workshop_names: props
                .get("lookupWorkshopNames")
                .is_none_or(|v| v.eq_ignore_ascii_case("true")),
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        let mut whitelist = String::new();
        for (i, label) in self.whitelist.iter().enumerate() {
            if i > 0 {
                whitelist.push('\n');
            }
            whitelist.push_str(label);
        }
        props.set("whitelist", whitelist);
        props.set(
            "lookupWorkshopNames",
            self.lookup_workshop_names.to_string(),
        );
        props.save_atomic(path, "ModForge conflict checker")
    }
}

/// Plain fn pointer: the only fetcher is `fetch_workshop_title`
/// (plus test stubs), nothing captures state.
pub type TitleFetcher = fn(&str) -> Option<String>;

/// Steam Workshop title cache (`workshop-titles.properties`).
pub struct WorkshopTitles {
    cache: Properties,
    path: PathBuf,
    dirty: bool,
    pub fetcher: Option<TitleFetcher>,
}

impl std::fmt::Debug for WorkshopTitles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkshopTitles")
            .field("path", &self.path)
            .field("dirty", &self.dirty)
            .field("has_fetcher", &self.fetcher.is_some())
            .finish_non_exhaustive()
    }
}

impl WorkshopTitles {
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        WorkshopTitles {
            cache: Properties::load(&path),
            path,
            dirty: false,
            fetcher: None,
        }
    }
    pub fn with_http(path: PathBuf) -> Self {
        let mut t = Self::load(path);
        t.fetcher = Some(fetch_workshop_title);
        t
    }
    pub fn title(&mut self, id: &str) -> Option<String> {
        if id.is_empty() || id.len() > 20 || !id.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if let Some(cached) = self.cache.get(id) {
            return Some(cached.to_owned());
        }
        let title = self.fetcher.as_ref().and_then(|f| f(id))?;
        self.cache.set(id, title.clone());
        self.dirty = true;
        Some(title)
    }
    pub fn flush(&mut self) {
        if self.dirty {
            // Cache only: a failed save just re-fetches titles
            // next time, never worth failing the scan over.
            let _ = self.cache.save(&self.path, "ModForge workshop titles");
            self.dirty = false;
        }
    }
}

#[must_use]
pub fn parse_workshop_title(html: &str) -> Option<String> {
    let lo = html.to_ascii_lowercase();
    let marker = "steam workshop::";
    let title_start = lo.find("<title>")?;
    let start = lo[title_start..].find(marker)? + title_start + marker.len();
    let end = lo[start..].find("</title>")? + start;
    let title = unescape_xml(html[start..end].trim()).replace("&#39;", "'");
    (!title.is_empty()).then_some(title)
}

#[cfg(feature = "update-check")]
fn fetch_workshop_title(id: &str) -> Option<String> {
    let url = format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}");
    parse_workshop_title(&crate::update::get_text(&url, None)?)
}

/// Without the `update-check` feature there is no TLS stack linked,
/// so workshop titles come from the cache only.
#[cfg(not(feature = "update-check"))]
const fn fetch_workshop_title(_id: &str) -> Option<String> {
    None
}

impl ConflictReport {
    /// Machine-readable form for `--conflicts --json`; same
    /// verdicts as [`ConflictReport::to_text`].
    #[must_use]
    pub fn to_json(&self) -> String {
        let groups: Vec<serde_json::Value> = self
            .groups
            .iter()
            .map(|(mods, files)| serde_json::json!({"mods": mods, "files": files}))
            .collect();
        serde_json::json!({
            "modsScanned": self.mods_scanned,
            "conflictingFiles": self.conflicting_files,
            "conflictingMods": self.conflicting_mods,
            "hiddenFiles": self.hidden_files,
            "allMods": self.all_mods,
            "groups": groups,
        })
        .to_string()
    }
}

#[must_use]
pub fn report_now(report: &ConflictReport) -> String {
    report.to_text(&datetime_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pak::write_pak;

    use crate::util::temp_dir as temp;

    #[test]
    fn scan_conflicts() {
        let dir = temp("conflicts");
        let mods = dir.join("Mods");
        for (folder, entries) in [
            ("mod_a", vec![("Libs/Tables/item.xml", "a"), ("x.dds", "1")]),
            ("mod_b", vec![("libs\\tables\\ITEM.xml", "b")]),
            ("mod_c", vec![("Libs/Tables/item__mod_c.xml", "patch only")]),
            ("ptf_skip", vec![("Libs/Tables/item.xml", "s")]),
        ] {
            let d = mods.join(folder).join("Data");
            std::fs::create_dir_all(&d).unwrap();
            write_pak(
                &d.join(format!("{folder}.pak")),
                &entries
                    .iter()
                    .map(|(n, c)| (n.to_string(), c.as_bytes().to_vec()))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            std::fs::write(
                mods.join(folder).join("mod.manifest"),
                format!("<kcd_mod><info><name>{folder} name</name></info></kcd_mod>"),
            )
            .unwrap();
        }
        let resolver = |_: Source, folder: &str, dir: &Path| {
            manifest_name(dir).unwrap_or_else(|| folder.to_owned())
        };
        let result = scan(&[(mods, Source::Local)], &resolver);
        assert_eq!(result.conflicts.len(), 1);
        let mods_in_conflict = &result.conflicts["data/libs/tables/item.xml"];
        assert_eq!(mods_in_conflict.len(), 2);
        let report = ConflictReport::from_scan(&result, &BTreeSet::new());
        assert_eq!(report.conflicting_files, 1);
        assert!(report.to_text("now").contains("Conflict group #1"));
        let whitelist: BTreeSet<String> = [mods_in_conflict[0].clone()].into_iter().collect();
        let hidden = ConflictReport::from_scan(&result, &whitelist);
        assert_eq!(hidden.hidden_files, 1);
        assert!(hidden.to_text("now").contains("No conflicts detected."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loose_files_conflict_with_paks_and_scan_only_filters() {
        let dir = temp("conflicts-loose");
        let mods = dir.join("Mods");
        // mod_a ships it in a pak, mod_b loose under Data/, mod_c loose patch table (merges)
        let a = mods.join("mod_a/Data");
        std::fs::create_dir_all(&a).unwrap();
        write_pak(
            &a.join("mod_a.pak"),
            &[("Libs/Tables/item.xml".into(), b"a".to_vec())],
        )
        .unwrap();
        for (folder, rel) in [
            ("mod_b", "Data/Libs/Tables/item.xml"),
            ("mod_c", "Data/Libs/Tables/item__mod_c.xml"),
            ("mod_d", "readme.txt"),
        ] {
            let f = mods.join(folder).join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        let resolver = |_: Source, folder: &str, _: &Path| folder.to_owned();
        let result = scan(&[(mods.clone(), Source::Local)], &resolver);
        assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
        assert_eq!(result.conflicts["data/libs/tables/item.xml"].len(), 2);
        // loadout check: only mod_b active -> no conflict
        let only: BTreeSet<String> = ["mod_b".to_owned()].into_iter().collect();
        let filtered = scan_only(&[(mods, Source::Local)], &only, &resolver);
        assert!(filtered.conflicts.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workshop_titles() {
        assert_eq!(
            parse_workshop_title("<title>Steam Workshop::Cool &amp; Mod</title>").as_deref(),
            Some("Cool & Mod")
        );
        let dir = temp("titles");
        let path = dir.join("workshop-titles.properties");
        let mut titles = WorkshopTitles::load(path.clone());
        assert_eq!(titles.title("not-a-number"), None);
        titles.fetcher = Some(|id| Some(format!("Title {id}")));
        assert_eq!(titles.title("123").as_deref(), Some("Title 123"));
        titles.flush();
        let mut again = WorkshopTitles::load(path);
        assert_eq!(again.title("123").as_deref(), Some("Title 123"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
