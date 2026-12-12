//! Conflict checker (`ConflictScanner/Report/Prefs`, `WorkshopTitles`).

use crate::error::Result;
use crate::pak::{collect_files, entry_names};
use crate::props::Properties;
use crate::util::{datetime_string, unescape_xml};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

pub const KCD2_WORKSHOP_ID: &str = "1771300";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Local,
    Workshop,
}

impl Source {
    pub fn label(&self) -> &'static str {
        match self {
            Source::Local => "Local",
            Source::Workshop => "Workshop",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModRef {
    pub source: Source,
    pub folder: String,
    pub name: String,
}

impl ModRef {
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
    /// every mod that contributed at least one pak entry
    pub mods: Vec<ModRef>,
}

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

pub fn manifest_name(mod_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(mod_dir.join("mod.manifest")).ok()?;
    let lo = text.to_lowercase();
    let start = lo.find("<name>")? + "<name>".len();
    let end = lo[start..].find("</name>")? + start;
    let name = unescape_xml(text[start..end].trim());
    (!name.is_empty()).then_some(name)
}

/// Scan roots; `resolve_name(source, folder, dir)` supplies display names
/// (manifest name / workshop title / fallback handled by caller).
pub fn scan(
    roots: &[(PathBuf, Source)],
    resolve_name: &dyn Fn(Source, &str, &Path) -> String,
) -> ScanResult {
    let mut result = ScanResult::default();
    // file -> set of mod indices
    let mut by_file: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut mods: Vec<ModRef> = Vec::new();
    let mut pak_labels: Vec<(usize, String)> = Vec::new();

    for (root, source) in roots {
        let mut subdirs: Vec<PathBuf> = match std::fs::read_dir(root) {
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
        subdirs.sort();
        for mod_dir in subdirs {
            let folder = mod_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if folder.to_lowercase().contains("ptf") {
                continue;
            }
            let mut files = Vec::new();
            if collect_files(&mod_dir, &mod_dir, &mut files).is_err() {
                result
                    .warnings
                    .push(format!("Cannot read {}: unreadable", mod_dir.display()));
                continue;
            }
            let mut paks: Vec<PathBuf> = files
                .into_iter()
                .filter(|f| {
                    f.extension()
                        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("pak"))
                })
                .collect();
            paks.sort();
            let mut mod_index: Option<usize> = None;
            for pak in paks {
                let entries = match entry_names(&pak) {
                    Ok(e) => e,
                    Err(e) => {
                        result.warnings.push(format!(
                            "Cannot read {}: {e}",
                            pak.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        ));
                        continue;
                    }
                };
                let normalized: Vec<String> = entries.iter().map(|n| n.to_lowercase()).collect();
                if normalized.is_empty() || normalized.iter().all(|n| is_patch_table(n)) {
                    continue;
                }
                let idx = *mod_index.get_or_insert_with(|| {
                    mods.push(ModRef {
                        source: *source,
                        folder: folder.clone(),
                        name: resolve_name(*source, &folder, &mod_dir),
                    });
                    mods.len() - 1
                });
                let stem = pak
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                pak_labels.push((idx, stem));
                for entry in normalized {
                    by_file.entry(entry).or_default().insert(idx);
                }
            }
        }
    }

    // disambiguate identical labels with {folder}
    let mut label_counts: HashMap<String, usize> = HashMap::new();
    for m in &mods {
        *label_counts.entry(m.label()).or_default() += 1;
    }
    let labels: Vec<String> = mods
        .iter()
        .map(|m| {
            if label_counts[&m.label()] > 1 {
                format!("{} {{{}}}", m.label(), m.folder)
            } else {
                m.label()
            }
        })
        .collect();

    for (file, indices) in by_file {
        if indices.len() >= 2 {
            let mut ls: Vec<String> = indices.iter().map(|i| labels[*i].clone()).collect();
            ls.sort();
            result.conflicts.insert(file, ls);
        }
    }
    result.mod_labels = {
        let mut v = labels.clone();
        v.sort();
        v.dedup();
        v
    };
    result.scanned_paks = {
        let mut v: Vec<String> = pak_labels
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
            .collect();
        v.sort();
        v.dedup();
        v
    };
    result.mods = mods;
    result
}

fn is_patch_table(normalized_entry: &str) -> bool {
    let base = normalized_entry
        .rsplit('/')
        .next()
        .unwrap_or(normalized_entry);
    base.contains("__") && base.ends_with(".xml")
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
                conflicting_mods.insert(m.clone());
            }
            by_mods.entry(mods.clone()).or_default().push(file.clone());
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

    pub fn to_text(&self, generated_at: &str) -> String {
        let dashes = "-".repeat(60);
        let mut out = format!(
            "KCD2 Mod Conflict Report\nDate: {generated_at}\nMods scanned: {}\nConflicts: {} files\n",
            self.mods_scanned, self.conflicting_files
        );
        if self.hidden_files > 0 {
            out.push_str(&format!(
                "Hidden by whitelist: {} files\n",
                self.hidden_files
            ));
        }
        out.push_str(&dashes);
        out.push('\n');
        if self.groups.is_empty() {
            out.push_str("No conflicts detected.\n\nScanned mods:\n");
            for m in &self.all_mods {
                out.push_str(&format!("  - {m}"));
                if self.whitelist.contains(m) {
                    out.push_str("  (whitelisted)");
                }
                out.push('\n');
            }
            return out;
        }
        out.push_str(&format!(
            "{} conflicting mods, {} overlapping files\n",
            self.conflicting_mods, self.conflicting_files
        ));
        for (i, (mods, files)) in self.groups.iter().enumerate() {
            out.push_str(&dashes);
            out.push('\n');
            out.push_str(&format!("Conflict group #{}\n", i + 1));
            for m in mods {
                out.push_str(&format!("  > {m}\n"));
            }
            out.push_str(&format!("\n  Overlapping files ({}):\n", files.len()));
            for f in files {
                out.push_str(&format!("    {f}\n"));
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
        let mut prefs = ConflictPrefs::default();
        if let Some(w) = props.get("whitelist") {
            prefs.whitelist = w
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
        if let Some(v) = props.get("lookupWorkshopNames") {
            prefs.lookup_workshop_names = v.eq_ignore_ascii_case("true");
        }
        prefs
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut props = Properties::default();
        props.set(
            "whitelist",
            self.whitelist
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
        );
        props.set(
            "lookupWorkshopNames",
            self.lookup_workshop_names.to_string(),
        );
        props.save_atomic(path, "ModForge conflict checker")
    }
}

pub type TitleFetcher = Box<dyn Fn(&str) -> Option<String> + Send>;

/// Steam Workshop title cache (`workshop-titles.properties`).
pub struct WorkshopTitles {
    cache: Properties,
    path: PathBuf,
    dirty: bool,
    pub fetcher: Option<TitleFetcher>,
}

impl WorkshopTitles {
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
        t.fetcher = Some(Box::new(fetch_workshop_title));
        t
    }
    pub fn title(&mut self, id: &str) -> Option<String> {
        if id.is_empty() || id.len() > 20 || !id.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if let Some(cached) = self.cache.get(id) {
            return Some(cached.to_string());
        }
        let title = self.fetcher.as_ref().and_then(|f| f(id))?;
        self.cache.set(id, title.clone());
        self.dirty = true;
        Some(title)
    }
    pub fn flush(&mut self) {
        if self.dirty {
            let _ = self.cache.save(&self.path, "ModForge workshop titles");
            self.dirty = false;
        }
    }
}

pub fn parse_workshop_title(html: &str) -> Option<String> {
    let lo = html.to_lowercase();
    let marker = "steam workshop::";
    let title_start = lo.find("<title>")?;
    let start = lo[title_start..].find(marker)? + title_start + marker.len();
    let end = lo[start..].find("</title>")? + start;
    let title = unescape_xml(html[start..end].trim()).replace("&#39;", "'");
    (!title.is_empty()).then_some(title)
}

fn fetch_workshop_title(id: &str) -> Option<String> {
    crate::update::ensure_crypto_provider();
    let url = format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}");
    let mut resp = ureq::get(&url)
        .header("User-Agent", "ModForge")
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .call()
        .ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    let body = resp.body_mut().read_to_string().ok()?;
    parse_workshop_title(&body)
}

pub fn report_now(report: &ConflictReport) -> String {
    report.to_text(&datetime_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pak::write_pak;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("modforge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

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
            manifest_name(dir).unwrap_or_else(|| folder.to_string())
        };
        let result = scan(&[(mods.clone(), Source::Local)], &resolver);
        assert_eq!(result.conflicts.len(), 1);
        let mods_in_conflict = &result.conflicts["libs/tables/item.xml"];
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
    fn workshop_titles() {
        assert_eq!(
            parse_workshop_title("<title>Steam Workshop::Cool &amp; Mod</title>").as_deref(),
            Some("Cool & Mod")
        );
        let dir = temp("titles");
        let path = dir.join("workshop-titles.properties");
        let mut titles = WorkshopTitles::load(path.clone());
        assert_eq!(titles.title("not-a-number"), None);
        titles.fetcher = Some(Box::new(|id| Some(format!("Title {id}"))));
        assert_eq!(titles.title("123").as_deref(), Some("Title 123"));
        titles.flush();
        let mut again = WorkshopTitles::load(path);
        assert_eq!(again.title("123").as_deref(), Some("Title 123"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
