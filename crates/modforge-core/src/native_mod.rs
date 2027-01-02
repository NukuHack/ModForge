//! Native (ASI/DLL) mod awareness — recognition only.
//!
//! KCD2's other mod half is native code: an Ultimate ASI
//! Loader proxy DLL (`dinput8.dll` & friends) beside
//! `WHGame.dll`/`KingdomCome.exe` in `Bin/<build>/` loads
//! every `.asi` beside it and in its `plugins/`/`scripts/`
//! subfolders; KCSE instead loads DLLs from
//! `Mods/<mod>/KCSE/Plugins/`. Each plugin usually carries
//! a same-stem `.ini` config. Layouts per the KCD2Tools /
//! DetourModKit READMEs and shipped ASI mods (Sound /
//! Animation Frameworks install exactly this way; some
//! mods put the loader + `.asi` in the game root instead).
//!
//! ModForge never builds, injects, hooks or executes any
//! of it. This module only: scans the known locations,
//! classifies what it finds, edits INI config text with
//! comments preserved, renames `.asi` ⇄ `.asi.disabled`
//! (the rename *is* the disable; the loader only picks up
//! the `.asi` extension), and plans an archive install
//! when — and only when — every entry's destination is
//! unambiguous. Native mods hook game internals, so they
//! are fragile across game patches and a prime crash
//! suspect; the report says so instead of guessing which
//! one crashed.

use crate::error::{Error, Result};
use crate::util::ends_with_ignore_case;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Proxy-DLL names Ultimate ASI Loader ships as. A file
/// with one of these names beside the game binary is
/// almost certainly the loader (or another proxy mod —
/// either way it loads native code at startup).
pub const LOADER_DLL_NAMES: &[&str] = &[
    "dinput8.dll",
    "dinput.dll",
    "version.dll",
    "winmm.dll",
    "d3d11.dll",
    "d3d12.dll",
    "dxgi.dll",
    "dsound.dll",
    "xinput1_3.dll",
    "xinput1_4.dll",
    "wininet.dll",
    "dbghelp.dll",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, const_enum::VariantName)]
#[name_case = "kebab-case"]
pub enum NativeKind {
    /// `.asi` plugin an ASI loader will load from here.
    Asi,
    /// `.asi.disabled` / `.dll.disabled`: renamed off.
    Disabled,
    /// Known ASI-loader proxy DLL name.
    LoaderDll,
    /// DLL under `Mods/<mod>/KCSE/Plugins/`.
    KcsePlugin,
    /// `.asi`/DLL where nothing loads it (mod root, pak
    /// entry, `Data/`): shipped but inert.
    InertBinary,
    /// Same-stem `.ini` config beside a native binary.
    IniConfig,
}

impl NativeKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Asi => "ASI plugin",
            Self::Disabled => "disabled (renamed)",
            Self::LoaderDll => "ASI loader (proxy DLL)",
            Self::KcsePlugin => "KCSE plugin DLL",
            Self::InertBinary => "native binary (nothing loads it here)",
            Self::IniConfig => "INI config",
        }
    }
    /// Would the game load this at startup (as far as the
    /// layout proves)?
    #[must_use]
    pub const fn loads(self) -> bool {
        matches!(self, Self::Asi | Self::LoaderDll | Self::KcsePlugin)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeEntry {
    /// Absolute (or game-dir-joined) path on disk.
    pub path: PathBuf,
    /// Game-relative, `/` separators.
    pub rel: String,
    pub kind: NativeKind,
    pub size: u64,
    /// Same-stem `.ini` beside this binary, when present.
    pub ini: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NativeReport {
    pub entries: Vec<NativeEntry>,
    /// Layout/fragility/conflict notes, sorted.
    pub warnings: Vec<String>,
    /// Framework runtimes recognised (detect-and-link-out).
    pub notes: Vec<String>,
}

impl NativeReport {
    #[must_use]
    pub fn to_text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::from(
            "Native (ASI/DLL) mods — recognition only; ModForge never builds, injects or runs these.\n\
             Native mods hook game internals: expect breakage after game patches, and when the game \
             crashes they are the first suspects (disable by renaming .asi to .asi.disabled and retest).\n",
        );
        if self.entries.is_empty() {
            out.push_str("None found in Bin/, the game root, or Mods/*/KCSE/Plugins/.\n");
        }
        for e in &self.entries {
            let _ = writeln!(
                out,
                "{} [{}] {} ({} bytes){}",
                if e.kind.loads() { "loads " } else { "inert " },
                e.kind.name(),
                e.rel,
                e.size,
                e.ini
                    .as_ref()
                    .map_or_else(String::new, |i| format!("; config {}", i.display())),
            );
        }
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        for w in &self.warnings {
            let _ = writeln!(out, "warning: {w}");
        }
        out
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Classify one game-relative (or mod-relative / pak-inner)
/// path as native content. `None` = ordinary data.
/// Context decides inertness: an `.asi` is only a plugin
/// in a loader folder (`Bin/<build>/`, its `plugins/` or
/// `scripts/`, or the game root beside a loader); a DLL
/// is only a plugin under `KCSE/Plugins/`.
#[must_use]
pub fn classify_native_path(rel: &str) -> Option<NativeKind> {
    let rel = rel.replace('\\', "/");
    let name = file_name(&rel);
    let lower_parts: Vec<String> = rel.split('/').map(str::to_ascii_lowercase).collect();
    let in_kcse_plugins = lower_parts
        .windows(2)
        .any(|w| w[0] == "kcse" && w[1] == "plugins");
    if ends_with_ignore_case(name, ".asi.disabled") || ends_with_ignore_case(name, ".dll.disabled")
    {
        return Some(NativeKind::Disabled);
    }
    if ends_with_ignore_case(name, ".asi") {
        let loader_folder = !rel.contains('/') || lower_parts.first().is_some_and(|p| p == "bin");
        return Some(if loader_folder && !in_kcse_plugins {
            NativeKind::Asi
        } else {
            NativeKind::InertBinary
        });
    }
    if ends_with_ignore_case(name, ".dll") {
        if in_kcse_plugins {
            return Some(NativeKind::KcsePlugin);
        }
        if LOADER_DLL_NAMES
            .iter()
            .any(|loader| name.eq_ignore_ascii_case(loader))
            && (!rel.contains('/') || lower_parts.first().is_some_and(|p| p == "bin"))
        {
            return Some(NativeKind::LoaderDll);
        }
        return Some(NativeKind::InertBinary);
    }
    None
}

/// Is this an `.ini` whose stem matches a native binary
/// stem (its config)? Pure name check.
#[must_use]
pub fn ini_stem_matches(ini_rel: &str, binary_rel: &str) -> bool {
    let stem = |rel: &str| {
        let name = file_name(rel);
        name.rsplit_once('.').map_or(name, |(s, _)| s).to_owned()
    };
    ends_with_ignore_case(ini_rel, ".ini") && stem(ini_rel).eq_ignore_ascii_case(&stem(binary_rel))
}

fn scan_dir(
    game_dir: &Path,
    dir: &Path,
    report: &mut NativeReport,
    inis: &mut Vec<(PathBuf, String)>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let rel = crate::util::rel_slash(&path, game_dir)
            .unwrap_or_else(|| crate::util::slash_path(&path));
        // The game itself is not a mod.
        if file_name(&rel).eq_ignore_ascii_case("WHGame.dll")
            || file_name(&rel).eq_ignore_ascii_case("KingdomCome.exe")
        {
            continue;
        }
        if ends_with_ignore_case(&rel, ".ini") {
            inis.push((path, rel));
            continue;
        }
        if let Some(kind) = classify_native_path(&rel) {
            report.entries.push(NativeEntry {
                path,
                rel,
                kind,
                size: meta.len(),
                ini: None,
            });
        }
    }
}

/// Scan the known native locations under a game dir.
/// Shallow by design (loader folders + KCSE plugin
/// folders + mod roots for inert binaries); never follows
/// symlinks, never reads binary content.
#[must_use]
pub fn scan_game_native(game_dir: &Path) -> NativeReport {
    let mut report = NativeReport::default();
    let mut inis: Vec<(PathBuf, String)> = Vec::new();
    // Game root (some mods install loader + .asi there).
    scan_dir(game_dir, game_dir, &mut report, &mut inis);
    // Bin/<build>/ and its plugins/scripts subfolders.
    for bin in crate::paths::child_dirs_ci(game_dir, "Bin") {
        let Ok(rd) = std::fs::read_dir(&bin) else {
            continue;
        };
        let mut builds: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        builds.sort();
        for build in builds {
            scan_dir(game_dir, &build, &mut report, &mut inis);
            for sub in ["plugins", "scripts"] {
                for dir in crate::paths::child_dirs_ci(&build, sub) {
                    scan_dir(game_dir, &dir, &mut report, &mut inis);
                }
            }
        }
    }
    // Mods/<mod>/ root (inert binaries) + KCSE/Plugins.
    for mods in crate::paths::child_dirs_ci(game_dir, "Mods") {
        let Ok(rd) = std::fs::read_dir(&mods) else {
            continue;
        };
        let mut mod_dirs: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        mod_dirs.sort();
        for mod_dir in mod_dirs {
            scan_dir(game_dir, &mod_dir, &mut report, &mut inis);
            for kcse in crate::paths::child_dirs_ci(&mod_dir, "KCSE") {
                for plugins in crate::paths::child_dirs_ci(&kcse, "Plugins") {
                    scan_dir(game_dir, &plugins, &mut report, &mut inis);
                }
            }
        }
    }
    // Pair same-folder same-stem INI configs; unpaired
    // INIs in loader folders are still listed (a config
    // whose binary was removed is exactly the leftover a
    // crash hunt wants named).
    let mut paired: Vec<bool> = vec![false; inis.len()];
    for entry in &mut report.entries {
        if entry.kind == NativeKind::IniConfig {
            continue;
        }
        for (i, (ini_path, ini_rel)) in inis.iter().enumerate() {
            let same_dir = ini_path.parent() == entry.path.parent();
            if same_dir && ini_stem_matches(ini_rel, &entry.rel) {
                entry.ini = Some(ini_path.clone());
                paired[i] = true;
            }
        }
    }
    for (i, (ini_path, ini_rel)) in inis.into_iter().enumerate() {
        if !paired[i]
            && (ini_rel.to_ascii_lowercase().starts_with("bin/") || !ini_rel.contains('/'))
        {
            let size = std::fs::metadata(&ini_path).map_or(0, |m| m.len());
            report.entries.push(NativeEntry {
                path: ini_path,
                rel: ini_rel,
                kind: NativeKind::IniConfig,
                size,
                ini: None,
            });
        }
    }
    report
        .entries
        .sort_by_cached_key(|e| e.rel.to_ascii_lowercase());
    report.warnings = layout_warnings(&report.entries);
    report.notes = framework_runtime_notes(&report.entries);
    report
}

fn layout_warnings(entries: &[NativeEntry]) -> Vec<String> {
    let mut warnings = Vec::new();
    let loaders: Vec<&NativeEntry> = entries
        .iter()
        .filter(|e| e.kind == NativeKind::LoaderDll)
        .collect();
    let asis: Vec<&NativeEntry> = entries
        .iter()
        .filter(|e| e.kind == NativeKind::Asi)
        .collect();
    if !asis.is_empty() && loaders.is_empty() {
        warnings.push(format!(
            "{} .asi plugin(s) found but no ASI loader DLL ({}); without a loader (or KCSE) they never load",
            asis.len(),
            LOADER_DLL_NAMES.join("/")
        ));
    }
    // Loader in a different folder than the .asi files:
    // Ultimate ASI Loader loads from its own folder (+
    // plugins/scripts below it), not from Bin/<build>
    // when it sits in the game root, or vice versa.
    for asi in &asis {
        let asi_dir = asi.path.parent().map(Path::to_path_buf);
        let covered = loaders.iter().any(|loader| {
            let Some(loader_dir) = loader.path.parent() else {
                return false;
            };
            asi_dir.as_deref() == Some(loader_dir)
                || asi_dir
                    .as_ref()
                    .is_some_and(|d| d.parent() == Some(loader_dir))
        });
        if !loaders.is_empty() && !covered {
            warnings.push(format!(
                "{} is not beside (or under plugins/scripts of) any ASI loader found ({}); it may never load",
                asi.rel,
                loaders
                    .iter()
                    .map(|l| l.rel.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    if loaders.len() > 1 {
        warnings.push(format!(
            "multiple ASI loader DLLs ({}); keep one — two proxies loading the same plugins is a crash/conflict suspect",
            loaders
                .iter()
                .map(|l| l.rel.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // Same plugin name in two loading locations, or an
    // enabled + disabled copy of one stem.
    let mut by_name: BTreeMap<String, Vec<&NativeEntry>> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.kind.loads()) {
        by_name
            .entry(file_name(&e.rel).to_ascii_lowercase())
            .or_default()
            .push(e);
    }
    for (name, group) in &by_name {
        if group.len() > 1 {
            warnings.push(format!(
                "{name} loads from {} places ({}); duplicate native plugins conflict — keep one",
                group.len(),
                group
                    .iter()
                    .map(|e| e.rel.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    for e in entries.iter().filter(|e| e.kind == NativeKind::Disabled) {
        let name = file_name(&e.rel);
        let enabled_name = name
            .strip_suffix(".disabled")
            .unwrap_or(name)
            .to_ascii_lowercase();
        if by_name.contains_key(&enabled_name) {
            warnings.push(format!(
                "{} is disabled but an enabled {enabled_name} also loads; the disabled copy is not what runs",
                e.rel
            ));
        }
    }
    for e in entries.iter().filter(|e| e.kind == NativeKind::InertBinary) {
        warnings.push(format!(
            "{}: native binary where nothing loads it (ASI plugins belong beside the loader in Bin/<build>/ or its plugins/ folder; KCSE DLLs under Mods/<mod>/KCSE/Plugins/)",
            e.rel
        ));
    }
    warnings.sort();
    warnings.dedup();
    warnings
}

// ── INI config (comments preserved) ─────────────────────

/// One `key = value` line of an INI file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniEntry {
    pub section: String,
    pub key: String,
    pub value: String,
    /// 1-based line number.
    pub line: usize,
}

/// Parse INI text (sections, `key=value`, `;`/`#`
/// comments). Forgiving like the loaders' parsers:
/// malformed lines are skipped, never an error.
#[must_use]
pub fn parse_ini(text: &str) -> Vec<IniEntry> {
    let mut section = String::new();
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[')
            && let Some(end) = rest.find(']')
        {
            section.clear();
            section.push_str(rest[..end].trim());
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            // Inline comment: ` ;` / ` #` after the value.
            let value = [" ;", " #"]
                .iter()
                .filter_map(|marker| value.find(marker))
                .min()
                .map_or(value, |at| value[..at].trim_end());
            out.push(IniEntry {
                section: section.clone(),
                key: key.trim().to_owned(),
                value: value.to_owned(),
                line: i + 1,
            });
        }
    }
    out
}

/// Set one INI value, preserving every other byte shape:
/// comments, blank lines, key order, CRLF, and the
/// line's own spacing/inline comment. A missing key is
/// appended to its section; a missing section is appended
/// whole. Section/key match is case-insensitive (the
/// loaders' parsers are).
#[must_use]
pub fn set_ini_value(text: &str, section: &str, key: &str, value: &str) -> String {
    let crlf = text.contains("\r\n");
    let newline = if crlf { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect();
    let mut current = String::new();
    let mut section_at: Option<usize> = None;
    let mut section_end: Option<usize> = None;
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix('[')
            && let Some(end) = rest.find(']')
        {
            if current.eq_ignore_ascii_case(section) && section_end.is_none() {
                section_end = Some(i);
            }
            current.clear();
            current.push_str(rest[..end].trim());
            if current.eq_ignore_ascii_case(section) && section_at.is_none() {
                section_at = Some(i);
            }
            continue;
        }
        if current.eq_ignore_ascii_case(section)
            && !line.starts_with(';')
            && !line.starts_with('#')
            && let Some((k, _)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            // Rewrite only the value span: keep indent,
            // key spelling, spacing around `=`, and any
            // inline comment.
            let eq = raw.find('=').unwrap_or(raw.len());
            let after = &raw[eq + 1..];
            let lead = after.len() - after.trim_start().len();
            let rest = &after[lead..];
            let comment_at = [" ;", " #"]
                .iter()
                .filter_map(|marker| rest.find(marker))
                .min();
            let tail = comment_at.map_or("", |at| &rest[at..]);
            lines[i] = format!("{}{value}{tail}", &raw[..=eq + lead]);
            return lines.join(newline);
        }
    }
    let new_line = format!("{key} = {value}");
    if section_at.is_some() {
        // Insert before the next section (or EOF),
        // above trailing blank lines of this section.
        let mut at = section_end.unwrap_or(lines.len());
        while at > 0 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        lines.insert(at, new_line);
    } else {
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        if !section.is_empty() {
            lines.push(format!("[{section}]"));
        }
        lines.push(new_line);
    }
    let mut out = lines.join(newline);
    if !out.ends_with('\n') {
        out.push_str(newline);
    }
    out
}

/// Write edited INI text back, backing the original up
/// first to `<name>.modforge.bak` (exact name returned).
/// Refuses symlinks and non-UTF-8 originals — a config
/// ModForge cannot read back is not one it rewrites.
pub fn save_ini_text(path: &Path, new_text: &str) -> Result<PathBuf> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Error::msg(format!(
            "refusing to edit {}: not a regular file",
            path.display()
        )));
    }
    let original = std::fs::read(path)?;
    if std::str::from_utf8(&original).is_err() {
        return Err(Error::msg(format!(
            "refusing to edit {}: not UTF-8 text",
            path.display()
        )));
    }
    let backup = path.with_extension(path.extension().map_or_else(
        || "modforge.bak".to_owned(),
        |e| format!("{}.modforge.bak", e.to_string_lossy()),
    ));
    std::fs::write(&backup, &original)?;
    std::fs::write(path, new_text)?;
    Ok(backup)
}

// ── Enable/disable by rename ────────────────────────────

/// Exact rename that enables/disables one native binary.
/// Disable appends `.disabled`; enable strips it. The
/// loader/KCSE only pick up the real extension, so the
/// rename is the whole mechanism — no file content is
/// touched, and the disabled file is its own backup.
pub fn plan_toggle(path: &Path, enable: bool) -> Result<(PathBuf, PathBuf)> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let target_name = if enable {
        name.strip_suffix(".disabled")
            .filter(|stem| {
                ends_with_ignore_case(stem, ".asi") || ends_with_ignore_case(stem, ".dll")
            })
            .map(str::to_owned)
            .ok_or_else(|| {
                Error::msg(format!(
                    "{name} is not a disabled .asi/.dll; nothing to enable"
                ))
            })?
    } else {
        if !(ends_with_ignore_case(&name, ".asi") || ends_with_ignore_case(&name, ".dll")) {
            return Err(Error::msg(format!(
                "{name} is not an .asi/.dll; refusing to rename it"
            )));
        }
        format!("{name}.disabled")
    };
    let target = path.with_file_name(&target_name);
    if target.symlink_metadata().is_ok() {
        return Err(Error::msg(format!(
            "refusing to rename {} -> {}: destination already exists",
            path.display(),
            target.display()
        )));
    }
    if path.symlink_metadata().is_err() {
        return Err(Error::msg(format!("{} does not exist", path.display())));
    }
    Ok((path.to_path_buf(), target))
}

pub fn apply_toggle(path: &Path, enable: bool) -> Result<PathBuf> {
    let (from, to) = plan_toggle(path, enable)?;
    std::fs::rename(&from, &to)?;
    Ok(to)
}

// ── Archive recognition / install plan ──────────────────

/// One planned archive entry → destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeInstallStep {
    pub entry: String,
    pub dest: PathBuf,
    pub kind: NativeKind,
}

/// The unique `Bin/<build>/` folder holding the game
/// binary, when exactly one exists.
#[must_use]
pub fn unique_bin_dir(game_dir: &Path) -> Option<PathBuf> {
    let mut found = Vec::new();
    for bin in crate::paths::child_dirs_ci(game_dir, "Bin") {
        let Ok(rd) = std::fs::read_dir(&bin) else {
            continue;
        };
        for build in rd.filter_map(|e| e.ok().map(|e| e.path())) {
            if build.is_dir()
                && (crate::paths::existing_child_ci(&build, "WHGame.dll").is_file()
                    || crate::paths::existing_child_ci(&build, "KingdomCome.exe").is_file())
            {
                found.push(build);
            }
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

/// Plan installing a native-mod archive. Every entry
/// must land unambiguously:
///
/// - `Bin/<build>/…` and `Mods/<mod>/KCSE/Plugins/…`
///   keep their game-relative path;
/// - root-level `.asi`/loader/`.ini` companions go to
///   the unique game `Bin/<build>/` (refused when that
///   folder cannot be singled out);
/// - one common wrapper folder is stripped;
/// - anything else (`.exe`, scripts, unknown trees,
///   path traversal) refuses the whole plan, named —
///   recognition + report only, never a guess.
///
/// At least one loading binary (`.asi` or KCSE DLL) must
/// be present; a lone loader or INI is not a mod install.
pub fn plan_native_archive(
    entries: &[String],
    game_dir: &Path,
) -> std::result::Result<Vec<NativeInstallStep>, Vec<String>> {
    let mut names: Vec<String> = entries
        .iter()
        .map(|e| e.replace('\\', "/").trim_start_matches('/').to_owned())
        .filter(|e| !e.is_empty() && !e.ends_with('/'))
        .collect();
    names.sort();
    names.dedup();
    // Strip one common wrapper folder (not Bin/Mods).
    if let Some(first) = names.first()
        && let Some((wrapper, _)) = first.split_once('/')
        && !wrapper.eq_ignore_ascii_case("bin")
        && !wrapper.eq_ignore_ascii_case("mods")
        && wrapper != ".."
        && wrapper != "."
        && !names.iter().any(|n| n.split('/').any(|part| part == ".."))
        && names
            .iter()
            .all(|n| n.split_once('/').is_some_and(|(w, _)| w == wrapper))
    {
        names = names
            .iter()
            .map(|n| {
                n.split_once('/')
                    .map_or_else(|| n.clone(), |(_, rest)| rest.to_owned())
            })
            .collect();
    }
    let mut problems = Vec::new();
    let mut steps = Vec::new();
    let mut loading = 0usize;
    for name in &names {
        // A ModForge-packaged archive carries a layout
        // manifest and root docs for the human; neither is
        // installed. Anything else unknown still refuses.
        if name.eq_ignore_ascii_case(NATIVE_PACKAGE_MANIFEST)
            || (!name.contains('/') && is_doc_name(name))
        {
            continue;
        }
        if name.split('/').any(|p| p == ".." || p.is_empty()) {
            problems.push(format!("{name}: unsafe path"));
            continue;
        }
        let parts: Vec<&str> = name.split('/').collect();
        let lower: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
        let keep_rel = (lower.first().is_some_and(|p| p == "bin") && parts.len() >= 3)
            || (lower.first().is_some_and(|p| p == "mods")
                && lower
                    .windows(2)
                    .any(|w| w[0] == "kcse" && w[1] == "plugins"));
        // Root files and loader subfolders (plugins/,
        // scripts/) land in the unique Bin/<build>/.
        let loader_relative = parts.len() == 1
            || (parts.len() == 2
                && lower
                    .first()
                    .is_some_and(|p| p == "plugins" || p == "scripts"));
        let dest_rel: Option<String> = if keep_rel {
            Some(name.clone())
        } else if loader_relative {
            if let Some(bin) = unique_bin_dir(game_dir) {
                let rel =
                    crate::util::rel_slash(&bin, game_dir).unwrap_or_else(|| "Bin".to_owned());
                Some(format!("{rel}/{name}"))
            } else {
                problems.push(format!(
                    "{name}: root-level native file but no unique Bin/<build>/ with WHGame.dll/KingdomCome.exe under {}",
                    game_dir.display()
                ));
                None
            }
        } else {
            problems.push(format!(
                "{name}: layout not recognised as a native mod (expected Bin/<build>/…, Mods/<mod>/KCSE/Plugins/…, or root .asi/.ini/loader files)"
            ));
            None
        };
        let Some(dest_rel) = dest_rel else { continue };
        let kind = classify_native_path(&dest_rel)
            .or_else(|| ends_with_ignore_case(name, ".ini").then_some(NativeKind::IniConfig));
        match kind {
            Some(kind) if kind != NativeKind::InertBinary => {
                if matches!(kind, NativeKind::Asi | NativeKind::KcsePlugin) {
                    loading += 1;
                }
                steps.push(NativeInstallStep {
                    entry: name.clone(),
                    dest: game_dir.join(&dest_rel),
                    kind,
                });
            }
            _ => problems.push(format!(
                "{name}: not a recognised native-mod file; refusing to guess its destination"
            )),
        }
    }
    if loading == 0 && problems.is_empty() {
        problems.push(
            "no .asi or KCSE plugin DLL in the archive; nothing here loads as a native mod"
                .to_owned(),
        );
    }
    if problems.is_empty() {
        Ok(steps)
    } else {
        Err(problems)
    }
}

/// Entry names of a zip-like archive (`.zip`/`.pak`),
/// central directory only. Other archive formats are
/// recognition-only for native installs (the ordinary
/// mod installer still handles them as data mods).
pub fn zip_entry_names(archive: &Path) -> Result<Vec<String>> {
    crate::pak::entry_names(archive)
}

/// Apply a planned native install from a zip-like
/// archive. Never overwrites: an existing destination
/// with identical bytes is skipped, a differing one
/// refuses the whole install before anything is written
/// (a loader DLL another mod installed is never
/// clobbered). Returns the destinations written.
pub fn apply_native_archive(archive: &Path, steps: &[NativeInstallStep]) -> Result<Vec<PathBuf>> {
    // Read every planned entry first: a corrupt archive
    // must not half-install.
    let mut payloads: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for step in steps {
        // The plan stripped a wrapper folder; the archive
        // entry may carry it. Match by suffix when the
        // exact name is absent.
        let data = if let Some(data) = crate::pak::read_entry(archive, &step.entry)? {
            data
        } else {
            let names = zip_entry_names(archive)?;
            let suffix = format!("/{}", step.entry);
            let matches: Vec<&String> = names.iter().filter(|n| n.ends_with(&suffix)).collect();
            if matches.len() != 1 {
                return Err(Error::msg(format!(
                    "{} not found unambiguously in {}",
                    step.entry,
                    archive.display()
                )));
            }
            crate::pak::read_entry(archive, matches[0])?.ok_or_else(|| {
                Error::msg(format!(
                    "{} unreadable in {}",
                    step.entry,
                    archive.display()
                ))
            })?
        };
        if let Ok(meta) = step.dest.symlink_metadata() {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(Error::msg(format!(
                    "refusing to install over {}: not a regular file",
                    step.dest.display()
                )));
            }
            if std::fs::read(&step.dest)? == data {
                continue;
            }
            return Err(Error::msg(format!(
                "refusing to overwrite existing {} (different bytes); remove or rename it first — native installs never clobber",
                step.dest.display()
            )));
        }
        payloads.push((step.dest.clone(), data));
    }
    let mut written = Vec::new();
    for (dest, data) in payloads {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&dest, &data)?;
        written.push(dest);
    }
    Ok(written)
}

// ── Packaging for distribution ──────────────────────────

/// Layout manifest written at the archive root by
/// [`apply_native_package`]; [`plan_native_archive`]
/// skips it (and root README/LICENSE/CHANGELOG docs) so a
/// packaged archive installs through the same plan.
pub const NATIVE_PACKAGE_MANIFEST: &str = "modforge-native-package.json";

/// What one packaged file is. Docs ride along for the
/// human; everything else must be a recognised native
/// file or packaging refuses whole, named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, const_enum::VariantName)]
#[name_case = "kebab-case"]
pub enum NativePackageKind {
    Asi,
    LoaderDll,
    KcsePlugin,
    IniConfig,
    Doc,
}

impl NativePackageKind {
    #[must_use]
    pub const fn loads(self) -> bool {
        matches!(self, Self::Asi | Self::KcsePlugin)
    }
}

/// One file in a native-package plan: exact source,
/// exact archive name, kind and size — the confirmation
/// list shown before anything is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePackageEntry {
    pub source: PathBuf,
    pub archive_name: String,
    pub kind: NativePackageKind,
    pub size: u64,
}

fn is_doc_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.rsplit_once('.').map_or(lower.as_str(), |(s, _)| s);
    (ends_with_ignore_case(name, ".md") || ends_with_ignore_case(name, ".txt"))
        && ["readme", "license", "licence", "changelog", "copying"]
            .iter()
            .any(|doc| {
                stem == *doc
                    || stem.starts_with(&format!("{doc}-"))
                    || stem.starts_with(&format!("{doc}_"))
            })
}

/// Plan packaging a native mod folder into a distribution
/// archive. Recognised source shapes, mirroring
/// [`plan_native_archive`] so the result installs:
///
/// - game-relative `Bin/<build>/…` and
///   `Mods/<mod>/KCSE/Plugins/…` trees keep their paths;
/// - flat `.asi` + loader DLL + same-folder `.ini`
///   (+ `plugins/`/`scripts/` subfolders) stay at the
///   archive root, where install resolves the unique
///   `Bin/<build>/`;
/// - flat non-loader DLLs are ambiguous (KCSE plugin or
///   inert?) and refuse unless `kcse_mod` names the
///   `Mods/<kcse_mod>/KCSE/Plugins/` home for them;
/// - README/LICENSE/CHANGELOG docs ride at their path;
/// - anything else (`.exe`, `.pak`, data files, disabled
///   binaries, symlinks, unknown trees) refuses the whole
///   plan, named. At least one loading binary is required.
///
/// Nothing is executed, loaded or inspected beyond name
/// and size.
pub fn plan_native_package(
    source: &Path,
    kcse_mod: Option<&str>,
) -> std::result::Result<Vec<NativePackageEntry>, Vec<String>> {
    let mut problems = Vec::new();
    if let Some(kcse) = kcse_mod
        && (kcse.is_empty() || kcse.contains(['/', '\\', ':']) || kcse == "." || kcse == "..")
    {
        problems.push(format!(
            "--kcse-mod {kcse:?} is not a single mod folder name"
        ));
    }
    if !source.is_dir() {
        problems.push(format!("{} is not a folder", source.display()));
        return Err(problems);
    }
    // Walk sorted for a deterministic plan; symlinks are
    // refused, never followed into the archive.
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![source.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            problems.push(format!("{} cannot be read", dir.display()));
            continue;
        };
        let mut children: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        for child in children {
            match child.symlink_metadata() {
                Ok(meta) if meta.file_type().is_symlink() => {
                    problems.push(format!(
                        "{}: symlink; packaging never follows links",
                        child.display()
                    ));
                }
                Ok(meta) if meta.is_dir() => stack.push(child),
                Ok(meta) if meta.is_file() => files.push(child),
                _ => problems.push(format!("{}: not a regular file", child.display())),
            }
        }
    }
    files.sort();

    let mut entries: Vec<NativePackageEntry> = Vec::new();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for file in &files {
        let rel = crate::util::rel_slash(file, source).unwrap_or_default();
        let size = file.metadata().map_or(0, |m| m.len());
        let name = file_name(&rel).to_owned();
        if rel.eq_ignore_ascii_case(NATIVE_PACKAGE_MANIFEST) {
            problems.push(format!(
                "{rel}: reserved for the generated layout manifest; rename it"
            ));
            continue;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        let lower: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
        let game_relative = (lower.first().is_some_and(|p| p == "bin") && parts.len() >= 3)
            || (lower.first().is_some_and(|p| p == "mods")
                && lower
                    .windows(2)
                    .any(|w| w[0] == "kcse" && w[1] == "plugins"));
        let loader_subfolder = parts.len() == 2
            && lower
                .first()
                .is_some_and(|p| p == "plugins" || p == "scripts");
        let placed: Option<(String, NativePackageKind)> = if is_doc_name(&name) && parts.len() == 1
        {
            Some((rel.clone(), NativePackageKind::Doc))
        } else if game_relative || parts.len() == 1 || loader_subfolder {
            match classify_native_path(&rel) {
                Some(NativeKind::Asi) => Some((rel.clone(), NativePackageKind::Asi)),
                Some(NativeKind::LoaderDll) => Some((rel.clone(), NativePackageKind::LoaderDll)),
                Some(NativeKind::KcsePlugin) => Some((rel.clone(), NativePackageKind::KcsePlugin)),
                Some(NativeKind::Disabled) => {
                    problems.push(format!(
                        "{rel}: disabled binary; enable it (rename off .disabled) before packaging, or remove it"
                    ));
                    None
                }
                Some(NativeKind::InertBinary)
                    if loader_subfolder && ends_with_ignore_case(&name, ".asi") =>
                {
                    // plugins//scripts/ beside the loader:
                    // the loader loads these subfolders.
                    Some((rel.clone(), NativePackageKind::Asi))
                }
                Some(NativeKind::InertBinary) if parts.len() == 1 => {
                    // Flat non-loader DLL: only kcse_mod
                    // disambiguates it.
                    if let Some(kcse) = kcse_mod {
                        Some((
                            format!("Mods/{kcse}/KCSE/Plugins/{name}"),
                            NativePackageKind::KcsePlugin,
                        ))
                    } else {
                        problems.push(format!(
                            "{rel}: flat DLL is ambiguous (KCSE plugin or inert?); pass --kcse-mod <mod-folder> to package it under Mods/<mod>/KCSE/Plugins/, or move it into that tree"
                        ));
                        None
                    }
                }
                _ if ends_with_ignore_case(&name, ".ini") => {
                    // Flat INI with kcse_mod belongs beside
                    // the KCSE DLL it configures.
                    if parts.len() == 1
                        && let Some(kcse) = kcse_mod
                    {
                        Some((
                            format!("Mods/{kcse}/KCSE/Plugins/{name}"),
                            NativePackageKind::IniConfig,
                        ))
                    } else {
                        Some((rel.clone(), NativePackageKind::IniConfig))
                    }
                }
                _ => {
                    problems.push(format!(
                        "{rel}: not a recognised native-mod file (.asi/loader DLL/KCSE DLL/.ini/doc); refusing to package it silently"
                    ));
                    None
                }
            }
        } else {
            problems.push(format!(
                "{rel}: layout not recognised (expected Bin/<build>/…, Mods/<mod>/KCSE/Plugins/…, flat .asi/.ini/loader files, or plugins//scripts/ subfolders)"
            ));
            None
        };
        let Some((archive_name, kind)) = placed else {
            continue;
        };
        if let Some(other) = seen.insert(archive_name.to_ascii_lowercase(), rel.clone()) {
            problems.push(format!(
                "{rel}: archive name {archive_name} collides with {other} (case-insensitive)"
            ));
            continue;
        }
        entries.push(NativePackageEntry {
            source: file.clone(),
            archive_name,
            kind,
            size,
        });
    }
    if !entries.iter().any(|e| e.kind.loads()) && problems.is_empty() {
        problems.push(
            "no .asi or KCSE plugin DLL in the folder; nothing here loads as a native mod"
                .to_owned(),
        );
    }
    entries.sort_by(|a, b| a.archive_name.cmp(&b.archive_name));
    if problems.is_empty() {
        Ok(entries)
    } else {
        problems.sort();
        Err(problems)
    }
}

/// The layout manifest JSON for a plan: exact contents
/// with kinds and sizes, so a downloader (or a future
/// ModForge) can see what the archive claims to be
/// before installing anything.
#[must_use]
pub fn native_package_manifest(source_name: &str, entries: &[NativePackageEntry]) -> String {
    let files: Vec<serde_json::Value> = entries
        .iter()
        .map(|e| {
            serde_json::json!({
                "path": e.archive_name,
                "kind": e.kind.name(),
                "size": e.size,
            })
        })
        .collect();
    serde_json::json!({
        "format": "modforge-native-package",
        "version": 1,
        "name": source_name,
        "files": files,
        "note": "Native (ASI/DLL) mod: install destinations are Bin/<build>/ (ASI + loader + INI) or Mods/<mod>/KCSE/Plugins/ (KCSE DLLs). Native mods hook game internals; expect breakage after game patches.",
    })
    .to_string()
}

/// Write a planned native package to `output` (a zip;
/// entry names verbatim, read-back verified by the pak
/// writer). Refuses to overwrite an existing output —
/// a distribution archive is never clobbered silently.
/// The manifest rides at the archive root.
pub fn apply_native_package(
    source_name: &str,
    entries: &[NativePackageEntry],
    output: &Path,
) -> Result<()> {
    if output.symlink_metadata().is_ok() {
        return Err(Error::msg(format!(
            "refusing to overwrite existing {}; remove or rename it first",
            output.display()
        )));
    }
    // The manifest is generated bytes; stage it beside the
    // output so the streamed verbatim writer can include
    // it, and always clean the staging file up.
    let manifest = native_package_manifest(source_name, entries);
    let staging = output.with_extension(format!("manifest.tmp-{}", std::process::id()));
    std::fs::write(&staging, manifest)?;
    let mut staged: Vec<(String, PathBuf)> = entries
        .iter()
        .map(|e| (e.archive_name.clone(), e.source.clone()))
        .collect();
    staged.push((NATIVE_PACKAGE_MANIFEST.to_owned(), staging.clone()));
    let result = crate::pak::write_pak_verbatim_files(output, &staged);
    let _ = std::fs::remove_file(&staging);
    result
}

#[cfg(test)]
mod tests;

/// KCD2Tools framework runtimes among the entries:
/// detect-and-link-out, never a port. Both frameworks
/// ship ASI and KCSE builds, so either location counts.
fn framework_runtime_notes(entries: &[NativeEntry]) -> Vec<String> {
    let mut notes = Vec::new();
    for (needle, label, url) in [
        (
            "soundframework",
            "Sound Framework",
            "https://github.com/tkhquang/KCD2Tools/tree/main/SoundFramework",
        ),
        (
            "animationframework",
            "Animation Framework",
            "https://github.com/tkhquang/KCD2Tools/tree/main/AnimationFramework",
        ),
    ] {
        let found: Vec<&str> = entries
            .iter()
            .filter(|e| {
                e.kind.loads()
                    && file_name(&e.rel)
                        .to_ascii_lowercase()
                        .replace(['_', '-'], "")
                        .contains(needle)
            })
            .map(|e| e.rel.as_str())
            .collect();
        if !found.is_empty() {
            notes.push(format!(
                "{label} runtime found ({}); authored packs/patches are checked by --validate — {url}",
                found.join(", ")
            ));
        }
    }
    notes
}
