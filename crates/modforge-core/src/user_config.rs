//! `userconfig.json` in the config dir. Same keys as Java:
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
    InvalidNumber { value: String },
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
            SetSettingError::InvalidNumber { value } => {
                write!(f, "expected a whole number 0..=4096, got '{value}'")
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

/// The bool toggles, declared once: field, JSON/`--set` key,
/// default, doc. Struct fields, `Default`, the load/save
/// tables and `SETTING_KEYS` all expand from this list (the
/// X-macro pattern), so adding a toggle is one line here plus
/// its settings row — the four hand-synced lists it replaces
/// could drift (a key saved but not settable, a default that
/// disagreed with the table). Macros cannot expand to struct
/// fields, so each callback expands to a whole item.
macro_rules! for_each_bool_field {
    ($m:ident) => {
        $m! {
            auto_load_game_data, "autoLoadGameData", true,
                "Load base-game data at startup.";
            load_all_icons, "loadAllIcons", true,
                "Scan and keep every UI icon texture in RAM. Off loads only the placeholder fallback icon.";
            load_materials, "loadMaterials", false,
                "Load game-Data materials at startup (Materials page), independent of `auto_load_game_data`.";
            load_audio, "loadAudio", false,
                "Scan game-Data audio at startup (Audio page), independent of `auto_load_game_data`.";
            load_lua, "loadLua", false,
                "Collect base-game Lua scripts at startup (Scripts page), independent of `auto_load_game_data`.";
            load_mods, "loadMods", true,
                "Scan the Mods folder at startup. Off starts with no mods loaded; explicit reload still scans.";
            load_files, "loadFiles", false,
                "Index game-Data files at startup (Files page), independent of `auto_load_game_data`.";
            load_adb, "loadAdb", false,
                "Collect game-Data `.adb` animation databases at startup (ADB page), independent of `auto_load_game_data`.";
            load_textures, "loadTextures", false,
                "Index game-Data textures at startup (Browser Textures kind; own index, independent of Files), independent of `auto_load_game_data`. Replaces the old load-icons settings row (icons themselves always load now).";
            hotpak_feeding, "hotpakFeeding", false,
                "Dev only: detect KCD2Tools HotPak and offer to point its Paks= watch config at an exported pak. Off by default; runtime mounting stays HotPak's.";
            copy_modding_eula, "copyModdingEula", true,
                "Copy modding_eula.txt from the game/tools install into a new mod on first save, when found (never fabricated).";
            loose_overrides_last, "looseOverridesLast", false,
                "Export/merge default: loose Data files pack into zzz_<modid>_loose.pak so they load after the mod's other Data paks (lexicographic pak order inference, unproven in game). Off by default.";
            preview_icons, "previewIcons", true,
                "Show list preview icons/thumbnails (Textures rows, item icons). Off skips their decode work; placeholders keep row layout. The detail big preview is unaffected.";
            merge_loc_fallback, "mergeLocFallback", false,
                "Merge default: fill localization keys missing in a shipped language from the fallback chain (merge page can override per merge). Off by default; whether the game falls back on its own is unproven."

        }
    };
}

macro_rules! define_user_config {
    ($($field:ident, $key:literal, $default:expr, $doc:literal);*) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct UserConfig {
            pub game_dir: String,
            pub user_name: String,
            pub nexus_mods_dir: String,
            /// Cryengine Converter executable (or folder
            /// containing it) for model GLB export; empty =
            /// auto-discover (tools folder, then PATH).
            pub converter_path: String,
            /// Blender executable (or folder containing it)
            /// for Open in Blender; empty = auto-discover.
            pub blender_path: String,
            /// Official rc.exe (or folder containing it)
            /// for model round-trip compile; empty =
            /// auto-discover (Steam libraries/official
            /// tools, tools folder, PATH). Never bundled.
            pub rc_path: String,
            pub language: Language,
            /// Export pak split limit in MiB (0 = off, the
            /// default). Data paks larger than this export
            /// as `<name>-part0.pak`... (GUIDE Export).
            pub pak_split_limit_mib: u64,
            /// Localization fallback chain for merge fill
            /// (ISO codes/names, comma separated; English
            /// appended when missing). Only read when
            /// `merge_loc_fallback` or the merge-page
            /// toggle is on.
            pub merge_loc_fallback_chain: String,
            $(#[doc = $doc] pub $field: bool,)*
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
                    converter_path: String::new(),
                    blender_path: String::new(),
                    rc_path: String::new(),
                    language: Language::ENGLISH,
                    pak_split_limit_mib: 0,
                    merge_loc_fallback_chain: "es, fr, de, en".into(),
                    $($field: $default,)*
                    version: 1,
                    extra: Vec::new(),
                }
            }
        }
    };
}
macro_rules! bool_fields_table {
    ($($field:ident, $key:literal, $default:expr, $doc:literal);*) => {
        /// The bool toggles as (JSON key, field) — one table
        /// driving load/save/settings/`--set`.
        const fn bool_fields(&self) -> [(&'static str, bool); { 0 $(+ { let _ = stringify!($field); 1 })* }] {
            [$(($key, self.$field)),*]
        }
        const fn bool_fields_mut(&mut self) -> [(&'static str, &mut bool); { 0 $(+ { let _ = stringify!($field); 1 })* }] {
            [$(($key, &mut self.$field)),*]
        }
    };
}
macro_rules! define_setting_keys {
    ($($field:ident, $key:literal, $default:expr, $doc:literal);*) => {
        /// Setting keys accepted by [`UserConfig::set_setting`], with
        /// the value shape each expects.
        pub const SETTING_KEYS: &[(&str, &str)] = &[
            ("gameDir", "path"),
            ("userName", "name"),
            ("nexusModsDir", "path"),
            ("converterPath", "path (empty = auto-discover)"),
            ("blenderPath", "path (empty = auto-discover)"),
            ("language", "ISO code or name, e.g. en, hu, English"),
            ("pakSplitLimitMiB", "MiB 0..=4096, 0 = pak splitting off"),
            ("mergeLocFallbackChain", "languages, e.g. es, fr, de, en"),
            $(($key, "true/false"),)*
        ];
    };
}

for_each_bool_field!(define_user_config);

impl UserConfig {
    #[must_use]
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join("userconfig.json")
    }

    for_each_bool_field!(bool_fields_table);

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
        if let Some(v) = get_str("converterPath") {
            cfg.converter_path = v;
        }
        if let Some(v) = get_str("blenderPath") {
            cfg.blender_path = v;
        }
        if let Some(v) = get_str("rcPath") {
            cfg.rc_path = v;
        }
        cfg.pak_split_limit_mib = obj
            .get("pakSplitLimitMiB")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            .min(4096);
        if let Some(v) = get_str("mergeLocFallbackChain") {
            cfg.merge_loc_fallback_chain = v;
        }
        if let Some(code) = get_str("language") {
            cfg.language = Language::from_any(&code).unwrap_or(Language::ENGLISH);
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
                    "version"
                        | "gameDir"
                        | "userName"
                        | "nexusModsDir"
                        | "converterPath"
                        | "blenderPath"
                        | "rcPath"
                        | "language"
                        | "pakSplitLimitMiB"
                        | "mergeLocFallbackChain"
                ) && !known.contains(&k.as_str())
            })
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect();
        cfg
    }

    #[must_use]
    pub fn to_json(&self) -> String {
        // Compact. serde_json is built without `preserve_order`,
        // so Map is a BTreeMap: keys come out sorted, not in
        // insertion (or Java) order. Readers don't care.
        let mut obj = serde_json::Map::new();
        obj.insert("version".into(), self.version.max(1).into());
        obj.insert("gameDir".into(), self.game_dir.clone().into());
        obj.insert("userName".into(), self.user_name.clone().into());
        obj.insert("nexusModsDir".into(), self.nexus_mods_dir.clone().into());
        obj.insert("converterPath".into(), self.converter_path.clone().into());
        obj.insert("blenderPath".into(), self.blender_path.clone().into());
        obj.insert("rcPath".into(), self.rc_path.clone().into());
        obj.insert("language".into(), self.language.iso_code().into());
        obj.insert("pakSplitLimitMiB".into(), self.pak_split_limit_mib.into());
        obj.insert(
            "mergeLocFallbackChain".into(),
            self.merge_loc_fallback_chain.clone().into(),
        );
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

    for_each_bool_field!(define_setting_keys);

    /// Current settings as (key, value) pairs, in file order.
    #[must_use]
    pub fn settings(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("gameDir", self.game_dir.clone()),
            ("userName", self.user_name.clone()),
            ("nexusModsDir", self.nexus_mods_dir.clone()),
            ("converterPath", self.converter_path.clone()),
            ("blenderPath", self.blender_path.clone()),
            ("rcPath", self.rc_path.clone()),
            ("language", self.language.iso_code().to_owned()),
            ("pakSplitLimitMiB", self.pak_split_limit_mib.to_string()),
            (
                "mergeLocFallbackChain",
                self.merge_loc_fallback_chain.clone(),
            ),
        ];
        out.extend(
            self.bool_fields()
                .into_iter()
                .map(|(k, v)| (k, v.to_string())),
        );
        out
    }

    /// One bool toggle by its JSON key (`None` = not a bool
    /// setting). Lets callers table-drive toggle checks
    /// (autoload, newly-enabled) instead of naming fields.
    #[must_use]
    pub fn bool_value(&self, key: &str) -> Option<bool> {
        self.bool_fields()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
    }

    /// Any of `keys` switched on in `self` vs `old` (settings
    /// save: load now instead of next restart).
    #[must_use]
    pub fn newly_enabled(&self, old: &UserConfig, keys: &[&str]) -> bool {
        keys.iter()
            .any(|key| self.bool_value(key) == Some(true) && old.bool_value(key) != Some(true))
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
            "converterpath" => {
                value.clone_into(&mut self.converter_path);
                "converterPath"
            }
            "blenderpath" => {
                value.clone_into(&mut self.blender_path);
                "blenderPath"
            }
            "rcpath" => {
                value.clone_into(&mut self.rc_path);
                "rcPath"
            }
            "paksplitlimitmib" => {
                self.pak_split_limit_mib = value
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n <= 4096)
                    .ok_or_else(|| SetSettingError::InvalidNumber {
                        value: value.to_owned(),
                    })?;
                "pakSplitLimitMiB"
            }
            "mergelocfallbackchain" => {
                // Validate now so --set cannot store a chain
                // every merge then refuses.
                crate::mod_merge::parse_fallback_chain(value).map_err(|_| {
                    SetSettingError::UnknownLanguage {
                        value: value.to_owned(),
                    }
                })?;
                value.clone_into(&mut self.merge_loc_fallback_chain);
                "mergeLocFallbackChain"
            }
            "language" => {
                self.language = Language::from_any(value.trim()).ok_or_else(|| {
                    SetSettingError::UnknownLanguage {
                        value: value.to_owned(),
                    }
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

    /// Pak split limit as bytes (`None` = off).
    #[must_use]
    pub fn pak_split_limit_bytes(&self) -> Option<u64> {
        (self.pak_split_limit_mib > 0).then(|| self.pak_split_limit_mib * 1024 * 1024)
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
mod tests;
