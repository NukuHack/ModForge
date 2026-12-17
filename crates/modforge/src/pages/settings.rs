//! settings page.

use super::{
    author_name_problem, card, game_dir_problems, grid_row, header, language_selector, muted_label,
    path_pick_button, pick_folder, primary_button, wide_text, App, ConfirmAction, JobMsg, PathPick,
    MUTED,
};

impl App {
    // ── Settings ──────────────────────────────────────────────────────────

    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_settings"));
        let (user_hint, auto_label, nexus_hint) = (
            self.t("ui_username_placeholder"),
            self.t("ui_load_game_data_startup"),
            self.t("ui_nexus_dir_placeholder"),
        );
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum LoadNow {
            GameData,
            Mods,
            Materials,
            Lua,
            Audio,
            Files,
            Adb,
        }
        let mut load_now: Option<LoadNow> = None;
        card(ui, "", |ui| {
            egui::Grid::new("settings_form")
                .num_columns(3)
                .spacing([12.0, 12.0])
                .show(ui, |ui| {
                    ui.label(self.t("ui_game_directory"));
                    wide_text(
                        ui,
                        &mut self.settings.game_dir,
                        "e.g. C:/SteamLibrary/…/KingdomComeDeliverance2",
                    );
                    if ui.button(self.t("ui_browse")).clicked()
                        && let Some(p) = pick_folder() {
                            self.settings.game_dir = p.display().to_string();
                            let problems = game_dir_problems(&self.settings.game_dir);
                            if modforge_core::paths::is_mods_only_workspace(
                                &self.settings.game_dir,
                            ) {
                                self.warn(
                                    "Mods-only folder: browsing/editing mods works, base-game data is unavailable"
                                        .to_owned(),
                                );
                            } else if let Some(first) = problems.first() {
                                let problem = self.t(first);
                                self.error_key("ui_gamedir_invalid", &[&problem]);
                            } else {
                                self.success_key("ui_gamedir_set", &[]);
                            }
                        }
                    ui.end_row();
                    ui.label("");
                    if ui.button("Detect via Steam").clicked() {
                        match modforge_core::steam::detect_game_dir() {
                            Some(dir) => {
                                self.settings.game_dir = dir.display().to_string();
                                self.success_key("ui_gamedir_set", &[]);
                            }
                            None => {
                                self.warn("KCD2 not found in any Steam library".to_owned());
                            }
                        }
                    }
                    ui.label("");
                    ui.end_row();
                    let author_label = self.t("ui_author_name");
                    grid_row(
                        ui,
                        author_label,
                        |ui| wide_text(ui, &mut self.settings.user_name, &user_hint),
                        |ui| {
                            ui.label("");
                        },
                    );
                    let language_label = self.t("ui_language");
                    grid_row(
                        ui,
                        "",
                        |ui| {
                            language_selector(
                                ui,
                                "settings_lang",
                                &language_label,
                                &mut self.settings.language,
                            );
                        },
                        |ui| {
                            ui.label("");
                        },
                    );
                    ui.label("");
                    ui.checkbox(&mut self.settings.auto_load, &auto_label);
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::GameData);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.settings.load_mods, "Load mods at startup")
                        .on_hover_text(
                            "Scan the Mods folder when ModForge starts. Off starts                              with no mods loaded; Load now / Refresh all still scan.",
                        );
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::Mods);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(
                        &mut self.settings.load_all_icons,
                        "Load all icons (off: only the placeholder fallback icon)",
                    )
                    .on_hover_text(
                        "Scanning every UI texture out of the game/mod paks and keeping \
                         it in RAM. Turn off to save memory/startup time; items then \
                         show no icon except the placeholder fallback.",
                    );
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(
                        &mut self.settings.load_materials,
                        "Load materials at startup",
                    )
                    .on_hover_text(
                        "Collect .mtl materials from the game Data folder when                          ModForge starts, so the Materials page is ready. Works                          even when Load game data at startup is off.",
                    );
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::Materials);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.settings.load_files, "Load files at startup")
                        .on_hover_text(
                            "Index every file in the game Data paks when ModForge                              starts, so the Files page is ready. Works even when                              Load game data at startup is off.",
                        );
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::Files);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.settings.load_adb, "Load adb at startup")
                        .on_hover_text(
                            "Collect .adb animation databases from the game Data                              folder when ModForge starts, so the ADB page is ready.                              Works even when Load game data at startup is off.",
                        );
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::Adb);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.settings.load_lua, "Load LUA at startup")
                        .on_hover_text(
                            "Collect base-game Lua scripts when ModForge starts,                              so the Scripts page is ready. Works even when Load                              game data at startup is off.",
                        );
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::Lua);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.settings.load_audio, "Load audio at startup")
                        .on_hover_text(
                            "Scan the game Data folder for .ogg/.wav audio when                              ModForge starts, so the Audio page is ready. Works                              even when Load game data at startup is off.",
                        );
                    if ui.button("Load now").clicked() {
                        load_now = Some(LoadNow::Audio);
                    }
                    ui.end_row();
                    ui.label(self.t("ui_nexus_dir"));
                    wide_text(ui, &mut self.settings.nexus_dir, &nexus_hint);
                    let browse_label = self.t("ui_browse");
                    path_pick_button(
                        ui,
                        &browse_label,
                        &mut self.settings.nexus_dir,
                        PathPick::Folder,
                    );
                    ui.end_row();
                });
        });
        match load_now {
            Some(LoadNow::GameData) => self.reload_all(),
            Some(LoadNow::Mods) => {
                self.rescan_mods();
                let n = self.forge.as_ref().map_or(0, |f| f.mods.len());
                self.info_key("ui_mods_loaded_count", &[&n.to_string()]);
            }
            Some(LoadNow::Materials) => {
                let source = self.materials.source;
                self.load_materials_source(source);
            }
            Some(LoadNow::Files) => {
                let source = self.files.source;
                self.load_files_source(source);
            }
            Some(LoadNow::Adb) => {
                let source = self.adb.source;
                self.load_adb_source(source);
            }
            Some(LoadNow::Lua) => {
                if self.scripts.dirty {
                    self.confirm_discard(crate::app::PendingDiscard::ReloadScripts);
                } else {
                    if self.scripts.source == super::ScriptsSource::Unchosen {
                        self.scripts.source = super::ScriptsSource::BaseGame;
                    }
                    self.scripts_reload();
                }
            }
            Some(LoadNow::Audio) => {
                let game_dir = self
                    .forge
                    .as_ref()
                    .map(|f| f.user_config.game_dir.clone())
                    .unwrap_or_default();
                if game_dir.trim().is_empty() {
                    self.warn("No game directory configured (Settings).".to_owned());
                } else {
                    self.scan_audio_dir(std::path::PathBuf::from(&game_dir).join("Data"));
                }
            }
            None => {}
        }
        // Load-now game data took the forge for reload: the rest
        // of this page must not render against None (splash next
        // frame). Same after Save/Refresh below.
        if self.forge.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_settings();
            }
            if ui.button(self.t("ui_refresh_all")).clicked() {
                self.reload_all();
            }
        });
        if self.forge.is_none() {
            return;
        }
        ui.add_space(12.0);
        // Bug reports: point at the log file and make its path
        // copyable in one click.
        ui.horizontal(|ui| {
            ui.label("Log file (attach to bug reports):");
            ui.label(
                egui::RichText::new(self.log.path().display().to_string())
                    .monospace()
                    .color(MUTED),
            );
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(self.log.path().display().to_string());
                self.success("Log path copied".to_owned());
            }
        });
        ui.add_space(12.0);
        self.settings_update_and_usage(ui);
    }

    /// Update-check opt-out + Trash/Backups disk usage. Both read
    /// from disk once and cache in `App` (the usage walk must not
    /// run per frame over what can be gigabytes of paks).
    pub(super) fn settings_update_and_usage(&mut self, ui: &mut egui::Ui) {
        let Some(config_dir) = self.forge.as_ref().map(|f| f.config_dir.clone()) else {
            return;
        };
        let state_file = config_dir.join("update-check.properties");
        let enabled = *self
            .update_check_enabled
            .get_or_insert_with(|| modforge_core::update::enabled(&state_file));
        let env_off = modforge_core::update::env_disabled();
        ui.horizontal(|ui| {
            let mut checked = enabled && !env_off;
            let resp = ui.add_enabled(
                !env_off,
                egui::Checkbox::new(&mut checked, self.t("ui_update_check")),
            );
            if resp.changed() {
                match modforge_core::update::set_enabled(&state_file, checked) {
                    Ok(()) => self.update_check_enabled = Some(checked),
                    Err(e) => self.error(e.to_string()),
                }
            }
            if env_off {
                muted_label(ui, self.t("ui_update_check_env"));
            }
        });
        let (trash, backups) = *self.settings_usage.get_or_insert_with(|| {
            (
                modforge_core::util::dir_usage(&config_dir.join("Trash")),
                modforge_core::util::dir_usage(&config_dir.join("Backups")),
            )
        });
        let usage = |u: (u64, usize)| {
            format!(
                "{} ({} file(s))",
                modforge_core::util::human_bytes(u.0),
                u.1
            )
        };
        ui.horizontal(|ui| {
            ui.label(self.tf("ui_trash_usage", &[&usage(trash)]));
            if ui
                .add_enabled(trash.1 > 0, egui::Button::new(self.t("ui_empty_trash")))
                .clicked()
            {
                let title = self.t("ui_empty_trash");
                let body = self.t("ui_empty_trash_confirm");
                self.confirm(title, body, ConfirmAction::EmptyTrash);
            }
        });
        ui.horizontal(|ui| {
            ui.label(self.tf("ui_backups_usage", &[&usage(backups)]));
            if ui
                .add_enabled(backups.1 > 0, egui::Button::new(self.t("ui_clear_backups")))
                .clicked()
            {
                let title = self.t("ui_clear_backups");
                let body = self.t("ui_clear_backups_confirm");
                self.confirm(title, body, ConfirmAction::ClearBackups);
            }
            if ui.button(self.t("ui_refresh")).clicked() {
                self.settings_usage = None;
            }
        });
    }

    pub(crate) fn save_settings(&mut self) {
        if let Some(problem) = author_name_problem(&self.settings.user_name) {
            self.error_key(&problem, &[]);
            return;
        }
        let problems = game_dir_problems(&self.settings.game_dir);
        if !self.settings.game_dir.trim().is_empty()
            && !modforge_core::paths::is_mods_only_workspace(&self.settings.game_dir)
            && let Some(first) = problems.first()
        {
            let problem = self.t(first);
            self.error_key("ui_gamedir_invalid", &[&problem]);
            return;
        }
        let game_dir_changed = self
            .forge
            .as_ref()
            .is_some_and(|f| f.user_config.game_dir != self.settings.game_dir.trim());
        let icons_changed = self
            .forge
            .as_ref()
            .is_some_and(|f| f.user_config.load_all_icons != self.settings.load_all_icons);
        let mods_newly_enabled = self
            .forge
            .as_ref()
            .is_some_and(|f| self.settings.load_mods && !f.user_config.load_mods);
        let autoload_newly_enabled = self.forge.as_ref().is_some_and(|f| {
            (self.settings.load_materials && !f.user_config.load_materials)
                || (self.settings.load_audio && !f.user_config.load_audio)
                || (self.settings.load_lua && !f.user_config.load_lua)
                || (self.settings.load_files && !f.user_config.load_files)
                || (self.settings.load_adb && !f.user_config.load_adb)
        });
        let Some(forge) = self.forge.as_mut() else {
            return;
        };
        self.settings
            .game_dir
            .trim()
            .clone_into(&mut forge.user_config.game_dir);
        self.settings
            .user_name
            .trim()
            .clone_into(&mut forge.user_config.user_name);
        self.settings
            .nexus_dir
            .trim()
            .clone_into(&mut forge.user_config.nexus_mods_dir);
        forge.user_config.language = self.settings.language;
        forge.user_config.auto_load_game_data = self.settings.auto_load;
        forge.user_config.load_all_icons = self.settings.load_all_icons;
        forge.user_config.load_materials = self.settings.load_materials;
        forge.user_config.load_audio = self.settings.load_audio;
        forge.user_config.load_lua = self.settings.load_lua;
        forge.user_config.load_mods = self.settings.load_mods;
        forge.user_config.load_files = self.settings.load_files;
        forge.user_config.load_adb = self.settings.load_adb;
        let save_result = forge.save_user_config();
        self.lang_choice = self.settings.language;
        match save_result {
            Ok(()) => self.success_key("ui_settings_saved", &[]),
            Err(e) => self.error_core(&e),
        }
        if mods_newly_enabled && !game_dir_changed {
            self.rescan_mods();
        }
        if autoload_newly_enabled && !game_dir_changed {
            // Just switched on: load now instead of next restart.
            self.autoload_startup_pages();
        }
        if game_dir_changed || icons_changed {
            // loaded mods belong to the old install / icon set is
            // stale; reload everything (also clears the icon cache)
            self.reload_all();
        }
    }

    /// Startup auto-load for Materials/Audio/Lua/Files (Settings
    /// toggles). Independent of auto-load-game-data: only needs
    /// game_dir. One combined job, since spawn_job drops a
    /// second job while one is busy. No game dir = silently skip.
    /// A dirty page is left alone, the others still load.
    pub(crate) fn autoload_startup_pages(&mut self) {
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let (load_materials, load_audio, load_lua, load_files, load_adb) = (
            forge.user_config.load_materials && !self.materials.dirty,
            forge.user_config.load_audio,
            forge.user_config.load_lua,
            forge.user_config.load_files && !self.files.dirty(),
            forge.user_config.load_adb && !self.adb.dirty,
        );
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        if load_lua && !self.scripts.dirty {
            // Base-game scripts, ready before the page is opened.
            self.scripts.source = super::ScriptsSource::BaseGame;
            self.scripts_reload();
        }
        if !load_materials && !load_audio && !load_files && !load_adb {
            return;
        }
        let data = std::path::PathBuf::from(&game_dir).join("Data");
        let label = format!("{game_dir}/Data");
        self.spawn_job("ui_loading", move |tx| {
            if load_materials {
                let (entries, skipped) = modforge_core::material::collect_materials(&data);
                let entries = entries
                    .into_iter()
                    .map(super::MaterialEntryState::new)
                    .collect();
                let _ = tx.send(JobMsg::MaterialsLoaded(label.clone(), entries, skipped));
            }
            if load_files {
                let (entries, skipped) = modforge_core::files::collect_file_index(&data);
                let _ = tx.send(JobMsg::FilesLoaded(label.clone(), entries, skipped));
            }
            if load_adb {
                let (entries, skipped) = modforge_core::adb::collect_adbs(&data);
                let entries = entries.into_iter().map(super::AdbEntryState::new).collect();
                let _ = tx.send(JobMsg::AdbLoaded(label, entries, skipped));
            }
            if load_audio {
                let mut files = Vec::new();
                modforge_core::pak::collect_files(&data, &mut files);
                files.retain(|f| {
                    f.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("ogg") || e.eq_ignore_ascii_case("wav")
                    })
                });
                files.sort();
                let _ = tx.send(JobMsg::AudioScanDone(data, files));
            }
        });
    }

    pub(super) fn reload_all(&mut self) {
        if self.busy.is_some() {
            return;
        }
        // take the forge out, reload on a thread, swap back;
        // RestoreForge so a panic mid-reload installs a minimal
        // forge instead of leaving the splash up forever
        if let Some(mut forge) = self.forge.take() {
            self.spawn_job_with_recovery(
                "ui_loading",
                crate::app::JobRecovery::RestoreForge,
                move |tx| {
                    forge.reload();
                    let _ = tx.send(JobMsg::Reloaded(Box::new(forge)));
                },
            );
        }
    }

    pub(super) fn import_table_diff(&mut self, index: usize) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Folder with modified tables (XML or paks)")
            .pick_folder()
        else {
            return;
        };
        let forge = self.forge();
        if forge.game.items.is_empty() {
            self.warn("Base game data not loaded — set game folder and reload first".to_owned());
            return;
        }
        let modified = modforge_core::services::load_modified_tables(&folder);
        if modified.is_empty() {
            self.warn("No table rows found in that folder".to_owned());
            return;
        }
        let diff = modforge_core::services::diff_table_rows(&modified, &forge.game.items);
        let count = diff.len();
        let forge = self.forge_mut();
        if let Some(m) = forge.mods.get_mut(index) {
            m.add_items(diff);
        }
        self.mark_unexported(index);
        self.success(format!(
            "Imported {count} changed row(s) from {} modified",
            modified.len()
        ));
    }
}
