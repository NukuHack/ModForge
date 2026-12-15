//! `userconfig.json` in the config dir. Same keys/order as Java:
//! gameDir, userName, nexusModsDir, language (ISO code), autoLoadGameData.
//! `loadAllIcons` is a Rust-side addition (Java ignores unknown keys).

use crate::language::Language;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserConfig {
    pub game_dir: String,
    pub user_name: String,
    pub nexus_mods_dir: String,
    pub language: Language,
    pub auto_load_game_data: bool,
    /// Scan and keep every UI icon texture in RAM. Off loads only
    /// the placeholder fallback icon.
    pub load_all_icons: bool,
}

impl Default for UserConfig {
    fn default() -> Self {
        UserConfig {
            game_dir: String::new(),
            user_name: String::new(),
            nexus_mods_dir: String::new(),
            language: Language::ENGLISH,
            auto_load_game_data: true,
            load_all_icons: true,
        }
    }
}

impl UserConfig {
    #[must_use]
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join("userconfig.json")
    }

    /// Any failure (missing/corrupt/wrong types) keeps defaults per-field.
    #[must_use]
    pub fn load(path: &Path) -> UserConfig {
        let mut cfg = UserConfig::default();
        let Ok(text) = std::fs::read_to_string(path) else {
            return cfg;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            return cfg;
        };
        let Some(obj) = value.as_object() else {
            return cfg;
        };
        let get_str = |key: &str| match obj.get(key) {
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(serde_json::Value::Null) => Some(String::new()),
            _ => None,
        };
        if let Some(v) = get_str("gameDir") {
            cfg.game_dir = v;
        }
        if let Some(v) = get_str("userName") {
            cfg.user_name = v;
        }
        if let Some(v) = get_str("nexusModsDir") {
            cfg.nexus_mods_dir = v;
        }
        if let Some(code) = get_str("language") {
            cfg.language = Language::from_iso_code(&code).unwrap_or(Language::ENGLISH);
        }
        if let Some(b) = obj.get("autoLoadGameData").and_then(|v| v.as_bool()) {
            cfg.auto_load_game_data = b;
        }
        if let Some(b) = obj.get("loadAllIcons").and_then(|v| v.as_bool()) {
            cfg.load_all_icons = b;
        }
        cfg
    }

    #[must_use]
    pub fn to_json(&self) -> String {
        // Insertion-ordered keys, compact, like the Java JsonIO writer.
        let mut obj = serde_json::Map::new();
        obj.insert("gameDir".into(), self.game_dir.clone().into());
        obj.insert("userName".into(), self.user_name.clone().into());
        obj.insert("nexusModsDir".into(), self.nexus_mods_dir.clone().into());
        obj.insert("language".into(), self.language.iso_code().into());
        obj.insert("autoLoadGameData".into(), self.auto_load_game_data.into());
        obj.insert("loadAllIcons".into(), self.load_all_icons.into());
        serde_json::Value::Object(obj).to_string()
    }

    #[must_use]
    pub fn save(&self, path: &Path) -> bool {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        crate::util::write_atomic(path, self.to_json().as_bytes()).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_legacy() {
        let dir = std::env::temp_dir().join(format!("modforge-uc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("userconfig.json");
        let cfg = UserConfig {
            game_dir: "/games/kcd2".into(),
            user_name: "nukuhack".into(),
            language: Language::from_iso_code("hu").unwrap(),
            auto_load_game_data: false,
            load_all_icons: false,
            ..Default::default()
        };
        assert!(cfg.save(&path));
        assert_eq!(UserConfig::load(&path), cfg);
        // legacy key is ignored, bad language -> English
        std::fs::write(
            &path,
            r#"{"gameDirectory":"/x","language":"xx","autoLoadGameData":"yes"}"#,
        )
        .unwrap();
        let cfg = UserConfig::load(&path);
        assert_eq!(cfg.game_dir, "");
        assert_eq!(cfg.language, Language::ENGLISH);
        assert!(cfg.auto_load_game_data);
        assert!(cfg.load_all_icons);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
