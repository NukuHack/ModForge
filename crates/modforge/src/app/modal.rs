//! Modal dialogs and confirm-action dispatch.

use super::{
    open_in_browser, App, BrowserKind, BundleIds, CloseState, ConfirmAction, GameRunningGate,
    JobMsg, ModCheckAction, Modal, NativeAction, PageSource, PendingDiscard, QueuedLoad, MUTED,
    SURFACE,
};

impl App {
    /// OK/Cancel (or Add/Cancel) row shared by every modal:
    /// Some(true) = confirm clicked, Some(false) = cancel.
    pub(super) fn modal_buttons(&self, ui: &mut egui::Ui, ok_label: &str) -> Option<bool> {
        ui.add_space(14.0);
        let mut clicked = None;
        ui.horizontal(|ui| {
            let ok = ui.button(ok_label).clicked();
            let cancel = ui.button(self.t("ui_cancel")).clicked();
            clicked = ok.then_some(true).or_else(|| cancel.then_some(false));
        });
        clicked
    }

    /// OK/Cancel row that runs `on_ok` and reports whether the
    /// modal should close (either button).
    pub(super) fn modal_action(
        &self,
        ui: &mut egui::Ui,
        ok_label: &str,
        on_ok: impl FnOnce(),
    ) -> bool {
        let clicked = self.modal_buttons(ui, ok_label);
        if clicked == Some(true) {
            on_ok();
        }
        clicked.is_some()
    }

    pub(super) fn modal_scroll(
        ui: &mut egui::Ui,
        id_salt: &'static str,
        max_height: f32,
        body: impl FnOnce(&mut egui::Ui),
    ) {
        egui::ScrollArea::vertical()
            .id_salt(id_salt)
            .auto_shrink([false, false])
            .max_height(max_height)
            .show(ui, body);
    }

    /// Mod picker ComboBox for the add-to-mod modals.
    pub(super) fn modal_mod_combo(
        &self,
        ui: &mut egui::Ui,
        id_salt: &'static str,
        selected: &mut usize,
    ) {
        let mods: &[modforge_core::model::ModData] =
            self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
        crate::pages::combo_value(
            ui,
            id_salt,
            &self.t("ui_mod"),
            mods.get(*selected).map_or("", |m| m.name.as_str()),
            selected,
            mods.iter().enumerate().map(|(i, m)| (i, m.name.as_str())),
        );
    }

    pub(super) fn modal_ui(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        let mut close = false;
        // Payloads move out of `modal` after the window closes;
        // cloning them on click would copy whole items/bundles.
        let mut confirmed = false;

        egui::Window::new("modal")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .frame(
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::same(18))
                    .stroke(egui::Stroke::new(1.0, MUTED)),
            )
            .show(ctx, |ui| {
                ui.set_width(460.0);
                match &mut modal {
                    Modal::Confirm {
                        title,
                        body,
                        action: _,
                    } => {
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        // Scrollable: the unsaved-changes body
                        // lists one exact reason per dirty
                        // source and can outgrow the window.
                        Self::modal_scroll(ui, "modal_confirm", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::Message { title, body } => {
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_message", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        ui.add_space(14.0);
                        if ui.button("OK").clicked() {
                            close = true;
                        }
                    }
                    Modal::ModCheck {
                        title,
                        body,
                        offer,
                        action,
                    } => {
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        // Headings/labels resolved before the
                        // scroll closure borrows the offer.
                        let fix_heading = self.t("ui_ptf_fixable_entries");
                        let convert_heading = self.t("ui_ptf_convert_heading");
                        let drop_label = self.t("ui_ptf_convert_drop_removals");
                        Self::modal_scroll(ui, "modal_mod_check", 300.0, |ui| {
                            ui.label(body.as_str());
                            if let Some(offer) = offer {
                                if !offer.fix_entries.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(egui::RichText::new(&fix_heading).strong());
                                    for entry in &offer.fix_entries {
                                        ui.label(format!("• {entry}"));
                                    }
                                }
                                if let Some(convert) = &mut offer.convert {
                                    ui.add_space(8.0);
                                    ui.label(egui::RichText::new(&convert_heading).strong());
                                    for line in &convert.lines {
                                        ui.label(line.as_str());
                                    }
                                    ui.checkbox(&mut convert.drop_removals, &drop_label);
                                }
                            }
                        });
                        ui.add_space(14.0);
                        // One row, buttons only for offers that
                        // exist; the row shape is fixed for the
                        // life of the modal (no layout shift).
                        ui.horizontal(|ui| {
                            if let Some(offer) = offer {
                                if !offer.fix_entries.is_empty() {
                                    let label = self.tf(
                                        "ui_ptf_fix_button",
                                        &[&offer.fix_entries.len().to_string()],
                                    );
                                    if ui.button(label).clicked() {
                                        *action = ModCheckAction::Fix;
                                        confirmed = true;
                                        close = true;
                                    }
                                }
                                if let Some(convert) = &offer.convert {
                                    let label = self.tf(
                                        "ui_ptf_convert_button",
                                        &[&convert.actionable.to_string()],
                                    );
                                    if ui.button(label).clicked() {
                                        *action = ModCheckAction::Convert;
                                        confirmed = true;
                                        close = true;
                                    }
                                }
                            }
                            if ui.button(self.t("ui_close")).clicked() {
                                close = true;
                            }
                        });
                    }
                    Modal::AddToMod { selected, .. } => {
                        ui.heading(self.t("ui_add_to_mod_title"));
                        ui.label(self.t("ui_add_to_mod_prompt"));
                        ui.add_space(8.0);
                        self.modal_mod_combo(ui, "add_to_mod", selected);
                        let add_label = self.t("ui_add");
                        close = self.modal_action(ui, &add_label, || confirmed = true);
                    }
                    Modal::AddBundleToMod {
                        items,
                        selected,
                        ids,
                    } => {
                        ui.heading("Copy related items to mod");
                        for it in items.iter() {
                            ui.label(format!("{} · {}", it.entry.class, it.display_label()));
                        }
                        ui.add_space(8.0);
                        self.modal_mod_combo(ui, "add_bundle_to_mod", selected);
                        let mut assign_new = *ids == BundleIds::AssignNew;
                        if ui
                            .checkbox(&mut assign_new, "Assign new random ids (recommended)")
                            .changed()
                        {
                            *ids = if assign_new {
                                BundleIds::AssignNew
                            } else {
                                BundleIds::KeepOriginal
                            };
                        }
                        let add_label = self.t("ui_add");
                        close = self.modal_action(ui, &add_label, || confirmed = true);
                    }
                    Modal::RestoreMod { entries, selected } => {
                        ui.heading(self.t("ui_mod_restore"));
                        ui.label(self.t("ui_mod_restore_pick"));
                        ui.add_space(8.0);
                        let mut sel = *selected;
                        Self::modal_scroll(ui, "modal_restore", 240.0, |ui| {
                            for (i, entry) in entries.iter().enumerate() {
                                let name = entry
                                    .file_name()
                                    .map(|n| n.to_string_lossy())
                                    .unwrap_or_default();
                                ui.selectable_value(&mut sel, i, &*name);
                            }
                        });
                        *selected = sel;
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::Whitelist { entries } => {
                        ui.heading(self.t("ui_conflicts_whitelist"));
                        ui.label(self.t("ui_conflicts_whitelist_help"));
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_whitelist", 280.0, |ui| {
                            for (label, selected) in entries.iter_mut() {
                                ui.checkbox(selected, label.as_str());
                            }
                        });
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::UpdateAvailable(release) => {
                        ui.heading(self.t("ui_update_title"));
                        ui.add_space(8.0);
                        ui.label(self.tf(
                            "ui_update_available",
                            &[&release.tag, modforge_core::update::app_version()],
                        ));
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::ExportCheck {
                        mod_index: _,
                        body,
                        errors,
                        warnings,
                    } => {
                        let key = if *errors > 0 {
                            "ui_export_check_errors"
                        } else {
                            "ui_export_check_warnings"
                        };
                        let title = self.tf(key, &[&errors.to_string(), &warnings.to_string()]);
                        ui.heading(title.as_str());
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_about", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        close = self.modal_action(ui, "OK", || confirmed = true);
                    }
                    Modal::ExportPreview { mod_index: _, body } => {
                        ui.heading(self.t("ui_export_preview_title"));
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_export_preview", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        let ok = self.t("ui_export");
                        close = self.modal_action(ui, &ok, || confirmed = true);
                    }
                    Modal::ExportAsPreview { body, .. } => {
                        ui.heading(self.t("ui_mod_export_as"));
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_export_as_preview", 340.0, |ui| {
                            ui.label(body.as_str());
                        });
                        let ok = self.t("ui_mod_export_as");
                        close = self.modal_action(ui, &ok, || confirmed = true);
                    }
                    Modal::NativeMods { report, action } => {
                        ui.heading(self.t("ui_native_mods_title"));
                        ui.add_space(8.0);
                        ui.label(self.t("ui_native_mods_note"));
                        ui.add_space(8.0);
                        let disable_label = self.t("ui_native_disable");
                        let enable_label = self.t("ui_native_enable");
                        let ini_label = self.t("ui_native_edit_ini");
                        Self::modal_scroll(ui, "modal_native_mods", 320.0, |ui| {
                            if report.entries.is_empty() {
                                ui.label(self.t("ui_native_none"));
                            }
                            for entry in &report.entries {
                                ui.horizontal(|ui| {
                                    ui.label(format!(
                                        "{} [{}] {}",
                                        if entry.kind.loads() { "loads" } else { "inert" },
                                        entry.kind.name(),
                                        entry.rel
                                    ));
                                    use modforge_core::native_mod::NativeKind as K;
                                    let toggle = match entry.kind {
                                        K::Asi | K::KcsePlugin => {
                                            ui.button(&disable_label).clicked().then_some(false)
                                        }
                                        K::Disabled => {
                                            ui.button(&enable_label).clicked().then_some(true)
                                        }
                                        _ => None,
                                    };
                                    if let Some(enable) = toggle {
                                        *action = NativeAction::Toggle {
                                            path: entry.path.clone(),
                                            enable,
                                        };
                                        confirmed = true;
                                        close = true;
                                    }
                                    let ini = entry.ini.clone().or_else(|| {
                                        (entry.kind == K::IniConfig).then(|| entry.path.clone())
                                    });
                                    if let Some(ini) = ini
                                        && ui.button(&ini_label).clicked()
                                    {
                                        *action = NativeAction::EditIni(ini);
                                        confirmed = true;
                                        close = true;
                                    }
                                });
                            }
                            for note in &report.notes {
                                ui.add_space(4.0);
                                ui.label(note.as_str());
                            }
                            for warning in &report.warnings {
                                ui.add_space(4.0);
                                ui.label(format!("\u{26a0} {warning}"));
                            }
                        });
                        ui.add_space(14.0);
                        if ui.button(self.t("ui_close")).clicked() {
                            close = true;
                        }
                    }
                    Modal::NativeIni { path, text } => {
                        ui.heading(format!("INI — {}", path.display()));
                        ui.add_space(8.0);
                        ui.label(self.t("ui_native_ini_note"));
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_native_ini", 320.0, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(text)
                                    .desired_width(f32::INFINITY)
                                    .code_editor(),
                            );
                        });
                        let save_label = self.t("ui_settings_save");
                        close = self.modal_action(ui, &save_label, || confirmed = true);
                    }
                    Modal::LargeModLoad { body, .. } => {
                        ui.heading("Large mod");
                        ui.add_space(8.0);
                        Self::modal_scroll(ui, "modal_large_mod", 300.0, |ui| {
                            ui.label(body.as_str());
                        });
                        close = self.modal_action(ui, "I know what I'm doing", || {
                            confirmed = true;
                        });
                    }
                }
            });

        if !close {
            self.modal = Some(modal);
            return;
        }
        if !confirmed {
            self.clear_parked_pending();
            return;
        }
        match modal {
            Modal::Confirm { action, .. } => self.run_confirm(action),
            Modal::AddToMod { item, selected } => self.add_item_to_mod(&item, selected),
            Modal::AddBundleToMod {
                items,
                selected,
                ids,
            } => self.add_bundle_to_mod(&items, selected, ids),
            Modal::RestoreMod { entries, selected } => {
                if let Some(entry) = entries.get(selected) {
                    self.restore_mod(entry);
                }
            }
            Modal::Whitelist { entries } => {
                self.conflict_prefs.whitelist = entries
                    .into_iter()
                    .filter(|(_, s)| *s)
                    .map(|(l, _)| l)
                    .collect();
                if let Some(forge) = &self.forge {
                    let _ = self
                        .conflict_prefs
                        .save(&forge.config_dir.join("conflict-checker.properties"));
                }
                if let Some(scan) = self.conflict_scan.take() {
                    self.refresh_conflict_report(&scan);
                    self.conflict_scan = Some(scan);
                }
            }
            Modal::UpdateAvailable(release) => open_in_browser(&release.url),
            Modal::ExportCheck { mod_index, .. } | Modal::ExportPreview { mod_index, .. } => {
                // The preview body carries the incomplete-load
                // warning; confirming it is the confirmation.
                self.start_export(
                    mod_index,
                    GameRunningGate::Ask,
                    crate::app::IncompleteLoadGate::ConfirmedInPreview,
                );
            }
            Modal::ExportAsPreview {
                mod_index, dest, ..
            } => {
                self.start_export_as(
                    mod_index,
                    dest,
                    GameRunningGate::Ask,
                    crate::app::IncompleteLoadGate::ConfirmedInPreview,
                );
            }
            Modal::Message { .. } => {}
            Modal::NativeMods { action, .. } => match action {
                NativeAction::None => {}
                NativeAction::Toggle { path, enable } => {
                    match modforge_core::native_mod::plan_toggle(&path, enable) {
                        Ok((from, to)) => {
                            let title = self.t(if enable {
                                "ui_native_enable"
                            } else {
                                "ui_native_disable"
                            });
                            let body = format!(
                                "{} -> {}\n\n{}",
                                from.display(),
                                to.display(),
                                self.t("ui_native_toggle_note")
                            );
                            self.confirm(title, body, ConfirmAction::NativeToggle { path, enable });
                        }
                        Err(e) => self.error(e.to_string()),
                    }
                }
                NativeAction::EditIni(path) => match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        self.modal = Some(Modal::NativeIni { path, text });
                    }
                    Err(e) => self.error(format!("{}: {e}", path.display())),
                },
            },
            Modal::NativeIni { path, text } => {
                match modforge_core::native_mod::save_ini_text(&path, &text) {
                    Ok(backup) => {
                        self.success(format!("{} (backup {})", path.display(), backup.display()));
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            Modal::LargeModLoad { mods, action, .. } => {
                self.confirm_large_load(&mods, action);
            }
            Modal::ModCheck { offer, action, .. } => {
                if let Some(offer) = offer {
                    match action {
                        ModCheckAction::Fix => self.apply_ptf_fix_offer(offer.folder),
                        ModCheckAction::Convert => {
                            if let Some(convert) = offer.convert {
                                self.apply_ptf_convert_offer(
                                    offer.folder,
                                    convert.game_dir,
                                    convert.drop_removals,
                                );
                            }
                        }
                        ModCheckAction::None => {}
                    }
                }
            }
        }
    }

    /// Delete every entry inside `config_dir/<name>` (Trash or
    /// Backups), keeping the directory itself. Only ever called
    /// with those two fixed names from the confirm modal.
    pub(super) fn clear_config_subdir(&mut self, name: &'static str, done_key: &'static str) {
        // Trash/Backups can hold whole mod trees: recursive
        // delete on a worker, result via ClearConfigSubdirDone.
        let dir = self.forge().config_dir.join(name);
        self.spawn_job("ui_loading", move |tx| {
            let mut failed = 0usize;
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    if modforge_core::pak::delete_recursively(&entry.path()).is_err() {
                        failed += 1;
                    }
                }
            }
            let _ = tx.send(JobMsg::ClearConfigSubdirDone {
                name,
                done_key,
                failed,
            });
        });
    }

    pub(super) fn run_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::DeleteMod(index) => self.delete_mod(index),
            ConfirmAction::DeleteItem { mod_index, item } => {
                if !self.ensure_mod_loaded_sync(mod_index) {
                    return;
                }
                // Remove exactly one row: identity equality would
                // retain-delete every duplicate. Marking unexported
                // bumps the generation the filter caches key on.
                let removed = self
                    .forge
                    .as_mut()
                    .and_then(|f| f.mods.get_mut(mod_index))
                    .and_then(|m| {
                        let pos = m.items.iter().position(|i| i == &*item)?;
                        m.items.remove(pos);
                        Some(())
                    })
                    .is_some();
                if removed {
                    self.mark_unexported(mod_index);
                    self.clear_item_selection_matching(&item);
                    self.success_key("ui_item_deleted", &[&item.id]);
                } else {
                    self.error(format!("item {} no longer exists", item.id));
                }
            }
            ConfirmAction::DeleteStormRule(index) => {
                if let Some(editor) = &mut self.storm_editor
                    && index < editor.storm().rules.len()
                {
                    editor.storm_mut().rules.remove(index);
                    editor.dirty = true;
                    editor.selected = None;
                }
            }
            ConfirmAction::DiscardAndGo(page) => {
                self.discard_editor_sources();
                self.navigate(page);
            }
            ConfirmAction::EmptyTrash => self.clear_config_subdir("Trash", "ui_trash_emptied"),
            ConfirmAction::ClearBackups => {
                self.clear_config_subdir("Backups", "ui_backups_cleared");
            }
            ConfirmAction::DiscardPending => {
                // Run the pending action with guards bypassed,
                // WITHOUT pre-clearing dirty flags: each action
                // clears/replaces the state it overwrites only
                // when it actually succeeds (editor replaced,
                // script read, load landed matching the
                // confirmed fingerprint). A refused spawn or a
                // missing target leaves dirty work protected.
                self.discard_confirmed = true;
                match self.pending_discard.take() {
                    Some(PendingDiscard::OpenItemEditor(item, source)) => {
                        self.open_item_editor(item, source);
                    }
                    Some(PendingDiscard::OpenLangEditorItem(item)) => {
                        self.open_lang_editor_item(&item);
                    }
                    Some(PendingDiscard::OpenLangEditorStandalone(key, value)) => {
                        self.open_lang_editor_standalone(key, value);
                    }
                    Some(PendingDiscard::OpenSingleRawItem(item, source, occurrence)) => {
                        self.open_single_raw_item(item, source, occurrence);
                    }
                    Some(PendingDiscard::OpenSingleRawLang(key, value, language, source)) => {
                        self.open_single_raw_lang(key, value, language, source);
                    }
                    Some(PendingDiscard::OpenScript(index, expected)) => {
                        // Verify the clicked script is still at
                        // that index (a load may have landed
                        // behind the modal); dirty work stays
                        // protected on mismatch.
                        if self
                            .scripts
                            .scripts
                            .get(index)
                            .is_some_and(|script| script.inner == expected)
                        {
                            self.scripts_open(index);
                        } else {
                            self.error(format!("script list changed; {expected} not opened"));
                        }
                    }
                    Some(PendingDiscard::ReloadScripts) => {
                        let source = self.browser.kinds[BrowserKind::Scripts]
                            .list
                            .pointed
                            .clone();
                        self.enqueue_load(QueuedLoad::Kind {
                            kind: BrowserKind::Scripts,
                            source,
                            entities: false,
                            after: None,
                            discard_confirmed: true,
                        });
                    }
                    Some(PendingDiscard::OpenModEdit(index)) => {
                        self.open_mod_edit(index);
                    }
                    Some(PendingDiscard::OpenSettings) => {
                        self.open_settings();
                    }
                    Some(PendingDiscard::NewMod) => {
                        self.new_mod();
                    }
                    Some(PendingDiscard::LoadMaterials(path, _label)) => {
                        self.enqueue_load(QueuedLoad::kind(
                            BrowserKind::Materials,
                            PageSource::Custom(path),
                        ));
                    }
                    Some(PendingDiscard::LoadFiles(path, _label, _target, kind)) => {
                        self.enqueue_load(QueuedLoad::kind(kind, PageSource::Custom(path)));
                    }
                    Some(PendingDiscard::LoadAdb(path, _label)) => {
                        self.enqueue_load(QueuedLoad::kind(
                            BrowserKind::Adb,
                            PageSource::Custom(path),
                        ));
                    }
                    Some(PendingDiscard::OpenFile(index, target, kind, source, inner)) => {
                        if self
                            .files_state(target)
                            .entries
                            .get(index)
                            .is_some_and(|entry| {
                                entry.source.as_ref() == source && entry.inner == inner
                            })
                        {
                            self.open_file(target, kind, index);
                        } else {
                            self.error(format!("file list changed; {inner} not opened"));
                        }
                    }
                    None => {}
                }
                self.discard_confirmed = false;
            }
            ConfirmAction::OverwriteFile => self.run_pending_write(),
            ConfirmAction::OverwriteGlb => self.run_pending_model_export(),
            ConfirmAction::ReplaceTexture { reload_after } => {
                if let Some(plan) = self.pending_texture_replace.take() {
                    self.spawn_job("ui_loading", move |tx| {
                        let result = modforge_core::tex::replace::apply_replace(&plan)
                            .map(|outcome| {
                                let mut msg = format!(
                                    "Replaced {} ({} file(s) written",
                                    plan.dest_base.display(),
                                    outcome.written.len()
                                );
                                if !outcome.removed.is_empty() {
                                    use std::fmt::Write as _;
                                    let _ =
                                        write!(msg, ", {} stale removed", outcome.removed.len());
                                }
                                msg.push(')');
                                if let Some(dir) = &outcome.backup_dir {
                                    use std::fmt::Write as _;
                                    let _ =
                                        write!(msg, "; originals backed up in {}", dir.display());
                                }
                                msg
                            })
                            .map_err(|e| e.to_string());
                        let _ = tx.send(JobMsg::TextureReplaced(result, reload_after));
                    });
                }
            }
            ConfirmAction::ExportAnyway { index, incomplete } => {
                self.start_export(index, GameRunningGate::Confirmed, incomplete);
            }
            ConfirmAction::ExportAsAnyway {
                index,
                dest,
                incomplete,
            } => {
                self.start_export_as(index, dest, GameRunningGate::Confirmed, incomplete);
            }
            ConfirmAction::InstallAnyway(files) => {
                self.install_archives(files, GameRunningGate::Confirmed);
            }
            ConfirmAction::NativeToggle { path, enable } => {
                match modforge_core::native_mod::apply_toggle(&path, enable) {
                    Ok(to) => self.success(format!(
                        "{} {}",
                        if enable { "Enabled" } else { "Disabled" },
                        to.display()
                    )),
                    Err(e) => self.error(e.to_string()),
                }
            }
            ConfirmAction::HotPakPoint { ini, pak } => {
                match modforge_core::hotpak::point_paks(&ini, &pak) {
                    Ok((previous, backup)) => {
                        self.success_key("ui_hotpak_pointed", &[&pak.display().to_string()]);
                        if let Some(previous) = previous.filter(|v| !v.is_empty()) {
                            self.info_key("ui_hotpak_previous", &[&previous]);
                        }
                        if let Some(backup) = backup {
                            self.info(format!("Backup: {}", backup.display()));
                        }
                        // Refresh the cached detection so the
                        // Settings section shows the new value.
                        if !self.settings.game_dir.is_empty() {
                            self.hotpak_found = Some(modforge_core::hotpak::detect_hotpak(
                                std::path::Path::new(&self.settings.game_dir),
                            ));
                        }
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            ConfirmAction::QuitAnyway => {
                // ctx not available here; the Closing state is acted on
                // next frame in ui().
                self.close_state = CloseState::Closing;
            }
        }
    }
}
