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
use super::manifest::load_mod_metadata;

/// Alphabetical sort key for a mod list: manifest name,
/// falling back to the folder name when the mod has no
/// name (then the id, for in-memory mods with neither).
/// Lowercased for case-insensitive order, matching the
/// codebase's other list sorts.
#[must_use]
pub fn mod_name_sort_key(mod_data: &ModData) -> String {
    let name = mod_data.name.trim();
    if !name.is_empty() {
        return name.to_lowercase();
    }
    mod_data
        .source_folder
        .as_ref()
        .and_then(|folder| folder.file_name())
        .map(|folder| folder.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| mod_data.id.to_lowercase())
}

/// Order a mod list alphabetically by name (folder-name
/// fallback), stable so equal names keep scan order. The
/// one ordering for the Mods page, merge page and
/// `--list-mods`: applied to the scan snapshot, so every
/// consumer sees the same list.
pub fn sort_mods_by_name(mods: &mut [ModData]) {
    mods.sort_by_cached_key(mod_name_sort_key);
}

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
        let (items, skipped, _templates, _backings) =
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
    /// thread entry point; pair with `apply_mods`). Metadata
    /// only — manifest, config and the all-kinds content
    /// inventory; item/localization/icon pools load on
    /// demand (`ModData::ensure_content_loaded`), so the
    /// scan stays fast however many mods are installed.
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
            let mod_data = load_mod_metadata(&dir);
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
        // Alphabetical by name for every consumer (Mods
        // page, merge page); duplicate-modid resolution
        // above already ran in folder scan order, so the
        // kept folder does not depend on names.
        sort_mods_by_name(&mut mods);
        mods
    }

    /// Swap worker-scanned mods in.
    pub fn apply_mods(&mut self, mut mods: Vec<ModData>) {
        // Rescans may append preserved in-memory mods after
        // the sorted snapshot; the list stays alphabetical.
        sort_mods_by_name(&mut mods);
        self.mods = mods;
        self.mods_loaded = true;
    }

    pub fn save_user_config(&self) -> Result<()> {
        self.user_config
            .save(&UserConfig::path_in(&self.config_dir))
    }
}

#[cfg(test)]
mod tests;
