//! On-disk locations. The config-dir rules replicate the Java version
//! exactly so existing users keep their settings on every OS:
//! Windows `%APPDATA%\ModForge`, macOS `~/Library/Application Support/ModForge`,
//! elsewhere `$XDG_CONFIG_HOME/modforge` or `~/.config/modforge`.

use crate::language::Language;
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).unwrap_or_default()
}

#[must_use]
pub fn config_dir() -> PathBuf {
    config_dir_for(
        std::env::consts::OS,
        std::env::var("APPDATA").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        &home_dir(),
    )
}

#[must_use]
pub fn config_dir_for(
    os: &str,
    appdata: Option<&str>,
    xdg: Option<&str>,
    home: &std::path::Path,
) -> PathBuf {
    match os {
        "windows" => match appdata {
            Some(a) if !a.trim().is_empty() => PathBuf::from(a).join("ModForge"),
            _ => home.join("AppData/Roaming/ModForge"),
        },
        "macos" => home.join("Library/Application Support/ModForge"),
        _ => match xdg {
            Some(x) if !x.trim().is_empty() => PathBuf::from(x).join("modforge"),
            _ => home.join(".config").join("modforge"),
        },
    }
}

#[must_use]
pub fn data_dir(game: &str) -> PathBuf {
    PathBuf::from(game).join("Data")
}
/// True when `game` is not a game install but a folder full of mods:
/// no `Data/` and no `Mods/` subfolder, but subfolders carrying a
/// `mod.manifest`. Lets people browse/edit a mod collection (or test
/// without the 90 GB install) by pointing ModForge at that folder.
#[must_use]
pub fn is_mods_only_workspace(game: &str) -> bool {
    let root = PathBuf::from(game);
    !root.join("Data").is_dir()
        && !root.join("Mods").is_dir()
        && std::fs::read_dir(&root).is_ok_and(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .any(|p| p.is_dir() && existing_child_ci(&p, "mod.manifest").is_file())
        })
}

#[must_use]
pub fn mods_dir(game: &str) -> PathBuf {
    let root = PathBuf::from(game);
    if is_mods_only_workspace(game) {
        root
    } else {
        root.join("Mods")
    }
}
#[must_use]
pub fn mod_folder(game: &str, mod_id: &str) -> PathBuf {
    let root = mods_dir(game);
    let exact = root.join(mod_id);
    // Canonical identity is the manifest `modid` (folder name
    // when the manifest is missing/unusable), resolved in
    // sorted folder order — exactly the mod scan keeps when
    // two folders declare the same id. An exact-name folder
    // declaring a *different* id must not shadow the real
    // folder: export/delete acting on it would hit the wrong
    // mod. Folder name need not equal modid (Bacchus/ vs
    // bacchus, kosovo/ vs veteran_od_kosova_pole).
    let mut case_match = None;
    if let Ok(rd) = std::fs::read_dir(&root) {
        let mut dirs: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            if declared_mod_id(&dir) == mod_id {
                return dir;
            }
            if case_match.is_none()
                && dir
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(mod_id))
            {
                case_match = Some(dir);
            }
        }
    }
    case_match.unwrap_or(exact)
}

/// The id scan assigns a mod folder: a valid manifest
/// `modid`, else the folder name (missing/unparseable
/// manifest or blank/invalid modid — see `load_mod_manifest`).
fn declared_mod_id(dir: &std::path::Path) -> String {
    let folder_name = dir
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    std::fs::read(existing_child_ci(dir, "mod.manifest"))
        .ok()
        .and_then(|bytes| manifest_modid(&bytes))
        .filter(|id| crate::mods::mod_id_valid(id))
        .unwrap_or(folder_name)
}

/// The manifest's declared id, parsed the same way
/// `parse_manifest` reads it (first `<modid>` element,
/// UTF-16 tolerated). The old substring scan diverged from
/// the loaded identity: a commented-out `<modid>`, a
/// `<modidx>`-style prefix tag, or a UTF-16 manifest made
/// folder resolution (export/delete) disagree with the id
/// the mod actually loads under.
fn manifest_modid(bytes: &[u8]) -> Option<String> {
    let root = crate::xml::parse(bytes)?;
    Some(root.find_deep("modid")?.text.trim().to_owned())
}
/// Existing child of `parent` named `name`, matched
/// case-insensitively when the exact name is absent (a mod
/// shipped with `data/` or `localization/` on a case-sensitive
/// filesystem must not grow a second `Data/` beside it).
/// Falls back to `parent/name` when nothing matches, so
/// not-yet-created paths keep their canonical spelling. No
/// on-disk rename is ever implied by this lookup.
#[must_use]
pub fn existing_child_ci(parent: &std::path::Path, name: &str) -> PathBuf {
    let exact = parent.join(name);
    if exact.symlink_metadata().is_ok() {
        return exact;
    }
    if let Ok(rd) = std::fs::read_dir(parent) {
        let mut matches: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
            })
            .collect();
        matches.sort();
        if let Some(found) = matches.into_iter().next() {
            return found;
        }
    }
    exact
}

/// Case-variant child folders of `folder` named `name`
/// (`Data` beside `data` on a case-sensitive filesystem),
/// canonical spelling first, then by path — the one home
/// for the copies in mod load, row anchor and export,
/// whose bool-only sort left the order of the non-canonical
/// variants to read_dir order (load order differed by run).
/// Empty when none exists.
#[must_use]
pub fn child_dirs_ci(folder: &std::path::Path, name: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_dir() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
                .collect()
        })
        .unwrap_or_default();
    dirs.sort_by(|a, b| {
        let rank = |p: &PathBuf| p.file_name().is_some_and(|n| n != name);
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });
    dirs
}

/// Canonical casing for a pak inner path: known KCD2
/// directory segments get their vanilla spelling
/// (`libs/tables` -> `Libs/Tables`, `libs/ui/textures/icons`
/// -> `Libs/UI/Textures/Icons`), everything else — unknown
/// directories and the file name itself — is verbatim.
/// Lookup everywhere stays case-insensitive; this only
/// decides what ModForge *writes*.
#[must_use]
pub fn canonical_inner_path(inner: &str) -> String {
    // (parent segment lowercased, segment lowercased) ->
    // canonical; "" parent = pak root. Context matters: a
    // bare `tables/` folder is not `Libs/Tables`.
    const SEGMENTS: &[(&str, &str, &str)] = &[
        ("", "libs", "Libs"),
        ("", "scripts", "Scripts"),
        ("", "localization", "Localization"),
        ("", "data", "Data"),
        ("", "objects", "Objects"),
        ("", "animations", "Animations"),
        ("", "sounds", "Sounds"),
        ("", "music", "Music"),
        ("", "levels", "Levels"),
        ("data", "libs", "Libs"),
        ("data", "scripts", "Scripts"),
        ("data", "objects", "Objects"),
        ("data", "animations", "Animations"),
        ("data", "sounds", "Sounds"),
        ("data", "music", "Music"),
        ("libs", "tables", "Tables"),
        ("libs", "ui", "UI"),
        ("libs", "flownodes", "FlowNodes"),
        ("libs", "storm", "Storm"),
        ("ui", "textures", "Textures"),
        ("textures", "icons", "Icons"),
        ("scripts", "mods", "Mods"),
        ("scripts", "entities", "Entities"),
        ("scripts", "quests", "Quests"),
        ("animations", "mannequin", "Mannequin"),
        ("mannequin", "adb", "ADB"),
        ("localization", "dialog", "Dialog"),
    ];
    let normalized = inner.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').collect();
    let dir_count = parts.len().saturating_sub(1);
    let mut out: Vec<String> = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        if i >= dir_count {
            out.push((*part).to_owned());
            continue;
        }
        let parent = if i == 0 {
            String::new()
        } else {
            parts[i - 1].to_lowercase()
        };
        let canonical = SEGMENTS
            .iter()
            .find(|(p, lower, _)| *p == parent && part.eq_ignore_ascii_case(lower))
            .map(|(_, _, canonical)| *canonical)
            .or_else(|| {
                // Localization/<Language>/Dialog
                (parent == "localization")
                    .then(|| {
                        Language::valid().find(|l| {
                            l.pak_stem().eq_ignore_ascii_case(part)
                                || l.name().eq_ignore_ascii_case(part)
                        })
                    })
                    .flatten()
                    .map(|l| l.pak_stem())
            })
            .or_else(|| {
                // Dialog directly under a language folder.
                Language::valid()
                    .any(|l| l.pak_stem().eq_ignore_ascii_case(&parent))
                    .then_some("Dialog")
                    .filter(|_| part.eq_ignore_ascii_case("dialog"))
            });
        out.push(canonical.unwrap_or(part).to_owned());
    }
    out.join("/")
}

/// Canonical stem for a vanilla pak (`tables` -> `Tables`,
/// `ipl_gamedata` -> `IPL_GameData`); `None` for non-vanilla
/// stems, which keep their own spelling.
#[must_use]
pub fn canonical_pak_stem(stem: &str) -> Option<&'static str> {
    const VANILLA: &[(&str, &str)] = &[
        ("tables", "Tables"),
        ("ipl_gamedata", "IPL_GameData"),
        ("ipl_textures", "IPL_Textures"),
        ("scripts", "Scripts"),
        ("animations", "Animations"),
        ("textures", "Textures"),
        ("sounds", "Sounds"),
        ("shaders", "Shaders"),
        ("music", "Music"),
        // The loose-files pak is lowercase in the wild and in
        // every ModForge export so far; keep it.
        ("data", "data"),
    ];
    VANILLA
        .iter()
        .find(|(lower, _)| stem.eq_ignore_ascii_case(lower))
        .map(|(_, canonical)| *canonical)
}

#[must_use]
pub fn mod_data_dir(game: &str, mod_id: &str) -> PathBuf {
    existing_child_ci(&mod_folder(game, mod_id), "Data")
}
#[must_use]
pub fn mod_local_dir(game: &str, mod_id: &str) -> PathBuf {
    existing_child_ci(&mod_folder(game, mod_id), "Localization")
}
#[must_use]
pub fn icons_pak(game: &str) -> PathBuf {
    data_dir(game).join("IPL_GameData.pak")
}
/// `<game>/Localization/<Language>_xml.pak`
#[must_use]
pub fn loc_import(game: &str, lang: Language) -> PathBuf {
    PathBuf::from(game)
        .join("Localization")
        .join(format!("{}_xml.pak", lang.pak_stem()))
}

/// Export staging, Data-relative or pak-inner namespace:
/// `_stage/<pak-stem>/<inner>`. The one home for the staging
/// decision — substring/component copies of it silently
/// dropped shipped files (`Data/x_stage.pak` from backups,
/// `Data/Scripts/_stage/*.lua` from validate/conflicts/
/// export-as/merge) and let `Data/_STAGE/` leak through
/// case-sensitive copies. A `_stage` folder anywhere else
/// (nested under `Scripts/`, under `Localization/`, a Sound
/// Framework pack) is shipped content, not staging.
#[must_use]
pub fn is_stage_inner(inner: &str) -> bool {
    inner
        .get(.."_stage/".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("_stage/"))
}

/// [`is_stage_inner`] for a mod-relative path (`Data/_stage/…`).
#[must_use]
pub fn is_stage_rel(rel: &str) -> bool {
    rel.get(.."data/".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("data/"))
        && is_stage_inner(&rel["data/".len()..])
}

#[cfg(test)]
mod tests;
