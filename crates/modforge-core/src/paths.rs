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
                .any(|p| p.is_dir() && p.join("mod.manifest").is_file())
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
    if exact.is_dir() {
        return exact;
    }
    // Folder name need not equal modid (Bacchus/ vs bacchus,
    // kosovo/ vs veteran_od_kosova_pole): resolve by manifest
    // modid, then case-insensitive folder name, so merge/export
    // find the real folder on case-sensitive filesystems.
    let mut case_match = None;
    if let Ok(rd) = std::fs::read_dir(&root) {
        let mut dirs: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            if std::fs::read_to_string(dir.join("mod.manifest"))
                .is_ok_and(|t| manifest_modid(&t).is_some_and(|id| id == mod_id))
            {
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

fn manifest_modid(text: &str) -> Option<String> {
    let start = text.find("<modid>")? + "<modid>".len();
    let end = text[start..].find("</modid>")? + start;
    Some(text[start..end].trim().to_owned())
}
#[must_use]
pub fn mod_data_dir(game: &str, mod_id: &str) -> PathBuf {
    mod_folder(game, mod_id).join("Data")
}
#[must_use]
pub fn mod_local_dir(game: &str, mod_id: &str) -> PathBuf {
    mod_folder(game, mod_id).join("Localization")
}
#[must_use]
pub fn mod_staging(game: &str, mod_id: &str) -> PathBuf {
    mod_data_dir(game, mod_id).join("_stage")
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
/// `<game>/Mods/<id>/Localization/<Language>_xml/text__<id>.xml`
#[must_use]
pub fn loc_export(game: &str, lang: Language, mod_id: &str) -> PathBuf {
    mod_local_dir(game, mod_id)
        .join(format!("{}_xml", lang.pak_stem()))
        .join(format!("text__{mod_id}.xml"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn mods_only_workspace_resolution() {
        let dir = crate::util::temp_dir("ws");
        // folder full of mods, no game install
        std::fs::create_dir_all(dir.join("my_mod")).unwrap();
        std::fs::write(dir.join("my_mod/mod.manifest"), "<kcd_mod/>").unwrap();
        let game = dir.to_string_lossy().into_owned();
        assert!(is_mods_only_workspace(&game));
        assert_eq!(mods_dir(&game), dir);
        assert_eq!(mod_folder(&game, "my_mod"), dir.join("my_mod"));
        // a real install layout wins over the workspace heuristic
        std::fs::create_dir_all(dir.join("Data")).unwrap();
        assert!(!is_mods_only_workspace(&game));
        assert_eq!(mods_dir(&game), dir.join("Mods"));
        // empty folder: default layout (Mods gets created on scan)
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(!is_mods_only_workspace(&empty.to_string_lossy()));
        assert_eq!(mods_dir(&empty.to_string_lossy()), empty.join("Mods"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mod_folder_resolves_folder_name_mismatch() {
        let dir = crate::util::temp_dir("folder-resolve");
        std::fs::create_dir_all(dir.join("Mods/Bacchus")).unwrap();
        std::fs::write(
            dir.join("Mods/Bacchus/mod.manifest"),
            "<kcd_mod><info><modid>bacchus</modid></info></kcd_mod>",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("Mods/kosovo")).unwrap();
        std::fs::write(
            dir.join("Mods/kosovo/mod.manifest"),
            "<kcd_mod><info><modid>veteran_od_kosova_pole</modid></info></kcd_mod>",
        )
        .unwrap();
        let game = dir.to_string_lossy().into_owned();
        // Case-insensitive filesystems (Windows/macOS) resolve
        // Mods/bacchus directly; compare canonicalized paths.
        assert_eq!(
            std::fs::canonicalize(mod_folder(&game, "bacchus")).unwrap(),
            std::fs::canonicalize(dir.join("Mods/Bacchus")).unwrap()
        );
        assert_eq!(
            mod_folder(&game, "veteran_od_kosova_pole"),
            dir.join("Mods/kosovo")
        );
        assert_eq!(mod_folder(&game, "new_mod"), dir.join("Mods/new_mod"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_dirs_match_java() {
        let home = Path::new("/home/u");
        assert_eq!(
            config_dir_for(
                "windows",
                Some("C:\\Users\\u\\AppData\\Roaming"),
                None,
                home
            ),
            PathBuf::from("C:\\Users\\u\\AppData\\Roaming").join("ModForge")
        );
        assert_eq!(
            config_dir_for("windows", Some("  "), None, home),
            home.join("AppData/Roaming/ModForge")
        );
        assert_eq!(
            config_dir_for("macos", None, None, home),
            home.join("Library/Application Support/ModForge")
        );
        assert_eq!(
            config_dir_for("linux", None, Some("/xdg"), home),
            PathBuf::from("/xdg/modforge")
        );
        assert_eq!(
            config_dir_for("linux", None, None, home),
            home.join(".config/modforge")
        );
        assert_eq!(
            config_dir_for("freebsd", None, None, home),
            home.join(".config/modforge")
        );
    }
}
