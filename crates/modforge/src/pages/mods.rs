//! mods page.

use std::fmt::Write as _;

use super::{
    card, cfg, check_mod_items, danger_button, dropped_files, export_as_plan, export_mod_as,
    filled_frame, form_row, form_text_toggle, generate_mod_id, icon_small_button, is_user_mod,
    load_mod_metadata, load_prompt, manifest_lossy_warnings, mod_id_valid, mods_dir, muted_label,
    muted_small, open_in_file_manager, page_header, primary_button, search_field, section_label,
    text_buffer_ui, trash_list, trash_move, trash_restore, write_manifest, App, ConfirmAction,
    ConvertOffer, ExportOptions, GameRunningGate, IncompleteLoadGate, JobMsg, ModCheckOffer,
    ModData, ModForm, ModItem, Modal, Page, PathBuf, TextBuffer, SUCCESS, TITLEBAR, WARNING,
};

impl App {
    // ── Mods ──────────────────────────────────────────────────────────────

    /// Prefill the version-check input from Steam news,
    /// once, only when web access is enabled in Settings
    /// (the update-check toggle + env override gate it).
    /// Offline/unparseable leaves the input for typing.
    fn prefill_game_version(&mut self, ctx: &egui::Context) {
        if self.version_check_fetch_started {
            return;
        }
        self.version_check_fetch_started = true;
        let Some(config_dir) = self.forge.as_ref().map(|f| f.config_dir.clone()) else {
            return;
        };
        let state = config_dir.join("update-check.properties");
        if !modforge_core::update::web_enabled(&state) {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let version = modforge_core::update::fetch_latest_game_version();
            let _ = tx.send(JobMsg::LatestGameVersion(version));
            ctx.request_repaint();
        });
    }

    /// Check every loaded mod's declared supports versions
    /// against the typed game version; popup with the
    /// ok count, unsupported warnings and unparseable
    /// errors. Never blocks or edits anything.
    fn check_mod_versions(&mut self) {
        let Some(game) = modforge_core::mods::parse_game_version(&self.version_check_input) else {
            self.warn_key("ui_version_check_invalid", &[]);
            return;
        };
        if !self.forge().mods_loaded || self.forge().mods.is_empty() {
            self.warn_key("ui_version_check_none", &[]);
            return;
        }
        let version = self.version_check_input.trim().to_owned();
        let report = modforge_core::mods::check_mods_support(
            self.forge().mods.iter().map(|m| {
                (
                    m.title(),
                    m.id.as_str(),
                    m.supports_game_versions.as_slice(),
                )
            }),
            &game,
        );
        let mut body = self.tf(
            "ui_version_check_ok",
            &[&report.ok.len().to_string(), &version],
        );
        if !report.unsupported.is_empty() {
            body.push_str("\n\n");
            body.push_str(&self.tf("ui_version_check_unsupported", &[&version]));
            for (label, declared) in &report.unsupported {
                let _ = write!(body, "\n⚠ {label} — {declared}");
            }
        }
        if !report.unparseable.is_empty() {
            body.push_str("\n\n");
            body.push_str(&self.t("ui_version_check_unparseable"));
            for (label, declared) in &report.unparseable {
                let declared = if declared.is_empty() { "—" } else { declared };
                let _ = write!(body, "\n✕ {label} — {declared}");
            }
        }
        if !report.ok.is_empty() {
            body.push_str("\n\n");
            for label in &report.ok {
                let _ = writeln!(body, "✓ {label}");
            }
        }
        self.modal = Some(Modal::Message {
            title: self.t("ui_version_check_title"),
            body,
        });
    }

    pub(super) fn mods_page(&mut self, ui: &mut egui::Ui) {
        self.prefill_game_version(ui.ctx());
        // Title left; version check (small input + button)
        // pinned top-right on the same row.
        let mut check_clicked = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(self.t("ui_mods")).size(22.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                check_clicked = ui
                    .button(self.t("ui_check_versions"))
                    .on_hover_text(self.t("ui_version_check_hover"))
                    .clicked();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.version_check_input)
                        .desired_width(72.0)
                        .hint_text("1.5.6"),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    check_clicked = true;
                }
            });
        });
        ui.add_space(8.0);
        muted_label(ui, "Installed mods; select one to edit, export or merge.");
        ui.add_space(4.0);
        if check_clicked {
            self.check_mod_versions();
        }
        // drag & drop archives onto the page
        let dropped = dropped_files(ui);
        if !dropped.is_empty() {
            self.install_archives(dropped, GameRunningGate::Ask);
        }
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_mod_new")).clicked() {
                self.new_mod();
            }
            if ui.button(self.t("ui_mod_import")).clicked() {
                self.import_mod();
            }
            if ui.button(self.t("ui_mod_install")).clicked() {
                self.pick_and_install();
            }
            if ui.button(self.t("ui_mod_restore")).clicked() {
                self.restore_pick();
            }
            if ui
                .button(self.t("ui_native_mods_title"))
                .on_hover_text(self.t("ui_native_mods_note"))
                .clicked()
            {
                self.open_native_mods();
            }
            // Mods root derives from the configured game
            // directory (a mods-only workspace is its own
            // root); without one there is nothing to open.
            // The root itself resolves on click only:
            // mods_dir probes the filesystem, which does
            // not belong in every frame.
            let has_game_dir = !self.forge().user_config.game_dir.trim().is_empty();
            let open_mods_folder = ui
                .add_enabled(has_game_dir, egui::Button::new("Open mod folder"))
                .on_hover_text("Open the Mods folder in your file manager")
                .on_disabled_hover_text(self.t("ui_loadout_no_gamedir"));
            if open_mods_folder.clicked() {
                let root = mods_dir(&self.forge().user_config.game_dir);
                if root.is_dir() {
                    open_in_file_manager(&root);
                } else {
                    // Spawning the file manager at a missing
                    // path fails silently; say so instead.
                    self.warn(format!(
                        "Mods folder does not exist yet: {}",
                        root.display()
                    ));
                }
            }
        });
        ui.add_space(8.0);
        let hint = self.t("ui_search_all");
        search_field(ui, &mut self.mod_search, &hint, 280.0, Some("mod_search"));
        ui.add_space(8.0);
        let (unknown, editable_label, external_label, copy_label, edit_label) = (
            self.t("ui_unknown"),
            self.t("ui_editable"),
            self.t("ui_external"),
            self.t("ui_copy_id"),
            self.t("ui_edit_mod"),
        );
        // Indices only: cloning five strings per mod (and lowercasing
        // the search per mod) every frame was pure waste.
        let q = self.mod_search.trim();
        let user = &self.forge().user_config.user_name;
        // Alphabetical by name (folder-name fallback) at
        // the display layer too: mods pushed in memory
        // (new/imported/merged) bypass the sorted scan.
        let mut order: Vec<usize> = (0..self.forge().mods.len()).collect();
        order.sort_by_cached_key(|&i| {
            modforge_core::services::mod_name_sort_key(&self.forge().mods[i])
        });
        let mods: Vec<(usize, bool)> = order
            .into_iter()
            .map(|idx| (idx, &self.forge().mods[idx]))
            .filter(|(_, m)| {
                q.is_empty()
                    || modforge_core::util::contains_ignore_case(&m.name, q)
                    || modforge_core::util::contains_ignore_case(&m.id, q)
                    || modforge_core::util::contains_ignore_case(&m.author, q)
            })
            .map(|(idx, m)| {
                let author = if m.author.is_empty() {
                    unknown.as_str()
                } else {
                    m.author.as_str()
                };
                (idx, is_user_mod(author, user))
            })
            .collect();
        let mut open: Option<usize> = None;
        let mut copied_id: Option<String> = None;
        let mut load_clicked = false;
        card(ui, "", |ui| {
            if mods.is_empty() {
                if self.forge().mods_loaded {
                    muted_label(ui, self.t("ui_mods_not_Found"));
                } else {
                    // Not scanned yet (load-mods off): say so, and
                    // offer the deliberate load here in the list
                    // area, like the other pages.
                    let note = self.t("ui_mods_not_loaded");
                    let idle = self.t("ui_load_mods");
                    let label = self.queued_load_label(&crate::app::QueuedLoad::Mods, &idle);
                    if load_prompt(ui, &label, &note) {
                        load_clicked = true;
                    }
                }
            }
            for &(i, editable) in &mods {
                let m = &self.forge().mods[i];
                let (name, version, id) = (m.title(), &m.mod_version, &m.id);
                let author = if m.author.is_empty() {
                    unknown.as_str()
                } else {
                    m.author.as_str()
                };
                // No full-card click interact on top: it was
                // added after the buttons and stole their
                // clicks (Copy ID never fired). Double-click
                // lives on the name block; Open/Edit are
                // explicit and share the same open path.
                filled_frame(TITLEBAR, 8.0, (14, 10)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let name_resp = ui
                            .vertical(|ui| {
                                ui.label(egui::RichText::new(name).strong().size(16.0));
                                // All-kinds inventory: a
                                // script/adb-only mod is
                                // visibly non-empty even
                                // before its pools load.
                                if !m.content.is_empty() {
                                    muted_small(ui, m.content.summary());
                                }
                                muted_small(ui, format!("v{version} • {author}"));
                            })
                            .response
                            .interact(egui::Sense::click());
                        if name_resp.double_clicked() {
                            open = Some(i);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (text, color) = if editable {
                                (editable_label.as_str(), SUCCESS)
                            } else {
                                (external_label.as_str(), WARNING)
                            };
                            ui.colored_label(color, text);
                            if ui.button(edit_label.as_str()).clicked() {
                                open = Some(i);
                            }
                            if ui.button(copy_label.as_str()).clicked() {
                                ui.ctx().copy_text(id.clone());
                                copied_id = Some(id.clone());
                            }
                            // Right-to-left row: added last, so
                            // Open sits left of Copy ID. Same
                            // `open` path as Edit/double-click,
                            // discard guard included.
                            if ui
                                .button("Open")
                                .on_hover_text("Open this mod in the Mod Editor")
                                .clicked()
                            {
                                open = Some(i);
                            }
                        });
                    });
                });
                ui.add_space(6.0);
            }
        });
        if load_clicked && self.game_dir_or_warn().is_some() {
            // Queued scan; the count toast fires when it lands.
            self.enqueue_load(crate::app::QueuedLoad::Mods);
        }
        if let Some(id) = copied_id {
            self.success_key("ui_copied_id", &[&id]);
        }
        if let Some(i) = open {
            self.open_mod_edit(i);
        }
    }

    pub(crate) fn new_mod(&mut self) {
        if self.mod_form_dirty() && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::NewMod);
            return;
        }
        let forge = self.forge_mut();
        let id = generate_mod_id("new_mod", 8);
        let mut m = ModData::new(
            &id,
            "New Mod",
            "Your mod description",
            &forge.user_config.user_name,
            "1.0",
            &modforge_core::util::today(),
        );
        m.supports_game_versions = vec!["1.0".into(), "1.1".into(), "1.2".into()];
        forge.mods.push(m);
        let index = forge.mods.len() - 1;
        self.mark_unexported(index);
        self.open_mod_edit(index);
    }

    pub(super) fn import_mod(&mut self) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title(self.t("ui_select_mod_folder"))
            .pick_folder()
        else {
            return;
        };
        // Metadata-first like the scan: full load (and
        // its size guard) happens on the deliberate Load.
        let m = load_mod_metadata(&folder);
        for warning in &m.load_warnings {
            self.warn(warning.clone());
        }
        // PTF/framework check on the imported folder: exact
        // entries stay one click away (Mod Editor → Check
        // mod folder); the import itself only summarises,
        // and nothing is rewritten.
        if let Ok(report) = modforge_core::validate::validate_mod_folder(&folder) {
            let (errors, warnings, _) = report.counts();
            if errors + warnings > 0 {
                self.warn(format!(
                    "Mod check: {errors} error(s), {warnings} warning(s) in the imported folder — Mod Editor → Check mod folder shows the exact entries"
                ));
            }
            for dep in &report.frameworks {
                self.warn(format!("Depends on {}", dep.summary()));
            }
        }
        if self.forge().mods.iter().any(|x| x.id == m.id) {
            self.warn_key("ui_mod_already_exists", &[&m.id]);
        } else {
            let msg = self.tf("ui_mod_imported", &[&m.name]);
            let forge = self.forge_mut();
            forge.mods.push(m);
            let idx = forge.mods.len() - 1;
            self.mark_unexported(idx);
            self.success(msg);
        }
    }

    pub(super) fn pick_and_install(&mut self) {
        let start = self.forge().user_config.nexus_mods_dir.clone();
        let mut dialog = rfd::FileDialog::new()
            .set_title(self.t("ui_mod_install"))
            .add_filter("Mod archives", &["zip", "7z", "rar", "tar", "gz", "tgz"]);
        if !start.trim().is_empty() {
            dialog = dialog.set_directory(start);
        }
        if let Some(files) = dialog.pick_files() {
            self.install_archives(files, GameRunningGate::Ask);
        }
    }

    pub(crate) fn install_archives(&mut self, files: Vec<PathBuf>, gate: GameRunningGate) {
        if self.busy.is_some() {
            return;
        }
        if !self.game_running_gate(ConfirmAction::InstallAnyway(files.clone()), gate) {
            return;
        }
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        self.spawn_job("ui_loading", move |tx| {
            let mods = mods_dir(&game_dir);
            let mut placed = Vec::new();
            let mut errors = Vec::new();
            for file in files {
                // RAR extraction is native code: isolate it in a
                // child process so a crash/hang there cannot take
                // the GUI (and unsaved edits) down with it.
                let rar = std::env::current_exe().map_or(
                    modforge_core::archive::RarExtractor::InProcess,
                    modforge_core::archive::RarExtractor::Subprocess,
                );
                match modforge_core::archive::install_archive_with(&file, &mods, &rar) {
                    Ok(outcome) => {
                        errors.extend(outcome.warnings);
                        for name in outcome.placed {
                            if placed.contains(&name) {
                                errors.push(format!(
                                    "{name} was installed twice in this batch; the later archive replaced the earlier one"
                                ));
                            }
                            placed.push(name);
                        }
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }
            let _ = tx.send(JobMsg::Installed(placed, errors));
        });
    }

    /// Native (ASI/DLL) mods in the game folder: shallow
    /// scan of the loader/KCSE locations on the click
    /// (never at startup), list + rename toggle + INI
    /// edit in a modal. Nothing is executed.
    pub(super) fn open_native_mods(&mut self) {
        let game_dir = self.forge().user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            return;
        }
        let report = modforge_core::native_mod::scan_game_native(std::path::Path::new(&game_dir));
        self.modal = Some(Modal::NativeMods {
            report,
            action: crate::app::NativeAction::None,
        });
    }

    pub(super) fn restore_pick(&mut self) {
        let trash = self.forge().config_dir.join("Trash");
        let entries = trash_list(&trash);
        if entries.is_empty() {
            self.info_key("ui_mod_trash_empty", &[]);
        } else {
            self.modal = Some(Modal::RestoreMod {
                entries,
                selected: 0,
            });
        }
    }

    pub fn restore_mod(&mut self, entry: &std::path::Path) {
        if self.busy.is_some() {
            return;
        }
        // Worker thread, same cross-device copy reason as
        // delete_mod; rescan happens on completion in poll_jobs.
        let entry = entry.to_path_buf();
        let mods_root = mods_dir(&self.forge().user_config.game_dir);
        self.spawn_job("ui_loading", move |tx| {
            let result = trash_restore(&entry, &mods_root);
            let _ = tx.send(JobMsg::ModRestored(result));
        });
    }

    /// Mod form differs from the stored mod it was opened from.
    pub fn mod_form_dirty(&self) -> bool {
        self.edit_mod
            .and_then(|i| self.forge.as_ref()?.mods.get(i))
            .is_some_and(|m| !self.mod_form.matches(m))
    }

    /// Settings form differs from the saved config. (Before the
    /// forge loads there is nothing to compare; not dirty.)
    pub fn settings_dirty(&self) -> bool {
        self.forge
            .as_ref()
            .is_some_and(|f| f.user_config != self.settings)
    }

    /// Open Settings, resetting the form from config — guarded
    /// when that reset would discard unsaved settings edits.
    pub fn open_settings(&mut self) {
        // Already on Settings: clicking it again must not
        // reset unsaved settings edits.
        if self.page == Page::Settings && !self.discard_confirmed {
            return;
        }
        if self.settings_dirty() && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenSettings);
            return;
        }
        self.settings = self.forge().user_config.clone();
        self.navigate(Page::Settings);
    }

    pub fn open_mod_edit(&mut self, index: usize) {
        // Re-opening the mod already being edited navigates
        // without resetting the form (its edits are the
        // current version), instead of silently discarding.
        if self.edit_mod == Some(index) && !self.discard_confirmed {
            self.navigate(Page::ModEdit);
            return;
        }
        if self.mod_form_dirty() && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::OpenModEdit(index));
            return;
        }
        if let Some(m) = self.forge.as_ref().and_then(|f| f.mods.get(index)) {
            self.mod_form = ModForm::from_mod(m);
            self.edit_mod = Some(index);
            self.recent.push(&m.id);
            if let Some(forge) = &self.forge {
                let _ = self
                    .recent
                    .save(&forge.config_dir.join("recent-mods.properties"));
            }
            self.navigate(Page::ModEdit);
            // Pools load on a worker (queued behind any
            // running load); the form works meanwhile.
            if let Some(load) = self.mod_content_load(index) {
                self.enqueue_load(load);
            }
        }
    }

    pub(super) fn mod_edit_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_mod_editor"),
            "Edit mod metadata, items and export.",
        );
        let Some(index) = self.edit_mod else {
            ui.label(self.t("ui_no_item"));
            return;
        };
        if self.forge.as_ref().is_none_or(|f| index >= f.mods.len()) {
            ui.label(self.t("ui_no_item"));
            return;
        }
        // Form | Text toggle at the top, like the other
        // typed editors: text mode edits the whole
        // mod.manifest as XML (unknown elements/attrs
        // included, carried back into the form model on
        // every valid parse); switching back is blocked
        // while the text does not parse, with the error
        // shown inline and the text kept intact.
        // Switching modes alone never dirties: the seed
        // is the current form rendered, and dirty derives
        // from fields + unknown content vs the stored mod.
        let (form_label, text_label) = (self.t("ui_edit_form"), self.t("ui_edit_text"));
        if let Some(to_text) =
            form_text_toggle(ui, self.mod_form.text.is_some(), &form_label, &text_label)
        {
            if to_text {
                let text =
                    modforge_core::services::render_manifest(&self.mod_form.manifest_model());
                self.mod_form.text = Some(TextBuffer::new(text));
            } else if let Some(error) = self.mod_form.text_error().map(str::to_owned) {
                self.error(error);
            } else {
                self.mod_form.text = None;
            }
        }
        let lang = self.ui_language();
        let labels = [
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_id"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_name"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_author"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_version"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_creation"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_description"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_modifies_level"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_supported_versions"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_add_version"),
        ];
        let form = &mut self.mod_form;
        let mut text_changed = false;
        card(ui, "", |ui| {
            if let Some(buffer) = &mut form.text {
                text_changed =
                    text_buffer_ui(ui, buffer, ("mod_manifest_text", index), 28, "Manifest XML");
                return;
            }
            egui::Grid::new("mod_form")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    ui.label(labels[0].as_ref());
                    ui.horizontal(|ui| {
                        ui.text_edit_singleline(&mut form.id);
                        if ui
                            .button("Auto")
                            .on_hover_text("Normalized name from mod name")
                            .clicked()
                        {
                            form.id = modforge_core::mods::slugify(&form.name);
                        }
                    });
                    ui.end_row();
                    form_row(ui, labels[1].as_ref(), &mut form.name);
                    form_row(ui, labels[2].as_ref(), &mut form.author);
                    form_row(ui, labels[3].as_ref(), &mut form.version);
                    form_row(ui, labels[4].as_ref(), &mut form.created_on);
                    ui.label(labels[5].as_ref());
                    ui.text_edit_multiline(&mut form.description);
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut form.modifies_level, labels[6].as_ref());
                    ui.end_row();
                });
            ui.add_space(8.0);
            section_label(ui, labels[7].as_ref());
            let mut remove: Option<usize> = None;
            for (i, v) in form.supported.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(v);
                    if icon_small_button(ui, "✕", "Remove version") {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                form.supported.remove(i);
            }
            if ui.button(labels[8].as_ref()).clicked() {
                form.supported.push(String::new());
            }
        });
        if text_changed {
            self.mod_form.sync_from_text();
        }
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_mod(index);
            }
            if primary_button(ui, &crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_export")).clicked() {
                self.export_clicked(index);
            }
            if ui
                .button(crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_export_as"))
                .on_hover_text(
                    "Export into a chosen folder, copying loose/non-loadable files too; parsed content wins over loose files, collisions are preserved and warned about",
                )
                .clicked()
            {
                self.export_as_clicked(index);
            }
            if danger_button(ui, &crate::app::tr_of(self.ui.as_ref(), lang, "ui_mod_delete")).clicked() {
                let title = self.t("ui_confirm_delete");
                let body = self.tf("ui_delete_mod_confirm", &[&self.mod_form.name]);
                self.confirm(title, body, ConfirmAction::DeleteMod(index));
            }
            if ui
                .button("Check mod folder")
                .on_hover_text(
                    "Run the PTF/table checker (same as --validate) on this mod's folder on disk: exact entries, localisation keys, framework dependencies. Nothing is rewritten",
                )
                .clicked()
            {
                self.check_mod_folder(index);
            }
            if ui
                .button(self.t("ui_sound_pack_scaffold"))
                .on_hover_text(self.t("ui_sound_pack_scaffold_note"))
                .clicked()
            {
                self.scaffold_sound_pack(index);
            }
            if ui
                .button("Import table diff…")
                .on_hover_text(
                    "Diff modified full tables (folder of XML/paks) against the base game; keep changed rows",
                )
                .clicked()
            {
                self.import_table_diff(index);
            }
            if ui.button(self.t("ui_open_folder")).clicked() {
                let forge = self.forge();
                let folder = forge
                    .mods
                    .get(index)
                    .map(|m| m.folder_in(&forge.user_config.game_dir))
                    .unwrap_or_default();
                open_in_file_manager(&folder);
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    /// Explicit PTF/table check of the mod folder on disk
    /// (the `--validate` checker in the GUI): shows every
    /// finding with its exact loose/pak-entry location plus
    /// framework dependencies, and offers the PTF fix for
    /// the exact fixable entries — nothing is rewritten
    /// without that explicit confirm.
    /// Checks the folder the mod was loaded from when there
    /// is one (an imported mod's real files), else its
    /// installed folder.
    pub(super) fn check_mod_folder(&mut self, index: usize) {
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        let folder = m
            .source_folder
            .clone()
            .filter(|f| f.is_dir())
            .unwrap_or_else(|| m.folder_in(&forge.user_config.game_dir));
        let title = format!("Mod check — {}", m.title());
        let game_dir = forge.user_config.game_dir.clone();
        // Worker thread: the checker walks loose files, reads
        // pak central directories and decompresses table XML —
        // on the click it froze the frame for a large mod.
        self.spawn_job("ui_loading", move |tx| {
            let (body, offer) = match modforge_core::validate::validate_mod_folder(&folder) {
                Ok(report) => {
                    // Exact fixable entries ride along: the
                    // modal offers the fix, never applies it
                    // silently (same plan as --fix-ptf).
                    let fix_entries: Vec<String> =
                        modforge_core::ptf_fix::plan_ptf_fix(&folder)
                            .unwrap_or_default()
                            .iter()
                            .map(modforge_core::ptf_fix::PtfFixAction::describe)
                            .collect();
                    // PTF conversion dry-run against the
                    // configured game dir (same plan as
                    // --convert-ptf): exact tables, counts and
                    // kept-full reasons in the modal. A plan
                    // failure is named in the body only when
                    // the checker actually saw whole-table
                    // overrides to convert.
                    let mut body = report.to_text();
                    let convert = if game_dir.trim().is_empty() {
                        None
                    } else {
                        match modforge_core::ptf_convert::plan_convert_ptf(
                            &folder,
                            std::path::Path::new(&game_dir),
                            modforge_core::ptf_convert::RemovalPolicy::KeepFull,
                        ) {
                            Ok(plan) if !plan.tables.is_empty() => Some(ConvertOffer {
                                game_dir: game_dir.clone(),
                                lines: plan.describe_lines(),
                                actionable: plan.actionable(),
                                drop_removals: false,
                            }),
                            Ok(_) => None,
                            Err(e) => {
                                if report.findings.iter().any(|f| {
                                    f.kind
                                        == modforge_core::validate::FindingKind::VanillaTableOverride
                                }) {
                                    let _ = write!(
                                        body,
                                        "\nPTF conversion unavailable: {e}\n"
                                    );
                                }
                                None
                            }
                        }
                    };
                    let offer = (!fix_entries.is_empty() || convert.is_some()).then(|| {
                        ModCheckOffer {
                            folder: folder.clone(),
                            fix_entries,
                            convert,
                        }
                    });
                    (body, offer)
                }
                Err(e) => (
                    format!(
                        "Could not check {}: {e}\nExport the mod first, or import it from its folder.",
                        folder.display()
                    ),
                    None,
                ),
            };
            let _ = tx.send(JobMsg::ModCheckDone(title, body, offer));
        });
    }

    /// Create the Sound Framework pack scaffold in this
    /// mod's folder (explicit click; refuses overwrite).
    pub(super) fn scaffold_sound_pack(&mut self, index: usize) {
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        let folder = m
            .source_folder
            .clone()
            .filter(|f| f.is_dir())
            .unwrap_or_else(|| m.folder_in(&forge.user_config.game_dir));
        match modforge_core::framework_authoring::scaffold_sound_pack(&folder, &m.id) {
            Ok(dest) => self.success(format!("Created {}", dest.display())),
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Full form validation, duplicate id included: save and
    /// export both run this BEFORE applying the form, so a
    /// rejected form never mutates the stored mod (exporting
    /// with another mod's id used to apply first and then
    /// write into that mod's folder).
    pub(super) fn validate_mod_form(&mut self, index: usize) -> bool {
        // Invalid manifest text blocks save/export like
        // the other text editors: the form fields hold
        // the last valid parse, and writing those would
        // silently drop the text being fixed.
        if let Some(error) = self.mod_form.text_error().map(str::to_owned) {
            self.error(error);
            return false;
        }
        if self.mod_form.name.trim().is_empty() {
            self.error_key("ui_error_mod_name_required", &[]);
            return false;
        }
        if self.mod_form.version.trim().is_empty() {
            self.error_key("ui_error_mod_version_required", &[]);
            return false;
        }
        if !mod_id_valid(&self.mod_form.id) {
            let msg = self.tf("ui_modid_invalid", &[&self.mod_form.id]);
            self.error(msg);
            return false;
        }
        let mut broad_supported: Vec<String> = Vec::new();
        for v in &self.mod_form.supported {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            // KCD2 reads 1.* as any version and 1.5* as
            // 1.5.*: both save/export fine. Broad forms only
            // warn — they claim untested game versions and
            // might cause issues there; never block on them.
            match modforge_core::mods::classify_supports_version(v) {
                modforge_core::mods::SupportsVersion::Pinned => {}
                modforge_core::mods::SupportsVersion::Broad => {
                    broad_supported.push(v.to_owned());
                }
                modforge_core::mods::SupportsVersion::Invalid => {
                    self.error(format!(
                        "Invalid game version: {v} (expected e.g. 1.2, 1.2.* or 1.2*)"
                    ));
                    return false;
                }
            }
        }
        // Renaming/exporting onto another mod's id would
        // write into that mod's folder.
        if self.forge.as_ref().is_some_and(|f| {
            f.mods
                .iter()
                .enumerate()
                .any(|(i, m)| i != index && m.id == self.mod_form.id)
        }) {
            let msg = self.tf("ui_mod_already_exists", &[&self.mod_form.id]);
            self.error(msg);
            return false;
        }
        for v in broad_supported {
            self.warn(format!(
                "Supported version '{v}' claims every future game version and might cause issues on untested ones (saving anyway)"
            ));
        }
        // Digits in the modid: allowed (shipped mods use
        // them), only warn — never block saving/exporting.
        if modforge_core::mods::classify_mod_id(&self.mod_form.id)
            == modforge_core::mods::ModIdShape::Digits
        {
            self.warn(format!(
                "Mod id '{}' contains digits; lowercase letters and underscore are preferred (saving anyway)",
                self.mod_form.id
            ));
        }
        true
    }

    /// Apply the (validated) form to the stored mod, moving
    /// the unexported flag across an id rename so it cannot
    /// strand under the old id.
    pub(crate) fn apply_mod_form(&mut self, index: usize) {
        let Some(old_id) = self
            .forge
            .as_ref()
            .and_then(|f| f.mods.get(index))
            .map(|m| m.id.clone())
        else {
            return;
        };
        if let Some(slot) = self.forge.as_mut().and_then(|f| f.mods.get_mut(index)) {
            self.mod_form.apply(slot);
        }
        if old_id != self.mod_form.id && self.unexported.remove(&old_id).is_some() {
            self.mark_unexported(index);
        }
    }

    pub(crate) fn save_mod(&mut self, index: usize) -> bool {
        if !self.validate_mod_form(index) {
            return false;
        }
        if self.forge().user_config.game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            return false;
        }
        // Write from a candidate clone: the stored mod (and
        // the form's dirty state against it) only changes
        // once manifest + mod.cfg are actually on disk.
        let (ok, msg, lossy, eula_note) = {
            let forge = self.forge();
            let Some(mut candidate) = forge.mods.get(index).cloned() else {
                return false;
            };
            self.mod_form.apply(&mut candidate);
            // New mod = no manifest on disk yet: the one
            // moment modding_eula.txt copy-if-found runs
            // (existing mods are never touched).
            let folder_before = candidate.folder_in(&forge.user_config.game_dir);
            let is_new = !folder_before.join("mod.manifest").exists();
            let manifest_result = write_manifest(&forge.user_config.game_dir, &candidate);
            let manifest_ok = manifest_result.is_ok();
            let lossy = manifest_result.unwrap_or_default();
            let folder = candidate.folder_in(&forge.user_config.game_dir);
            let cfg_result = cfg::save_mod_config(&folder, &candidate.id, &candidate.config);
            let ok = manifest_ok && cfg_result.is_ok();
            let eula_note = if ok && is_new && forge.user_config.copy_modding_eula {
                use modforge_core::eula::{copy_eula_to_mod, EulaCopy};
                match copy_eula_to_mod(
                    &folder,
                    std::path::Path::new(&forge.user_config.game_dir),
                    &forge.config_dir,
                ) {
                    Ok(EulaCopy::Copied { source, dest }) => Some((
                        true,
                        format!(
                            "Copied modding_eula.txt from {} to {}",
                            source.display(),
                            dest.display()
                        ),
                    )),
                    Ok(EulaCopy::AlreadyIdentical { .. }) => None,
                    Ok(EulaCopy::SourceMissing) => Some((
                        false,
                        "modding_eula.txt not found in the game/tools install; new mod saved without it (requirement unproven — GUIDE Mods)".to_owned(),
                    )),
                    Err(e) => Some((false, e.to_string())),
                }
            } else {
                None
            };
            (
                ok,
                ok.then(|| self.tf("ui_manifest_saved", &[&candidate.name])),
                lossy,
                eula_note,
            )
        };
        if ok {
            self.apply_mod_form(index);
        }
        for warning in lossy {
            self.warn(warning);
        }
        if let Some((copied, note)) = eula_note {
            if copied {
                self.success(note);
            } else {
                self.warn(note);
            }
        }
        if let Some(msg) = msg {
            self.success(msg);
        } else {
            self.error_key("ui_manifest_save_failed", &[]);
        }
        ok
    }

    /// "Files that will change" text for the export preview:
    /// pak writes, stale prunes and the rollback backup root.
    fn export_plan_body(&self, index: usize) -> String {
        use std::fmt::Write as _;
        let Some(forge) = &self.forge else {
            return String::new();
        };
        let Some(m) = forge.mods.get(index) else {
            return String::new();
        };
        let plan =
            modforge_core::services::export_plan(m, &forge.user_config.game_dir, &forge.config_dir);
        let mut body = String::new();
        if m.skipped_pak_entries > 0 {
            let _ = writeln!(
                body,
                "⚠ Incomplete load: {} pak entr{} could not be read and were skipped. Exporting may prune the previously-good pak holding them. Confirm only if that loss is acceptable.",
                m.skipped_pak_entries,
                if m.skipped_pak_entries == 1 { "y" } else { "ies" }
            );
        }
        let manifest_warnings = manifest_lossy_warnings(&forge.user_config.game_dir, m);
        for warning in
            crate::app::dedupe_lines(plan.lossy_warnings.iter().chain(manifest_warnings.iter()))
        {
            let _ = writeln!(body, "⚠ {warning}");
        }
        if plan.writes.is_empty() {
            let _ = writeln!(body, "{}", self.t("ui_export_preview_none"));
        }
        for path in &plan.writes {
            let _ = writeln!(
                body,
                "{} {}",
                self.t("ui_export_preview_write"),
                path.display()
            );
        }
        for path in &plan.prunes {
            let _ = writeln!(
                body,
                "{} {}",
                self.t("ui_export_preview_prune"),
                path.display()
            );
        }
        let _ = write!(
            body,
            "{} {}",
            self.t("ui_export_preview_backup"),
            plan.backup_dir.display()
        );
        body
    }

    pub(crate) fn export_clicked(&mut self, index: usize) {
        // Validate (duplicate id included) before applying:
        // a rejected form must not mutate the stored mod.
        if !self.validate_mod_form(index) {
            return;
        }
        // Apply form so checks run on what will be exported
        // (Java checked the pre-edit state), and mark it
        // unexported: cancelling the preview must not leave
        // applied edits looking clean.
        self.apply_mod_form(index);
        self.mark_unexported(index);
        // Preview/checks read the pools: a metadata-only
        // mod full-loads first, preview continues on land.
        let id = self.forge().mods[index].id.clone();
        if self.forge().mods[index].is_metadata() {
            self.enqueue_load(crate::app::QueuedLoad::ModContent {
                id: id.clone(),
                then: Some(crate::app::PendingModAction::Export(id)),
            });
            return;
        }
        self.export_preview(index);
    }

    pub(crate) fn export_preview(&mut self, index: usize) {
        let findings = {
            let Some(forge) = self.forge.as_ref() else {
                return;
            };
            let Some(m) = forge.mods.get(index) else {
                return;
            };
            check_mod_items(m, &forge.user_config.game_dir)
        };
        if findings.is_empty() {
            let body = self.export_plan_body(index);
            self.modal = Some(Modal::ExportPreview {
                mod_index: index,
                body,
            });
        } else {
            let errors = findings
                .iter()
                .filter(|f| f.issue.severity == modforge_core::catalog::Severity::Error)
                .count();
            let warnings = findings.len() - errors;
            let mut body = String::new();
            for f in findings.iter().take(40) {
                if !body.is_empty() {
                    body.push('\n');
                }
                let mark = if f.issue.severity == modforge_core::catalog::Severity::Error {
                    "✖"
                } else {
                    "⚠"
                };
                use std::fmt::Write as _;
                let _ = write!(
                    body,
                    "{mark} {} {}",
                    f.item_id.as_deref().unwrap_or(""),
                    f.issue
                );
            }
            body.push_str("\n\n");
            body.push_str(&self.export_plan_body(index));
            self.modal = Some(Modal::ExportCheck {
                mod_index: index,
                body,
                errors,
                warnings,
            });
        }
    }

    /// Export as: pick a destination folder, preview the
    /// warnings (collisions, case-variant folders, loose
    /// files parsed content overrides), then export there.
    /// The installed mod is untouched.
    pub(crate) fn export_as_clicked(&mut self, index: usize) {
        if !self.validate_mod_form(index) {
            return;
        }
        self.apply_mod_form(index);
        self.mark_unexported(index);
        let id = self.forge().mods[index].id.clone();
        if self.forge().mods[index].is_metadata() {
            self.enqueue_load(crate::app::QueuedLoad::ModContent {
                id: id.clone(),
                then: Some(crate::app::PendingModAction::ExportAs(id)),
            });
            return;
        }
        self.export_as_preview(index);
    }

    pub(crate) fn export_as_preview(&mut self, index: usize) {
        let Some(dest) = rfd::FileDialog::new()
            .set_title(self.t("ui_mod_export_as"))
            .pick_folder()
        else {
            return;
        };
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        match export_as_plan(m, &forge.user_config.game_dir, &forge.config_dir, &dest) {
            Ok(plan) => {
                use std::fmt::Write as _;
                let mut body = format!("Destination: {}\n", dest.display());
                body.push_str(
                    "Same load+export pipeline, generated into the destination (not a tree copy); loose non-loadable files carry too, parsed items/localization/etc. win over loose files. Collisions are preserved, never silently overwritten.\n",
                );
                if m.skipped_pak_entries > 0 {
                    let _ = writeln!(
                        body,
                        "⚠ Incomplete load: {} pak entr{} could not be read and were skipped.",
                        m.skipped_pak_entries,
                        if m.skipped_pak_entries == 1 {
                            "y"
                        } else {
                            "ies"
                        }
                    );
                }
                for warning in
                    crate::app::dedupe_lines(plan.warnings.iter().chain(plan.lossy_warnings.iter()))
                {
                    let _ = writeln!(body, "⚠ {warning}");
                }
                for path in &plan.writes {
                    let _ = writeln!(
                        body,
                        "{} {}",
                        self.t("ui_export_preview_write"),
                        path.display()
                    );
                }
                self.modal = Some(Modal::ExportAsPreview {
                    mod_index: index,
                    dest,
                    body,
                });
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    pub fn start_export_as(
        &mut self,
        index: usize,
        dest: PathBuf,
        gate: GameRunningGate,
        incomplete: IncompleteLoadGate,
    ) {
        if self.busy.is_some() {
            return;
        }
        if !self.game_running_gate(
            ConfirmAction::ExportAsAnyway {
                index,
                dest: dest.clone(),
                incomplete,
            },
            gate,
        ) {
            return;
        }
        let forge = self.forge();
        let Some(m) = forge.mods.get(index).cloned() else {
            return;
        };
        if !mod_id_valid(&m.id) {
            let msg = self.tf("ui_modid_invalid", &[&m.id]);
            self.error(msg);
            return;
        }
        let config_dir = forge.config_dir.clone();
        let game_dir = forge.user_config.game_dir.clone();
        let pak_split_limit = forge.user_config.pak_split_limit_bytes();
        let loose_overrides_last = forge.user_config.loose_overrides_last;
        self.spawn_job("ui_loading", move |tx| {
            let outcome = export_mod_as(
                &m,
                &game_dir,
                &config_dir,
                &dest,
                ExportOptions {
                    allow_incomplete_load: incomplete == IncompleteLoadGate::ConfirmedInPreview,
                    single_data_pak: false,
                    pak_split_limit,
                    loose_overrides_last,
                },
            );
            let _ = tx.send(JobMsg::ExportedAs(m.id, dest, outcome));
        });
    }

    pub fn start_export(
        &mut self,
        index: usize,
        gate: GameRunningGate,
        incomplete: IncompleteLoadGate,
    ) {
        if self.busy.is_some() {
            return;
        }
        if !self.game_running_gate(ConfirmAction::ExportAnyway { index, incomplete }, gate) {
            return;
        }
        let forge = self.forge();
        let Some(mut m) = forge.mods.get(index).cloned() else {
            return;
        };
        // Last-line guards for non-form callers (merge,
        // preview confirm): never export an invalid id, and
        // never into another loaded mod's folder.
        if !mod_id_valid(&m.id) {
            let msg = self.tf("ui_modid_invalid", &[&m.id]);
            self.error(msg);
            return;
        }
        if forge
            .mods
            .iter()
            .enumerate()
            .any(|(i, other)| i != index && other.id == m.id)
        {
            let msg = self.tf("ui_mod_already_exists", &[&m.id]);
            self.error(msg);
            return;
        }
        let config_dir = forge.config_dir.clone();
        let pak_split_setting = forge.user_config.pak_split_limit_bytes();
        let loose_overrides_setting = forge.user_config.loose_overrides_last;
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        // Merge-mods hands over loose files (Data/, voiceovers) to copy first.
        let prefiles = if self
            .merge
            .pending_copies
            .as_ref()
            .is_some_and(|p| p.mod_id == m.id)
        {
            self.merge.pending_copies.take()
        } else {
            None
        };
        // Dirty-generation snapshot: edits landing while the
        // export runs keep the mod marked unexported.
        let snapshot = self.unexported_snapshot(&m.id);
        let single_data_pak = prefiles
            .as_ref()
            .is_some_and(|pending| pending.single_data_pak);
        // Merge single-pak export never splits (the two
        // contradict); a normal export follows the setting.
        let pak_split_limit = if single_data_pak {
            None
        } else {
            pak_split_setting
        };
        // A merge export uses the naming the merge was
        // built with; an ordinary export follows Settings.
        // Single-Data-pak never combines (export refuses).
        let loose_overrides_last = !single_data_pak
            && prefiles
                .as_ref()
                .map_or(loose_overrides_setting, |pending| {
                    pending.loose_overrides_last
                });
        let sink = self.begin_labelled_job(super::MergeJobKind::Export, 9);
        let spawned = self.spawn_job("ui_loading", move |tx| {
            // One core call owns manifest/config/packing/
            // version bump/post-merge check, so headless
            // --export produces exactly this output.
            let outcome = modforge_core::services::export_mod_full_progress(
                &mut m,
                &game_dir,
                &config_dir,
                ExportOptions {
                    allow_incomplete_load: incomplete == IncompleteLoadGate::ConfirmedInPreview,
                    single_data_pak,
                    pak_split_limit,
                    loose_overrides_last,
                },
                prefiles
                    .as_ref()
                    .map(|pending| modforge_core::services::MergePrefiles {
                        copies: &pending.copies,
                        provenance: &pending.provenance,
                    }),
                Some(&sink),
            );
            // Failure hands the merge prefiles back for the
            // retry; success consumes them.
            let returned = outcome.is_err().then_some(prefiles).flatten();
            let _ = tx.send(JobMsg::Exported(m.id, snapshot, outcome, returned));
        });
        if !spawned {
            self.merge.job = None;
        }
    }

    pub fn delete_mod(&mut self, index: usize) {
        if self.busy.is_some() {
            return;
        }
        let game_dir = self.forge().user_config.game_dir.clone();
        let Some((id, folder)) = self
            .forge()
            .mods
            .get(index)
            .map(|m| (m.id.clone(), m.folder_in(&game_dir)))
        else {
            return;
        };
        // Worker thread: trash_move is a rename on the same
        // device but a whole-mod copy_tree across devices (Trash
        // in the config dir, game on another drive is common on
        // Windows) — that must not stall the frame. Completion
        // (list removal, navigation) happens in poll_jobs.
        let forge = self.forge();
        let mods_root = mods_dir(&forge.user_config.game_dir);
        let trash_root = forge.config_dir.join("Trash");
        self.spawn_job("ui_loading", move |tx| {
            let result = folder
                .exists()
                .then(|| trash_move(&mods_root, &folder, &trash_root))
                .transpose();
            let _ = tx.send(JobMsg::ModTrashed { id, result });
        });
    }

    // ── Items ─────────────────────────────────────────────────────────────

    /// Returns true when an entry was clicked (picking
    /// "Base game" over a Custom source changes nothing in
    /// `value`, so callers need the click itself).
    pub fn mod_selector(
        &self,
        ui: &mut egui::Ui,
        id: &str,
        value: &mut Option<usize>,
        include_base: bool,
        custom_label: Option<&str>,
    ) -> bool {
        // Borrow names instead of cloning every mod name per frame.
        let mods: &[ModData] = self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
        super::mod_selector_ui(
            ui,
            mods,
            &super::ModSelectorLabels {
                mod_label: self.t("ui_mod"),
                base_game: self.t("ui_base_game"),
                not_found: self.t("ui_mods_not_Found"),
            },
            id,
            value,
            include_base,
            custom_label,
        )
    }

    pub fn source_data(&self, source: Option<usize>) -> &ModData {
        let forge = self.forge();
        match source {
            Some(i) => forge.mods.get(i).unwrap_or(&forge.game),
            None => &forge.game,
        }
    }

    pub fn source_items(&self, source: Option<usize>) -> &[ModItem] {
        &self.source_data(source).items
    }
}
