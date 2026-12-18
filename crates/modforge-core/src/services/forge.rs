use super::items::{load_items_inner, sorted_dir_entries, GenericItems};
use crate::cfg::load_game_config;
use crate::error::Result;
use crate::language::Language;
use crate::localization::{load_localizations_for, load_one_language};
use crate::model::ModData;
use crate::paths::{icons_pak, mods_dir};
use crate::user_config::UserConfig;
use std::path::{Path, PathBuf};

use super::icons::{index_icons_from_pak_mode, IconLoading};
use super::manifest::load_mod_with_icon_loading;

// ── Forge state ───────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct Forge {
    pub config_dir: PathBuf,
    pub user_config: UserConfig,
    pub game: ModData,
    /// Base-game data was actually loaded (startup toggle, Load
    /// now, or the Items page Load button). False with empty
    /// `game.items` means "not loaded", not "loaded but empty" —
    /// the Items page keys its empty state on this.
    pub game_data_loaded: bool,
    pub mods: Vec<ModData>,
    /// The Mods folder was actually scanned. False with empty
    /// `mods` means "not loaded" (load-mods off), not "none
    /// found" — the Mods page keys its empty state on this.
    pub mods_loaded: bool,
    pub ui: crate::localization::UiStrings,
}

impl Forge {
    #[must_use]
    pub fn new(config_dir: PathBuf) -> Forge {
        // Best-effort: config load falls back to defaults and the
        // first save surfaces any real error.
        let _ = std::fs::create_dir_all(&config_dir);
        let user_config = UserConfig::load(&UserConfig::path_in(&config_dir));
        Forge {
            config_dir,
            user_config,
            game: ModData::game(),
            game_data_loaded: false,
            mods: Vec::new(),
            mods_loaded: false,
            ui: crate::localization::UiStrings::load(),
        }
    }

    /// Load game data (if configured + auto-load) and scan mods
    /// (unless load-mods is off; explicit reload still scans).
    pub fn init(&mut self) {
        if self.user_config.auto_load_game_data {
            self.load_game_data();
        }
        if self.user_config.load_mods {
            self.scan_mods();
        }
    }

    pub fn reload(&mut self) {
        // Best-effort flush before reload; Settings save is the
        // user-visible path and reports its own errors.
        let _ = self.save_user_config();
        self.load_game_data();
        self.scan_mods();
    }

    pub fn load_game_data(&mut self) {
        let game_dir = self.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        self.game.config = load_game_config(&game_dir);
        // Startup: configured language + English fallback only; the
        // Lang page loads other languages on demand.
        self.game.localizations =
            load_localizations_for(&game_dir, [self.user_config.language, Language::ENGLISH]);
        self.game.items = load_items_inner(&Path::new(&game_dir).join("Data"), GenericItems::Skip);
        // Java passed the pak file to a directory scanner, so base icons
        // never loaded; index IPL_GameData.pak directly.
        self.game.icons = index_icons_from_pak_mode(
            &icons_pak(&game_dir),
            IconLoading::from_bool(self.user_config.load_all_icons),
        );
        self.game_data_loaded = true;
    }

    /// Load one game language on demand (Lang page).
    pub fn ensure_game_language(&mut self, lang: Language) {
        if self.game.localizations.contains_key(&lang) {
            return;
        }
        let game_dir = self.user_config.game_dir.clone();
        if let Some(map) = load_one_language(&game_dir, lang) {
            self.game.localizations.insert(lang, map);
        }
    }

    pub fn scan_mods(&mut self) {
        self.mods.clear();
        self.mods_loaded = false;
        let game_dir = self.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        let mods_folder = mods_dir(&game_dir);
        // Best-effort: a missing Mods folder just scans as empty.
        let _ = std::fs::create_dir_all(&mods_folder);
        let dirs: Vec<PathBuf> = sorted_dir_entries(&mods_folder)
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        for dir in dirs {
            if let Some(mod_data) = load_mod_with_icon_loading(
                &dir,
                IconLoading::from_bool(self.user_config.load_all_icons),
            ) && !self.mods.iter().any(|m| m.id == mod_data.id)
            {
                self.mods.push(mod_data);
            }
        }
        self.mods_loaded = true;
    }

    pub fn save_user_config(&self) -> Result<()> {
        self.user_config
            .save(&UserConfig::path_in(&self.config_dir))
    }

    #[must_use]
    pub fn text(&self, key: &str, args: &[&str]) -> String {
        self.ui.get(self.user_config.language, key, args)
    }

    #[must_use]
    pub fn text_ref<'a>(&'a self, key: &'a str) -> std::borrow::Cow<'a, str> {
        self.ui.get_ref(self.user_config.language, key)
    }
}

#[cfg(test)]
mod tests {
    use super::Forge;

    #[test]
    fn loaded_flags_distinguish_not_loaded_from_loaded_empty() {
        let dir = std::env::temp_dir().join(format!("modforge-forge-flags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut forge = Forge::new(dir.clone());
        forge.user_config.auto_load_game_data = false;
        forge.user_config.load_mods = false;
        forge.user_config.game_dir = dir.to_string_lossy().into_owned();
        forge.init();
        assert!(!forge.game_data_loaded, "toggle off: not loaded");
        assert!(!forge.mods_loaded, "toggle off: not loaded");
        // Explicit loads against an empty game dir: loaded, but empty.
        forge.load_game_data();
        forge.scan_mods();
        assert!(forge.game_data_loaded);
        assert!(forge.mods_loaded);
        assert!(forge.mods.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
