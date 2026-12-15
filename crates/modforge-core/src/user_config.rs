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

    /// Setting keys accepted by [`UserConfig::set_setting`], with
    /// the value shape each expects.
    pub const SETTING_KEYS: &[(&str, &str)] = &[
        ("gameDir", "path to the KCD2 install"),
        ("userName", "author name for new mods"),
        ("nexusModsDir", "path to the Nexus mods folder"),
        ("language", "ISO code or name, e.g. en, hu, English"),
        ("autoLoadGameData", "true/false"),
        ("loadAllIcons", "true/false"),
    ];

    /// Current settings as (key, value) pairs, in file order.
    #[must_use]
    pub fn settings(&self) -> Vec<(&'static str, String)> {
        vec![
            ("gameDir", self.game_dir.clone()),
            ("userName", self.user_name.clone()),
            ("nexusModsDir", self.nexus_mods_dir.clone()),
            ("language", self.language.iso_code().to_owned()),
            ("autoLoadGameData", self.auto_load_game_data.to_string()),
            ("loadAllIcons", self.load_all_icons.to_string()),
        ]
    }

    /// Update one setting by key (camelCase, kebab-case and
    /// snake_case spellings all work). Returns the canonical
    /// `key=value` on success.
    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<String, String> {
        fn parse_bool(value: &str) -> Result<bool, String> {
            match value.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(true),
                "false" | "0" | "no" | "off" => Ok(false),
                _ => Err(format!("expected true/false, got '{value}'")),
            }
        }
        let normalized = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match normalized.as_str() {
            "gamedir" => self.game_dir = value.to_owned(),
            "username" => self.user_name = value.to_owned(),
            "nexusmodsdir" => self.nexus_mods_dir = value.to_owned(),
            "language" => {
                self.language = Language::from_iso_code(value.trim())
                    .or_else(|| Language::from_display_name(value.trim()))
                    .or_else(|| Language::from_name(value.trim()))
                    .ok_or_else(|| {
                        format!("unknown language '{value}' (try an ISO code like en or hu)")
                    })?;
            }
            "autoloadgamedata" => self.auto_load_game_data = parse_bool(value)?,
            "loadallicons" => self.load_all_icons = parse_bool(value)?,
            _ => {
                let keys: Vec<&str> = Self::SETTING_KEYS.iter().map(|(k, _)| *k).collect();
                return Err(format!(
                    "unknown setting '{key}' (known: {})",
                    keys.join(", ")
                ));
            }
        }
        Ok(self
            .settings()
            .into_iter()
            .find(|(k, _)| {
                k.chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_ascii_lowercase()
                    == normalized
            })
            .map_or_else(String::new, |(k, v)| format!("{k}={v}")))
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

    #[test]
    fn set_one_setting_at_a_time() {
        let mut cfg = UserConfig::default();
        assert_eq!(
            cfg.set_setting("game-dir", "/games/kcd2").unwrap(),
            "gameDir=/games/kcd2"
        );
        assert_eq!(
            cfg.set_setting("loadAllIcons", "off").unwrap(),
            "loadAllIcons=false"
        );
        assert!(!cfg.load_all_icons);
        assert_eq!(cfg.set_setting("language", "hu").unwrap(), "language=hu");
        cfg.set_setting("language", "xx").unwrap_err();
        cfg.set_setting("autoLoadGameData", "maybe").unwrap_err();
        cfg.set_setting("nope", "1").unwrap_err();
        // untouched settings keep their values
        assert_eq!(cfg.game_dir, "/games/kcd2");
        assert!(cfg.auto_load_game_data);
    }
}
