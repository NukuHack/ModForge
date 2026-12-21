use super::items::{load_items_inner, sorted_dir_entries, GenericItems};
use crate::cfg::load_game_config;
use crate::error::Result;
use crate::language::Language;
use crate::localization::load_localizations_for;
use crate::model::{Icon, ModData, ModItem};
use crate::paths::{icons_pak, mods_dir};
use crate::user_config::UserConfig;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::path::PathBuf;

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
}

/// Base-game data as loaded off the UI thread: the GUI worker
/// computes this from a cloned config and swaps it into the
/// live `Forge`, so loading never takes the forge (and splash-
/// locks the UI) or blocks a frame.
#[derive(Debug, Default)]
pub struct GameData {
    pub config: IndexMap<String, String>,
    pub localizations: BTreeMap<Language, IndexMap<String, String>>,
    pub items: Vec<ModItem>,
    pub icons: Vec<Icon>,
    pub load_warnings: Vec<String>,
}

impl Forge {
    #[must_use]
    /// Config only: no game/mod load, no GUI strings (the GUI
    /// `App` owns `UiStrings`, lazily per language), and no
    /// config-dir creation — headless runs must not create
    /// directories as a side effect; saves create parents.
    pub fn new(config_dir: PathBuf) -> Forge {
        let user_config = UserConfig::load(&UserConfig::path_in(&config_dir));
        Forge {
            config_dir,
            user_config,
            game: ModData::game(),
            game_data_loaded: false,
            mods: Vec::new(),
            mods_loaded: false,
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
        if self.user_config.game_dir.trim().is_empty() {
            return;
        }
        let data = Self::load_game_data_snapshot(&self.user_config);
        self.apply_game_data(data);
    }

    /// Load base-game data without touching a `Forge` (worker
    /// thread entry point; pair with `apply_game_data`).
    #[must_use]
    pub fn load_game_data_snapshot(user_config: &UserConfig) -> GameData {
        let game_dir = &user_config.game_dir;
        let (items, skipped) =
            load_items_inner(&crate::paths::data_dir(game_dir), GenericItems::Skip);
        GameData {
            config: load_game_config(game_dir),
            // Startup: configured language + English fallback only; the
            // Lang page loads other languages on demand.
            localizations: load_localizations_for(
                game_dir,
                [user_config.language, Language::ENGLISH],
            ),
            items,
            // Java passed the pak file to a directory scanner, so base icons
            // never loaded; index IPL_GameData.pak directly.
            icons: index_icons_from_pak_mode(
                &icons_pak(game_dir),
                IconLoading::from_bool(user_config.load_all_icons),
            ),
            load_warnings: if skipped > 0 {
                vec![format!(
                    "{skipped} base-game pak entr{} could not be read and were skipped — the load is incomplete",
                    if skipped == 1 { "y" } else { "ies" }
                )]
            } else {
                Vec::new()
            },
        }
    }

    /// Swap worker-loaded base-game data in. Languages loaded on
    /// demand since (Lang page) survive a reload that only
    /// re-read the configured + English pair.
    pub fn apply_game_data(&mut self, data: GameData) {
        self.game.config = data.config;
        for (lang, map) in data.localizations {
            self.game.localizations.insert(lang, map);
        }
        self.game.items = data.items;
        self.game.set_icons(data.icons);
        self.game.load_warnings = data.load_warnings;
        self.game_data_loaded = true;
    }

    pub fn scan_mods(&mut self) {
        self.mods.clear();
        self.mods_loaded = false;
        if self.user_config.game_dir.trim().is_empty() {
            return;
        }
        let mods = Self::scan_mods_snapshot(&self.user_config);
        self.apply_mods(mods);
    }

    /// Scan the Mods folder without touching a `Forge` (worker
    /// thread entry point; pair with `apply_mods`).
    #[must_use]
    pub fn scan_mods_snapshot(user_config: &UserConfig) -> Vec<ModData> {
        let mods_folder = mods_dir(&user_config.game_dir);
        // Best-effort: a missing Mods folder just scans as empty.
        let _ = std::fs::create_dir_all(&mods_folder);
        let dirs: Vec<PathBuf> = sorted_dir_entries(&mods_folder)
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        let mut mods: Vec<ModData> = Vec::new();
        for dir in dirs {
            let Some(mod_data) = load_mod_with_icon_loading(
                &dir,
                IconLoading::from_bool(user_config.load_all_icons),
            ) else {
                continue;
            };
            // Duplicate modid: the first folder wins (export
            // would write both into one folder), but never
            // silently — the skipped folder is named.
            if let Some(kept) = mods.iter_mut().find(|m| m.id == mod_data.id) {
                kept.load_warnings.push(format!(
                    "mod folder {} declares the same modid {:?} as an earlier folder and was skipped — rename one modid",
                    dir.display(),
                    mod_data.id
                ));
            } else {
                mods.push(mod_data);
            }
        }
        mods
    }

    /// Swap worker-scanned mods in.
    pub fn apply_mods(&mut self, mods: Vec<ModData>) {
        self.mods = mods;
        self.mods_loaded = true;
    }

    pub fn save_user_config(&self) -> Result<()> {
        self.user_config
            .save(&UserConfig::path_in(&self.config_dir))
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

    #[test]
    fn new_creates_no_config_dir() {
        // Headless construction is side-effect free; the first
        // save creates the directory.
        let dir = std::env::temp_dir().join(format!("modforge-forge-nodir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let forge = Forge::new(dir.clone());
        assert!(!dir.exists(), "Forge::new created {}", dir.display());
        forge.save_user_config().expect("save creates parent");
        assert!(dir.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_duplicate_modid_warns_instead_of_silent_skip() {
        let dir = std::env::temp_dir().join(format!("modforge-forge-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["aaa", "bbb"] {
            let mod_dir = dir.join("Mods").join(folder);
            std::fs::create_dir_all(&mod_dir).expect("mod dir");
            std::fs::write(
                mod_dir.join("mod.manifest"),
                "<kcd_mod><info><name>Same</name><modid>same_mod</modid></info></kcd_mod>",
            )
            .expect("manifest");
        }
        let mut forge = Forge::new(dir.clone());
        forge.user_config.game_dir = dir.to_string_lossy().into_owned();
        forge.scan_mods();
        assert_eq!(forge.mods.len(), 1);
        assert!(
            forge.mods[0]
                .load_warnings
                .iter()
                .any(|w| w.contains("same modid") && w.contains("bbb")),
            "{:?}",
            forge.mods[0].load_warnings
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
