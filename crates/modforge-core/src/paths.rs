//! On-disk locations. The config-dir rules replicate the Java version
//! exactly so existing users keep their settings on every OS:
//! Windows `%APPDATA%\ModForge`, macOS `~/Library/Application Support/ModForge`,
//! elsewhere `$XDG_CONFIG_HOME/modforge` or `~/.config/modforge`.

use crate::language::Language;
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default()
    } else {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
    }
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
            _ => home.join("AppData").join("Roaming").join("ModForge"),
        },
        "macos" => home
            .join("Library")
            .join("Application Support")
            .join("ModForge"),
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
#[must_use]
pub fn mods_dir(game: &str) -> PathBuf {
    PathBuf::from(game).join("Mods")
}
#[must_use]
pub fn mod_folder(game: &str, mod_id: &str) -> PathBuf {
    mods_dir(game).join(mod_id)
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
