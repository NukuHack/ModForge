//! On-disk locations. The config-dir rules replicate the Java version
//! exactly so existing users keep their settings on every OS:
//! Windows `%APPDATA%\ModForge`, macOS `~/Library/Application Support/ModForge`,
//! elsewhere `$XDG_CONFIG_HOME/modforge` or `~/.config/modforge`.

use std::path::{Path, PathBuf};

pub use modforge_parse::paths::{
    canonical_inner_path, canonical_pak_stem, child_dirs_ci, existing_child_ci, has_child_dir_ci,
    home_dir, is_stage_inner, is_stage_rel,
};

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
pub fn config_dir_for(os: &str, appdata: Option<&str>, xdg: Option<&str>, home: &Path) -> PathBuf {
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
fn declared_mod_id(dir: &Path) -> String {
    let folder_name = crate::util::os_string(dir.file_name());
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

/// Is `child` equal to or inside `parent`, resolving
/// symlinks and `.`/`..` through canonicalization (the
/// nearest existing ancestor for a not-yet-created
/// destination)? The guard behind "never write inside
/// the game / a source mod folder" checks.
pub(crate) fn path_is_within(child: &Path, parent: &Path) -> bool {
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

#[cfg(test)]
mod tests;
