//! settings page.

use super::{
    author_name_problem, card, game_dir_problems, grid_row, language_selector, muted_label,
    page_header, path_pick_button, pick_folder, primary_button, wide_text, App, BrowserKind,
    ConfirmAction, FilesTarget, JobMsg, LoadQueueState, PageSource, PathPick, QueuedLoad,
    UnloadTarget, MUTED,
};

/// Browser-kind autoload toggles (JSON keys): settings save
/// loads newly-enabled kinds now; startup loads enabled ones.
const AUTOLOAD_KEYS: &[&str] = &[
    "loadMaterials",
    "loadAudio",
    "loadLua",
    "loadFiles",
    "loadAdb",
    "loadTextures",
];

impl App {
    // ── Settings ──────────────────────────────────────────────────────────

    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_settings"),
            "Game folder, startup loads and update check.",
        );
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
            Textures,
        }
        #[derive(Clone, Copy)]
        enum LoadAction {
            Load(LoadNow),
            Unload(LoadNow),
        }
        let mut load_action: Option<LoadAction> = None;
        // Loaded state per row: Load now only when not loaded;
        // loaded rows get Reload + Unload instead.
        let loaded = |kind: LoadNow, app: &Self| match kind {
            LoadNow::GameData => app.forge.as_ref().is_some_and(|f| f.game_data_loaded),
            LoadNow::Mods => app.forge.as_ref().is_some_and(|f| f.mods_loaded),
            LoadNow::Materials => app.materials.loaded_source.is_some(),
            LoadNow::Lua => app.scripts_loaded(),
            LoadNow::Audio => app.audio.loaded_source.is_some(),
            LoadNow::Files => app.files.loaded_source.is_some(),
            LoadNow::Adb => app.adb.loaded_source.is_some(),
            LoadNow::Textures => app.textures.loaded_source.is_some(),
        };
        let loaded_flags: Vec<(LoadNow, bool)> = [
            LoadNow::GameData,
            LoadNow::Mods,
            LoadNow::Materials,
            LoadNow::Lua,
            LoadNow::Audio,
            LoadNow::Files,
            LoadNow::Adb,
            LoadNow::Textures,
        ]
        .into_iter()
        .map(|k| (k, loaded(k, self)))
        .collect();
        let is_loaded = |kind: LoadNow| {
            loaded_flags
                .iter()
                .find(|(k, _)| *k == kind)
                .is_some_and(|(_, v)| *v)
        };
        let (reload_label, unload_label, textures_label) = (
            self.t("ui_reload"),
            self.t("ui_unload"),
            self.t("ui_load_textures_startup"),
        );
        let (load_now_label, queued_label, loading_label, queued_hint) = (
            self.t("ui_load_now"),
            self.t("ui_load_queued"),
            self.t("ui_load_loading"),
            self.t("ui_load_queued_hint"),
        );
        let browser_kind = |kind: LoadNow| match kind {
            LoadNow::Materials => Some(BrowserKind::Materials),
            LoadNow::Lua => Some(BrowserKind::Scripts),
            LoadNow::Audio => Some(BrowserKind::Audio),
            LoadNow::Files => Some(BrowserKind::Files),
            LoadNow::Adb => Some(BrowserKind::Adb),
            LoadNow::Textures => Some(BrowserKind::Textures),
            LoadNow::GameData | LoadNow::Mods => None,
        };
        let queued_loads: Vec<(LoadNow, QueuedLoad)> = loaded_flags
            .iter()
            .map(|(k, _)| {
                let load = match browser_kind(*k) {
                    Some(kind) => QueuedLoad::kind(kind, self.pointed_source(kind)),
                    None if *k == LoadNow::GameData => QueuedLoad::GameData,
                    None => QueuedLoad::Mods,
                };
                (*k, load)
            })
            .collect();
        let queued_load = |kind: LoadNow| {
            queued_loads
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, load)| load.clone())
                .expect("every Settings row has a queued load")
        };
        // Kind rows show queued/running from any source.
        let queue_states: Vec<(LoadNow, LoadQueueState)> = loaded_flags
            .iter()
            .map(|(k, _)| {
                let state = match browser_kind(*k) {
                    Some(kind) => self.kind_queue_state(kind),
                    None => self.load_queue.state(&queued_load(*k)),
                };
                (*k, state)
            })
            .collect();
        let load_buttons =
            |ui: &mut egui::Ui, is_loaded: bool, kind: LoadNow, action: &mut Option<LoadAction>| {
                // Fixed size: Load now / Queued… / Loading…
                // (and Reload) never resize the row. Queued
                // is clickable = cancel; Loading dedupes.
                let state = queue_states
                    .iter()
                    .find(|(k, _)| *k == kind)
                    .map_or(LoadQueueState::Idle, |(_, v)| *v);
                let label = match state {
                    LoadQueueState::Running => &loading_label,
                    LoadQueueState::Queued(_) => &queued_label,
                    LoadQueueState::Idle if is_loaded => &reload_label,
                    LoadQueueState::Idle => &load_now_label,
                };
                ui.horizontal(|ui| {
                    let button = ui.add_sized([92.0, 24.0], egui::Button::new(label.as_str()));
                    let button = if matches!(state, LoadQueueState::Queued(_)) {
                        button.on_hover_text(queued_hint.as_str())
                    } else {
                        button
                    };
                    if button.clicked() {
                        *action = Some(LoadAction::Load(kind));
                    }
                    if is_loaded
                        && ui
                            .add_sized([92.0, 24.0], egui::Button::new(unload_label.as_str()))
                            .clicked()
                    {
                        *action = Some(LoadAction::Unload(kind));
                    }
                });
            };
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
                    // Toggle rows as a table: group label, label,
                    // hover, field accessor, Load-now kind. Adding
                    // a toggle is one row here (+ the core field
                    // table line); order/labels/buttons unchanged.
                    type ToggleRow<'a> = (
                        &'static str,
                        std::borrow::Cow<'a, str>,
                        Option<&'static str>,
                        fn(&mut modforge_core::user_config::UserConfig) -> &mut bool,
                        LoadNow,
                    );
                    let toggle_rows: [ToggleRow<'_>; 8] = [
                        ("", std::borrow::Cow::Borrowed(&auto_label), None,
                         |c| &mut c.auto_load_game_data, LoadNow::GameData),
                        ("", std::borrow::Cow::Borrowed("Load mods at startup"),
                         Some("Scan the Mods folder when ModForge starts (manifest, config and file inventory only; items/localization load on demand). Off starts with no mods loaded; Load now / Refresh all still scan."),
                         |c| &mut c.load_mods, LoadNow::Mods),
                        ("Browser kinds:", std::borrow::Cow::Borrowed(&textures_label),
                         Some("Index game Data textures when ModForge starts, so the Browser Textures kind is ready (its own index, independent of Files). Works even when Load game data at startup is off."),
                         |c| &mut c.load_textures, LoadNow::Textures),
                        ("", std::borrow::Cow::Borrowed("Load materials at startup"),
                         Some("Collect .mtl materials from the game Data folder when ModForge starts, so the Browser Materials kind is ready. Works even when Load game data at startup is off."),
                         |c| &mut c.load_materials, LoadNow::Materials),
                        ("", std::borrow::Cow::Borrowed("Load files at startup"),
                         Some("Index every file in the game Data paks when ModForge starts, so the Browser Files kind (and every raw file section) is ready. Works even when Load game data at startup is off."),
                         |c| &mut c.load_files, LoadNow::Files),
                        ("", std::borrow::Cow::Borrowed("Load adb at startup"),
                         Some("Collect .adb animation databases from the game Data folder when ModForge starts, so the Browser ADB kind is ready. Works even when Load game data at startup is off."),
                         |c| &mut c.load_adb, LoadNow::Adb),
                        ("", std::borrow::Cow::Borrowed("Load LUA at startup"),
                         Some("Collect base-game Lua scripts when ModForge starts, so the Browser Scripts kind is ready. Works even when Load game data at startup is off."),
                         |c| &mut c.load_lua, LoadNow::Lua),
                        ("", std::borrow::Cow::Borrowed("Load audio at startup"),
                         Some("Scan the game Data folder for .ogg/.wav audio when ModForge starts, so the Browser Audio kind is ready. Works even when Load game data at startup is off."),
                         |c| &mut c.load_audio, LoadNow::Audio),
                    ];
                    for (group, label, hover, field, kind) in toggle_rows {
                        ui.label(group);
                        let checkbox = ui.checkbox(field(&mut self.settings), label.as_ref());
                        if let Some(hover) = hover {
                            checkbox.on_hover_text(hover);
                        }
                        load_buttons(ui, is_loaded(kind), kind, &mut load_action);
                        ui.end_row();
                    }
                    ui.label(self.t("ui_nexus_dir"));
                    wide_text(ui, &mut self.settings.nexus_mods_dir, &nexus_hint);
                    let browse_label = self.t("ui_browse");
                    path_pick_button(
                        ui,
                        &browse_label,
                        &mut self.settings.nexus_mods_dir,
                        PathPick::Folder,
                    );
                    ui.end_row();
                    // Model export tools: external programs,
                    // never bundled. Empty = auto-discover
                    // (tools folder, then PATH); a folder
                    // containing the tool also works (KCD2
                    // Blender Toolkit detect-only).
                    let tool_hint = self.t("ui_tool_path_placeholder");
                    let converter_label = self.t("ui_converter_path");
                    let blender_label = self.t("ui_blender_path");
                    let rc_label = self.t("ui_rc_path");
                    for (label, field) in [
                        (converter_label, &mut self.settings.converter_path),
                        (blender_label, &mut self.settings.blender_path),
                        (rc_label, &mut self.settings.rc_path),
                    ] {
                        ui.label(label);
                        wide_text(ui, field, &tool_hint);
                        if ui.button(&browse_label).clicked()
                            && let Some(picked) = rfd::FileDialog::new().pick_file()
                        {
                            *field = picked.display().to_string();
                        }
                        ui.end_row();
                    }
                    // Stage 3: explicit add-on install +
                    // rc.exe compile. Neither runs silently;
                    // both are deliberate clicks with pickers.
                    ui.label("");
                    ui.horizontal(|ui| {
                        let install_label = self.t("ui_install_blender_addon");
                        let install_hover = self.t("ui_install_blender_addon_hover");
                        if ui.button(install_label).on_hover_text(install_hover).clicked() {
                            self.install_blender_addon_clicked();
                        }
                        let compile_label = self.t("ui_compile_model");
                        let compile_hover = self.t("ui_compile_model_hover");
                        if ui.button(compile_label).on_hover_text(compile_hover).clicked() {
                            self.compile_model_clicked();
                        }
                    });
                    ui.label("");
                    ui.end_row();
                    ui.label(self.t("ui_pak_split_limit"));
                    ui.add(
                        egui::DragValue::new(&mut self.settings.pak_split_limit_mib)
                            .range(0..=4096)
                            .suffix(" MiB"),
                    )
                    .on_hover_text(self.t("ui_pak_split_limit_note"));
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    let eula_label = self.t("ui_copy_modding_eula");
                    ui.checkbox(&mut self.settings.copy_modding_eula, eula_label)
                        .on_hover_text(self.t("ui_copy_modding_eula_note"));
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    let preview_icons_label = self.t("ui_preview_icons");
                    ui.checkbox(&mut self.settings.preview_icons, preview_icons_label)
                        .on_hover_text(self.t("ui_preview_icons_note"));
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    let hotpak_label = self.t("ui_hotpak_feeding");
                    ui.checkbox(&mut self.settings.hotpak_feeding, hotpak_label)
                        .on_hover_text(self.t("ui_hotpak_feeding_note"));
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    let loc_fallback_label = self.t("ui_merge_loc_fallback");
                    ui.checkbox(&mut self.settings.merge_loc_fallback, loc_fallback_label)
                        .on_hover_text(self.t("ui_merge_loc_fallback_note"));
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    let loose_label = self.t("ui_loose_overrides_last");
                    ui.checkbox(&mut self.settings.loose_overrides_last, loose_label)
                        .on_hover_text(self.t("ui_loose_overrides_last_note"));
                    ui.label("");
                    ui.end_row();
                    ui.label(self.t("ui_merge_loc_fallback_chain"));
                    wide_text(
                        ui,
                        &mut self.settings.merge_loc_fallback_chain,
                        "es, fr, de, en",
                    );
                    ui.label("");
                    ui.end_row();
                });
        });
        // Clicks enqueue FIFO: while one load runs the
        // next clicks queue (Queued… on the button, click
        // again to cancel) instead of being busy-refused.
        match load_action {
            Some(LoadAction::Load(kind)) => self.enqueue_load(queued_load(kind)),
            Some(LoadAction::Unload(kind)) => {
                if let Some(bk) = browser_kind(kind) {
                    self.load_queue.cancel_queued_matching(
                        |load| matches!(load, QueuedLoad::Kind { kind: k, .. } if *k == bk),
                    );
                } else {
                    let load = queued_load(kind);
                    self.load_queue
                        .cancel_queued_matching(|queued| queued == &load);
                }
                self.unload_kind(match kind {
                    LoadNow::GameData => UnloadTarget::Game,
                    LoadNow::Mods => UnloadTarget::Mods,
                    LoadNow::Materials => UnloadTarget::Kind(BrowserKind::Materials),
                    LoadNow::Lua => UnloadTarget::Kind(BrowserKind::Scripts),
                    LoadNow::Audio => UnloadTarget::Kind(BrowserKind::Audio),
                    LoadNow::Files => UnloadTarget::Kind(BrowserKind::Files),
                    LoadNow::Adb => UnloadTarget::Kind(BrowserKind::Adb),
                    LoadNow::Textures => UnloadTarget::Kind(BrowserKind::Textures),
                });
            }
            None => {}
        }
        // Loads run on workers and swap into the live forge:
        // this page (and every other) stays usable meanwhile,
        // only the sidebar spinner shows.
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_settings();
            }
            let refresh_label = match self.load_queue.state(&QueuedLoad::ReloadAll) {
                LoadQueueState::Running => self.t("ui_load_loading"),
                LoadQueueState::Queued(_) => self.t("ui_load_queued"),
                LoadQueueState::Idle => self.t("ui_refresh_all"),
            };
            if ui
                .add_sized([120.0, 24.0], egui::Button::new(refresh_label.as_str()))
                .clicked()
            {
                self.enqueue_load(QueuedLoad::ReloadAll);
            }
        });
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
        if self.settings.hotpak_feeding {
            ui.add_space(12.0);
            self.hotpak_section(ui);
        }
        ui.add_space(12.0);
        self.settings_update_and_usage(ui);
    }

    /// HotPak feeding (dev only, opt-in): detect the
    /// upstream tool on an explicit click, show its
    /// `Paks=` value and log tail, and point `Paks=` at an
    /// exported pak after a confirm naming the old value.
    /// Runtime mounting stays HotPak's.
    pub(super) fn hotpak_section(&mut self, ui: &mut egui::Ui) {
        let title = self.t("ui_hotpak_title");
        card(ui, &title, |ui| {
            ui.label(self.t("ui_hotpak_note"));
            ui.horizontal(|ui| {
                if ui.button(self.t("ui_hotpak_detect")).clicked() {
                    let game_dir = self.settings.game_dir.clone();
                    self.hotpak_found = Some(modforge_core::hotpak::detect_hotpak(
                        std::path::Path::new(&game_dir),
                    ));
                }
                if ui.button(self.t("ui_hotpak_open")).clicked() {
                    crate::app::open_in_browser(modforge_core::hotpak::HOTPAK_URL);
                }
            });
            match &self.hotpak_found {
                None => {
                    muted_label(ui, self.t("ui_hotpak_unchecked"));
                }
                Some(found) if found.is_empty() => {
                    ui.label(self.t("ui_hotpak_none"));
                }
                Some(found) => {
                    for install in found {
                        ui.label(format!(
                            "{}{}",
                            install.asi.display(),
                            if install.disabled {
                                " (.asi.disabled)"
                            } else {
                                ""
                            }
                        ));
                        muted_label(
                            ui,
                            format!(
                                "Paks={}",
                                install.paks_value.as_deref().unwrap_or("(unset)")
                            ),
                        );
                        if let Some(log) = &install.log
                            && let Some(tail) = modforge_core::hotpak::log_tail(log, 5)
                        {
                            for line in tail {
                                ui.label(egui::RichText::new(line).monospace().color(MUTED));
                            }
                        }
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.label(self.t("ui_hotpak_pak"));
                wide_text(ui, &mut self.hotpak_pak, "…/Mods/<modid>/Data/<modid>.pak");
                if ui.button(self.t("ui_copy_path")).clicked() {
                    ui.ctx().copy_text(self.hotpak_pak.clone());
                    self.success_key("ui_hotpak_copied", &[]);
                }
            });
            let install = self.hotpak_found.as_ref().and_then(|found| {
                found
                    .iter()
                    .find(|f| !f.disabled)
                    .or_else(|| found.first())
                    .cloned()
            });
            let can_point = install.is_some() && !self.hotpak_pak.trim().is_empty();
            if ui
                .add_enabled(can_point, egui::Button::new(self.t("ui_hotpak_point")))
                .clicked()
                && let Some(install) = install
            {
                let pak = std::path::PathBuf::from(self.hotpak_pak.trim());
                let body = self.tf(
                    "ui_hotpak_point_confirm",
                    &[
                        &install.ini_path().display().to_string(),
                        install.paks_value.as_deref().unwrap_or("(unset)"),
                        &pak.display().to_string(),
                    ],
                );
                let title = self.t("ui_hotpak_point");
                self.confirm(
                    title,
                    body,
                    ConfirmAction::HotPakPoint {
                        ini: install.ini_path(),
                        pak,
                    },
                );
            }
        });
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

    /// Settings Unload: free one kind's data and return its
    /// page to the not-loaded state. Dirty/unexported work is
    /// never silently dropped: unload refuses with a warning
    /// until it is saved/exported.
    pub(crate) fn unload_kind(&mut self, target: UnloadTarget) {
        let label = match target {
            UnloadTarget::Game => "game",
            UnloadTarget::Mods => "mods",
            UnloadTarget::Kind(BrowserKind::Materials) => "materials",
            UnloadTarget::Kind(BrowserKind::Scripts) => "lua",
            UnloadTarget::Kind(BrowserKind::Audio) => "audio",
            UnloadTarget::Kind(BrowserKind::Files) => "files",
            UnloadTarget::Kind(BrowserKind::Adb) => "adb",
            UnloadTarget::Kind(BrowserKind::Textures) => "textures",
            UnloadTarget::Kind(_) => return,
        };
        match target {
            UnloadTarget::Game => {
                self.game_gate.invalidate();
                self.lang_gate.invalidate();
                if let Some(forge) = &mut self.forge {
                    forge.game = modforge_core::model::ModData::game();
                    forge.game_data_loaded = false;
                }
                for kind in [BrowserKind::Items, BrowserKind::Storm] {
                    if self.browser.kinds[kind].list.pointed == PageSource::BaseGame {
                        self.set_selected_item_for(kind, None);
                    }
                }
                self.detail_cache = None;
                self.relation_cache = None;
                self.filter_cache = None;
                self.bundle_cache = None;
                self.direct_bundle_cache = None;
                self.icon_cache.clear();
                self.items_generation += 1;
                if self.lang_source().is_none() {
                    self.set_lang_selected(None);
                }
                self.lang_cache = None;
                self.lang_filtered = None;
            }
            UnloadTarget::Mods => {
                if !self.unexported.is_empty() {
                    self.warn(
                        "Unload refused: a mod has unexported changes — export or discard them first"
                            .to_owned(),
                    );
                    return;
                }
                self.mods_gate.invalidate();
                if let Some(forge) = &mut self.forge {
                    forge.mods.clear();
                    forge.mods_loaded = false;
                }
                self.edit_mod = None;
                let scripts_was_mod = self.browser.kinds[BrowserKind::Scripts]
                    .list
                    .pointed
                    .mod_index()
                    .is_some();
                for (_, state) in self.browser.kinds.iter_mut() {
                    if state.list.pointed.mod_index().is_some() {
                        state.list.pointed = PageSource::BaseGame;
                        state.list.clear_selection();
                    }
                }
                // Snapshots whose selection was cleared above.
                for kind in [BrowserKind::Items, BrowserKind::Storm] {
                    if self.browser.kinds[kind].list.selection.is_none() {
                        self.set_selected_item_for(kind, None);
                    }
                }
                if self.browser.kinds[BrowserKind::Localization]
                    .list
                    .selection
                    .is_none()
                {
                    self.set_lang_selected(None);
                }
                if scripts_was_mod {
                    self.set_entity_selection(None);
                }
                self.detail_cache = None;
                self.relation_cache = None;
                self.filter_cache = None;
                self.bundle_cache = None;
                self.direct_bundle_cache = None;
                self.icon_cache.clear();
                self.items_generation += 1;
                self.lang_cache = None;
                self.lang_filtered = None;
            }
            UnloadTarget::Kind(BrowserKind::Materials) => {
                if self.materials.dirty || self.raw_dirty_for_kind(BrowserKind::Materials) {
                    self.warn("Unload refused: unsaved material edits".to_owned());
                    return;
                }
                self.materials.load_gate.invalidate();
                self.materials.entries.clear();
                self.clear_kind_selection(BrowserKind::Materials);
                self.materials.loaded_source = None;
                self.materials.filter_cache = None;
                self.materials.source_label.clear();
                self.materials.generation = self.materials.generation.wrapping_add(1);
            }
            UnloadTarget::Kind(BrowserKind::Adb) => {
                if self.adb.dirty || self.raw_dirty_for_kind(BrowserKind::Adb) {
                    self.warn("Unload refused: unsaved ADB edits".to_owned());
                    return;
                }
                self.adb.load_gate.invalidate();
                self.adb.entries.clear();
                self.clear_kind_selection(BrowserKind::Adb);
                self.adb.loaded_source = None;
                self.adb.filter_cache = None;
                self.adb.source_label.clear();
                self.adb.generation = self.adb.generation.wrapping_add(1);
            }
            UnloadTarget::Kind(BrowserKind::Audio) => {
                self.audio.load_gate.invalidate();
                self.stop_audio();
                self.audio.entries.clear();
                self.clear_kind_selection(BrowserKind::Audio);
                self.audio.loaded_source = None;
                self.audio.languages.clear();
                self.audio.language = None;
                self.audio.source_filter = modforge_core::audio::AudioSourceFilter::All;
                self.audio.length_ui = super::AudioLengthUi::default();
                self.audio.filter_cache = None;
                self.audio.reset_probe();
                self.audio.source_label.clear();
                self.audio.waveform = None;
            }
            UnloadTarget::Kind(kind @ (BrowserKind::Files | BrowserKind::Textures)) => {
                let target = if kind == BrowserKind::Textures {
                    FilesTarget::Textures
                } else {
                    FilesTarget::Shared
                };
                if self.files_state(target).dirty() {
                    self.warn("Unload refused: unsaved file edits".to_owned());
                    return;
                }
                let state = self.files_state_mut(target);
                state.load_gate.invalidate();
                state.entries.clear();
                state.detail = None;
                state.detail_pending = None;
                state.detail_entry = None;
                state.loaded_source = None;
                state.filter_cache = None;
                state.type_cache = None;
                state.texture_rows_cache = None;
                state.texture_total_cache = None;
                state.clone_set_cache = None;
                state.source_label.clear();
                self.clear_kind_selection(kind);
                if kind == BrowserKind::Textures {
                    self.browser.texture_preview = None;
                    self.browser.texture_pending = None;
                }
            }
            UnloadTarget::Kind(BrowserKind::Scripts) => {
                if self.scripts.dirty || self.raw_dirty_for_kind(BrowserKind::Scripts) {
                    self.warn("Unload refused: unsaved script edits".to_owned());
                    return;
                }
                self.scripts.load_gate.invalidate();
                self.scripts.entities_gate.invalidate();
                self.scripts.pending_after_load = None;
                self.scripts.loading_discard_text = None;
                self.scripts.scripts.clear();
                self.scripts.entities.clear();
                self.scripts.entities_loaded = false;
                self.set_entity_selection(None);
                self.scripts.filtered_cache = None;
                self.scripts.entities_filtered_cache = None;
                self.clear_kind_selection(BrowserKind::Scripts);
                self.scripts.text.clear();
                self.scripts.saved_text.clear();
                self.scripts.loaded_source = None;
                self.scripts.missing_refs.clear();
                self.scripts.missing_refs_joined.clear();
            }
            UnloadTarget::Kind(_) => return,
        }
        self.success(format!("Unloaded {label}"));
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
            .is_some_and(|f| self.settings.newly_enabled(&f.user_config, &["loadMods"]));
        // Browser-kind autoloads newly switched on load now
        // instead of next restart (same contract as mods).
        let autoload_newly_enabled = self
            .forge
            .as_ref()
            .is_some_and(|f| self.settings.newly_enabled(&f.user_config, AUTOLOAD_KEYS));
        let Some(forge) = self.forge.as_mut() else {
            return;
        };
        for field in [
            &mut self.settings.game_dir,
            &mut self.settings.user_name,
            &mut self.settings.nexus_mods_dir,
        ] {
            *field = field.trim().to_owned();
        }
        forge.user_config = self.settings.clone();
        let save_result = forge.save_user_config();
        self.ensure_ui_language(self.settings.language);
        self.set_lang_choice(self.settings.language);
        match save_result {
            Ok(()) => self.success_key("ui_settings_saved", &[]),
            Err(e) => self.error_core(&e),
        }
        if mods_newly_enabled && !game_dir_changed {
            self.enqueue_load(QueuedLoad::Mods);
        }
        if autoload_newly_enabled && !game_dir_changed {
            // Just switched on: load now instead of next restart.
            self.enqueue_load(QueuedLoad::StartupKinds);
        }
        if game_dir_changed || icons_changed {
            // loaded mods belong to the old install / icon set is
            // stale; reload everything (also clears the icon cache)
            self.enqueue_load(QueuedLoad::ReloadAll);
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
        // Enabled toggles from the key table; a dirty page is
        // left alone (its guard rides along per kind).
        let enabled = |key: &str| forge.user_config.bool_value(key) == Some(true);
        let (load_materials, load_audio, load_lua, load_files, load_textures, load_adb) = (
            enabled("loadMaterials") && !self.materials.dirty,
            enabled("loadAudio"),
            enabled("loadLua"),
            enabled("loadFiles") && !self.files.dirty(),
            enabled("loadTextures") && !self.textures.dirty(),
            enabled("loadAdb") && !self.adb.dirty,
        );
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            return;
        }
        let load_lua = load_lua && !self.scripts.dirty;
        if load_lua {
            // Base-game scripts, ready before the page is opened.
            // Collected inside the combined job below (was a
            // synchronous main-thread collect at startup).
            self.set_scripts_pointed(PageSource::BaseGame);
        }
        if !load_materials && !load_audio && !load_files && !load_textures && !load_adb && !load_lua
        {
            return;
        }
        let data = modforge_core::paths::data_dir(&game_dir);
        let label = format!("{game_dir}/Data");
        // One token per enabled kind; refused spawn restores all.
        let materials_gate =
            load_materials.then(|| self.materials.load_gate.begin(PageSource::BaseGame));
        let materials_token = materials_gate.as_ref().map(|(t, _)| t.clone());
        let files_gate = load_files.then(|| self.files.load_gate.begin(PageSource::BaseGame));
        let files_token = files_gate.as_ref().map(|(t, _)| t.clone());
        let textures_gate =
            load_textures.then(|| self.textures.load_gate.begin(PageSource::BaseGame));
        let textures_token = textures_gate.as_ref().map(|(t, _)| t.clone());
        let adb_gate = load_adb.then(|| self.adb.load_gate.begin(PageSource::BaseGame));
        let adb_token = adb_gate.as_ref().map(|(t, _)| t.clone());
        let audio_gate = load_audio.then(|| self.audio.load_gate.begin(PageSource::BaseGame));
        let audio_token = audio_gate.as_ref().map(|(t, _)| t.clone());
        let scripts_gate = load_lua.then(|| self.scripts.load_gate.begin(PageSource::BaseGame));
        let scripts_token = scripts_gate.as_ref().map(|(t, _)| t.clone());
        let collect = super::KindCollect {
            root: data,
            label,
            files: files_token,
            textures: textures_token,
            materials: materials_token,
            adb: adb_token,
            audio: audio_token,
            audio_game_dir: Some(std::path::PathBuf::from(&game_dir)),
            held: None,
            scripts: scripts_token.map(|token| {
                (
                    token,
                    std::path::PathBuf::from(&game_dir),
                    String::new(),
                    false,
                )
            }),
        };
        let spawned = self.spawn_job("ui_loading", move |tx| collect.run(&tx));
        if !spawned {
            if let Some((_, prev)) = materials_gate {
                self.materials.load_gate.restore_previous(prev);
            }
            if let Some((_, prev)) = files_gate {
                self.files.load_gate.restore_previous(prev);
            }
            if let Some((_, prev)) = textures_gate {
                self.textures.load_gate.restore_previous(prev);
            }
            if let Some((_, prev)) = adb_gate {
                self.adb.load_gate.restore_previous(prev);
            }
            if let Some((_, prev)) = audio_gate {
                self.audio.load_gate.restore_previous(prev);
            }
            if let Some((_, prev)) = scripts_gate {
                self.scripts.load_gate.restore_previous(prev);
            }
        }
    }

    /// Refresh all / game-data Load now / settings save with
    /// game-dir or icons changed: game data + mods computed on
    /// a worker from a cloned config and swapped into the live
    /// forge. The forge is never taken, so there is no splash
    /// lock — other pages stay usable, sidebar spinner only.
    pub(crate) fn reload_all(&mut self) {
        let Some(forge) = &self.forge else {
            return;
        };
        // Best-effort flush before reload; Settings save is the
        // user-visible path and reports its own errors.
        let _ = forge.save_user_config();
        let config = forge.user_config.clone();
        if config.game_dir.trim().is_empty() {
            return;
        }
        let old = self.mod_ids();
        let (game_token, game_prev) = self.game_gate.begin(config.game_dir.clone());
        let (mods_token, mods_prev) = self.mods_gate.begin(config.game_dir.clone());
        if !self.spawn_job("ui_loading", move |tx| {
            let data = modforge_core::services::Forge::load_game_data_snapshot(&config);
            let mods = modforge_core::services::Forge::scan_mods_snapshot(&config);
            let _ = tx.send(JobMsg::ReloadedAll(
                game_token,
                mods_token,
                Box::new(data),
                mods,
                old,
            ));
        }) {
            self.game_gate.restore_previous(game_prev);
            self.mods_gate.restore_previous(mods_prev);
            self.pending_reload_all = true;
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
        if !self.ensure_mod_loaded_sync(index) {
            return;
        }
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

    /// Explicit Blender add-on install (stage 3): folder
    /// picker seeded at the detected addons dir; a
    /// differing existing add-on errors by name instead
    /// of being silently replaced (CLI --overwrite is
    /// the deliberate replace path).
    fn install_blender_addon_clicked(&mut self) {
        let detected = modforge_core::model_compile::blender_addons_dirs()
            .into_iter()
            .next();
        let mut dialog = rfd::FileDialog::new();
        if let Some(dir) = &detected {
            dialog = dialog.set_directory(dir);
        }
        let Some(dir) = dialog.pick_folder() else {
            return;
        };
        match modforge_core::model_compile::install_blender_addon(&dir, false) {
            Ok(install) if install.already_current => {
                self.success(format!(
                    "Blender add-on already current: {}",
                    install.path.display()
                ));
            }
            Ok(install) => {
                self.success(format!(
                    "Installed {} — enable it in Blender Preferences > Add-ons",
                    install.path.display()
                ));
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Stage 3 compile: pick FBX/DAE, then the mod
    /// folder; rc runs bounded on a worker, loose files
    /// land under `<mod>/Data/Objects/…` for the normal
    /// export path. Existing loose outputs are refused
    /// (named) rather than overwritten from here.
    fn compile_model_clicked(&mut self) {
        let Some(source) = rfd::FileDialog::new()
            .add_filter("Blender model export", &["fbx", "dae"])
            .pick_file()
        else {
            return;
        };
        let Some(mod_dir) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let rc_setting = self.settings.rc_path.clone();
        let game_dir = (!self.settings.game_dir.trim().is_empty())
            .then(|| std::path::PathBuf::from(self.settings.game_dir.trim()));
        self.spawn_job("ui_model_compiling", move |tx| {
            use modforge_core::model_compile::{
                compile_model, discover_rc, CompileOptions, ModelManifest,
            };
            let result = (|| -> Result<String, String> {
                let rc = discover_rc(
                    &rc_setting,
                    &modforge_core::paths::config_dir(),
                    game_dir.as_deref(),
                )
                .map_err(|e| e.to_string())?;
                let sidecar = source
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."))
                    .join("modforge-model.json");
                let manifest = if sidecar.is_file() {
                    let bytes = std::fs::read(&sidecar)
                        .map_err(|e| format!("could not read {}: {e}", sidecar.display()))?;
                    Some(ModelManifest::parse(&bytes).map_err(|e| e.to_string())?)
                } else {
                    None
                };
                let report = compile_model(
                    &source,
                    manifest.as_ref(),
                    &mod_dir,
                    &CompileOptions::new(rc),
                )
                .map_err(|e| e.to_string())?;
                let mut msg = format!(
                    "Compiled {} loose file(s) into {}",
                    report.written.len(),
                    mod_dir.display()
                );
                for warning in &report.warnings {
                    msg.push_str("\nwarning: ");
                    msg.push_str(warning);
                }
                Ok(msg)
            })();
            let _ = tx.send(JobMsg::FileWritten(result));
        });
    }
}
