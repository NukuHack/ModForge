//! `userconfig.json` in the config dir. Same keys/order as Java:
//! gameDir, userName, nexusModsDir, language (ISO code), autoLoadGameData.
//! `loadAllIcons` and the leading `"version": 1` format stamp are
//! Rust-side additions (Java ignores unknown keys). Reading
//! tolerates a missing version (old files) and a higher one
//! (newer ModForge, logged, best-effort).

use crate::error::Result;
use crate::language::Language;
use std::path::{Path, PathBuf};

/// Why [`UserConfig::set_setting`] rejected a key/value pair.
/// `Display` is the exact message the CLI prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetSettingError {
    UnknownKey { key: String },
    InvalidBool { value: String },
    UnknownLanguage { value: String },
}

impl std::fmt::Display for SetSettingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SetSettingError::UnknownKey { key } => {
                let keys: Vec<&str> = UserConfig::SETTING_KEYS.iter().map(|(k, _)| *k).collect();
                write!(f, "unknown setting '{key}' (known: {})", keys.join(", "))
            }
            SetSettingError::InvalidBool { value } => {
                write!(f, "expected true/false, got '{value}'")
            }
            SetSettingError::UnknownLanguage { value } => {
                write!(
                    f,
                    "unknown language '{value}' (try an ISO code like en or hu)"
                )
            }
        }
    }
}
impl std::error::Error for SetSettingError {}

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
    /// Load game-Data materials at startup (Materials page),
    /// independent of `auto_load_game_data`.
    pub load_materials: bool,
    /// Scan game-Data audio at startup (Audio page),
    /// independent of `auto_load_game_data`.
    pub load_audio: bool,
    /// Collect base-game Lua scripts at startup (Scripts page),
    /// independent of `auto_load_game_data`.
    pub load_lua: bool,
    /// Scan the Mods folder at startup. Off starts with no mods
    /// loaded; explicit reload still scans.
    pub load_mods: bool,
    /// Index game-Data files at startup (Files page),
    /// independent of `auto_load_game_data`.
    pub load_files: bool,
    /// Collect game-Data `.adb` animation databases at startup
    /// (ADB page), independent of `auto_load_game_data`.
    pub load_adb: bool,
    /// Index game-Data textures at startup (Browser Textures
    /// kind; own index, independent of Files), independent of
    /// `auto_load_game_data`. Replaces the old load-icons
    /// settings row (icons themselves always load now).
    pub load_textures: bool,
    /// Format version read from disk (never downgraded on save:
    /// a newer ModForge's file stays stamped as its own).
    pub version: u64,
    /// Unknown keys preserved verbatim (key, raw JSON value) so a
    /// save never destroys a newer version's or hand-added keys.
    pub extra: Vec<(String, String)>,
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
            load_materials: false,
            load_audio: false,
            load_lua: false,
            load_mods: true,
            load_files: false,
            load_adb: false,
            load_textures: false,
            version: 1,
            extra: Vec::new(),
        }
    }
}

impl UserConfig {
    #[must_use]
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join("userconfig.json")
    }

    /// The bool toggles as (JSON key, field) — one table driving
    /// load/save/settings/--set instead of four hand-synced lists.
    const fn bool_fields(&self) -> [(&'static str, bool); 9] {
        [
            ("autoLoadGameData", self.auto_load_game_data),
            ("loadAllIcons", self.load_all_icons),
            ("loadMaterials", self.load_materials),
            ("loadAudio", self.load_audio),
            ("loadLua", self.load_lua),
            ("loadMods", self.load_mods),
            ("loadFiles", self.load_files),
            ("loadAdb", self.load_adb),
            ("loadTextures", self.load_textures),
        ]
    }

    const fn bool_fields_mut(&mut self) -> [(&'static str, &mut bool); 9] {
        [
            ("autoLoadGameData", &mut self.auto_load_game_data),
            ("loadAllIcons", &mut self.load_all_icons),
            ("loadMaterials", &mut self.load_materials),
            ("loadAudio", &mut self.load_audio),
            ("loadLua", &mut self.load_lua),
            ("loadMods", &mut self.load_mods),
            ("loadFiles", &mut self.load_files),
            ("loadAdb", &mut self.load_adb),
            ("loadTextures", &mut self.load_textures),
        ]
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
        if obj
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|v| v > 1)
            && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        {
            crate::log::LogFile::in_config_dir(parent).warn(&format!(
                "{} has config version {} (this ModForge understands 1); \
                     reading it best-effort",
                path.display(),
                obj["version"]
            ));
        }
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
        for (key, field) in cfg.bool_fields_mut() {
            if let Some(b) = obj.get(key).and_then(serde_json::Value::as_bool) {
                *field = b;
            }
        }
        cfg.version = obj
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let known: Vec<&str> = cfg.bool_fields().iter().map(|(k, _)| *k).collect();
        cfg.extra = obj
            .iter()
            .filter(|(k, _)| {
                !matches!(
                    k.as_str(),
                    "version" | "gameDir" | "userName" | "nexusModsDir" | "language"
                ) && !known.contains(&k.as_str())
            })
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect();
        cfg
    }

    #[must_use]
    pub fn to_json(&self) -> String {
        // Insertion-ordered keys, compact, like the Java JsonIO writer.
        let mut obj = serde_json::Map::new();
        obj.insert("version".into(), self.version.max(1).into());
        obj.insert("gameDir".into(), self.game_dir.clone().into());
        obj.insert("userName".into(), self.user_name.clone().into());
        obj.insert("nexusModsDir".into(), self.nexus_mods_dir.clone().into());
        obj.insert("language".into(), self.language.iso_code().into());
        for (key, value) in self.bool_fields() {
            obj.insert(key.into(), value.into());
        }
        for (key, raw) in &self.extra {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                obj.insert(key.clone(), v);
            }
        }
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
        ("loadMaterials", "true/false"),
        ("loadAudio", "true/false"),
        ("loadLua", "true/false"),
        ("loadMods", "true/false"),
        ("loadFiles", "true/false"),
        ("loadAdb", "true/false"),
        ("loadTextures", "true/false"),
    ];

    /// Current settings as (key, value) pairs, in file order.
    #[must_use]
    pub fn settings(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("gameDir", self.game_dir.clone()),
            ("userName", self.user_name.clone()),
            ("nexusModsDir", self.nexus_mods_dir.clone()),
            ("language", self.language.iso_code().to_owned()),
        ];
        out.extend(
            self.bool_fields()
                .into_iter()
                .map(|(k, v)| (k, v.to_string())),
        );
        out
    }

    /// Update one setting by key (camelCase, kebab-case and
    /// snake_case spellings all work). Returns the canonical
    /// `key=value` on success.
    pub fn set_setting(
        &mut self,
        key: &str,
        value: &str,
    ) -> std::result::Result<String, SetSettingError> {
        fn parse_bool(value: &str) -> std::result::Result<bool, SetSettingError> {
            match value.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(true),
                "false" | "0" | "no" | "off" => Ok(false),
                _ => Err(SetSettingError::InvalidBool {
                    value: value.to_owned(),
                }),
            }
        }
        let normalized = key
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let canonical = match normalized.as_str() {
            "gamedir" => {
                value.clone_into(&mut self.game_dir);
                "gameDir"
            }
            "username" => {
                value.clone_into(&mut self.user_name);
                "userName"
            }
            "nexusmodsdir" => {
                value.clone_into(&mut self.nexus_mods_dir);
                "nexusModsDir"
            }
            "language" => {
                self.language = Language::from_iso_code(value.trim())
                    .or_else(|| Language::from_display_name(value.trim()))
                    .or_else(|| Language::from_name(value.trim()))
                    .ok_or_else(|| SetSettingError::UnknownLanguage {
                        value: value.to_owned(),
                    })?;
                "language"
            }
            _ => {
                // Bool toggles via the shared table (normalized
                // key compare, so kebab/snake spellings work).
                let mut found = None;
                for (name, field) in self.bool_fields_mut() {
                    if name.to_ascii_lowercase() == normalized {
                        *field = parse_bool(value)?;
                        found = Some(name);
                        break;
                    }
                }
                match found {
                    Some(name) => name,
                    None => {
                        return Err(SetSettingError::UnknownKey {
                            key: key.to_owned(),
                        });
                    }
                }
            }
        };
        // The canonical key was just set, so it is in settings().
        let (_, current) = self
            .settings()
            .into_iter()
            .find(|(k, _)| *k == canonical)
            .unwrap_or((canonical, String::new()));
        Ok(format!("{canonical}={current}"))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        // A corrupt existing file loaded as defaults; keep its
        // bytes beside the new one instead of destroying them
        // (exit/reload saves are automatic and silent).
        if let Ok(existing) = std::fs::read_to_string(path)
            && serde_json::from_str::<serde_json::Value>(
                existing.strip_prefix('\u{feff}').unwrap_or(&existing),
            )
            .is_err()
        {
            let _ = std::fs::write(path.with_extension("json.bak"), existing);
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        crate::util::write_atomic(path, self.to_json().as_bytes())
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
            load_materials: true,
            load_audio: true,
            load_lua: true,
            load_mods: false,
            load_files: true,
            load_adb: true,
            ..Default::default()
        };
        cfg.save(&path).unwrap();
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
        assert!(cfg.load_mods, "load mods defaults on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_keys_and_version_survive_save() {
        let dir = std::env::temp_dir().join(format!("modforge-uc-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("userconfig.json");
        std::fs::write(
            &path,
            r#"{"version":2,"future":{"x":1},"gameDir":"/g","loadFiles":true}"#,
        )
        .unwrap();
        let mut cfg = UserConfig::load(&path);
        assert_eq!(cfg.version, 2);
        cfg.load_audio = true;
        cfg.save(&path).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["future"]["x"], 1);
        assert_eq!(v["gameDir"], "/g");
        assert_eq!(v["loadAudio"], true);
        assert_eq!(UserConfig::load(&path), cfg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_backs_up_corrupt_existing_config() {
        let dir = std::env::temp_dir().join(format!("modforge-uc-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("userconfig.json");
        std::fs::write(&path, "{not json").unwrap();
        UserConfig::default().save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("userconfig.json.bak")).unwrap(),
            "{not json"
        );
        serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap())
            .unwrap();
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
