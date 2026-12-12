//! Page UIs: Home, Mods, Mod Edit, Items, Localization, Archive,
//! Image Convert, KCD Converter, Loadouts, Conflicts, Settings.

use crate::app::{
    open_in_file_manager, App, ConfirmAction, JobMsg, Modal, Page, ACCENT, DANGER, MUTED, SUCCESS,
    SURFACE, TEXT, TITLEBAR, WARNING,
};
use modforge_core::language::Language;
use modforge_core::model::{all_type_display_names, ModData, ModItem, LANG_ATTR_HINTS};
use modforge_core::mods::{
    author_name_problem, game_dir_problems, generate_mod_id, invalid_mod_ids, is_user_mod,
    mod_id_valid, starting_inventory_read, starting_inventory_write, trash_list, trash_move,
    trash_restore, write_mod_order, LOADOUT_SLOTS,
};
use modforge_core::paths::{mod_folder, mods_dir};
use modforge_core::services::{
    check_mod_items, export_mod, item_icon_rgba, load_mod, write_manifest,
};
use std::path::PathBuf;

#[derive(Default, Clone)]
pub struct ModForm {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub created_on: String,
    pub description: String,
    pub modifies_level: bool,
    pub supported: Vec<String>,
}

impl ModForm {
    fn from_mod(m: &ModData) -> Self {
        ModForm {
            id: m.id.clone(),
            name: m.name.clone(),
            author: m.author.clone(),
            version: m.mod_version.clone(),
            created_on: m.created_on.clone(),
            description: m.description.clone(),
            modifies_level: m.modifies_level,
            supported: m.supports_game_versions.clone(),
        }
    }
    fn apply(&self, m: &mut ModData) {
        m.id = self.id.clone();
        m.name = self.name.clone();
        m.author = self.author.clone();
        m.mod_version = self.version.clone();
        m.created_on = self.created_on.clone();
        m.description = self.description.clone();
        m.modifies_level = self.modifies_level;
        m.supports_game_versions = self
            .supported
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

#[derive(Default, Clone)]
pub struct SettingsForm {
    pub game_dir: String,
    pub user_name: String,
    pub nexus_dir: String,
    pub language: Language,
    pub auto_load: bool,
}

impl SettingsForm {
    pub fn from_config(c: &modforge_core::user_config::UserConfig) -> Self {
        SettingsForm {
            game_dir: c.game_dir.clone(),
            user_name: c.user_name.clone(),
            nexus_dir: c.nexus_mods_dir.clone(),
            language: c.language,
            auto_load: c.auto_load_game_data,
        }
    }
}

#[derive(Default, Clone)]
pub struct ArchiveState {
    pub compress: bool,
    pub input: String,
    pub output: String,
    pub done_output: Option<PathBuf>,
}

#[derive(Default, Clone)]
pub struct ConvertState {
    pub input: String,
    pub to_png: bool,
    pub done: bool,
}

pub fn header(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(22.0).strong().color(TEXT));
    ui.add_space(8.0);
}

pub fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            if !title.is_empty() {
                ui.label(egui::RichText::new(title).size(16.0).strong().color(ACCENT));
                ui.add_space(8.0);
            }
            body(ui);
        });
    ui.add_space(12.0);
}

pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).strong().color(TITLEBAR))
            .fill(ACCENT)
            .corner_radius(6.0),
    )
}

pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).strong().color(TITLEBAR))
            .fill(DANGER)
            .corner_radius(6.0),
    )
}

impl App {
    pub fn page_ui(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Home => self.home_page(ui),
            Page::Mods => self.mods_page(ui),
            Page::ModEdit => self.mod_edit_page(ui),
            Page::Items => self.items_page(ui),
            Page::ItemEdit => self.item_edit_page(ui),
            Page::Storm => self.storm_page(ui),
            Page::Lang => self.lang_page(ui),
            Page::LangEdit => self.lang_edit_page(ui),
            Page::Archive => self.archive_page(ui),
            Page::Convert => self.convert_page(ui),
            Page::KcdConverter => self.kcd_page(ui),
            Page::Loadouts => self.loadouts_page(ui),
            Page::Conflicts => self.conflicts_page(ui),
            Page::Settings => self.settings_page(ui),
        }
    }

    fn home_page(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(
                egui::RichText::new("ModForge")
                    .size(36.0)
                    .strong()
                    .color(ACCENT),
            );
            ui.label(egui::RichText::new(self.t("ui_app_subtitle")).color(MUTED));
            ui.add_space(24.0);
            if primary_button(ui, &self.t("ui_open_mods")).clicked() {
                self.navigate(Page::Mods);
            }
            if primary_button(ui, &self.t("ui_open_items")).clicked() {
                self.navigate(Page::Items);
            }
            if ui.button(self.t("ui_settings")).clicked() {
                self.settings =
                    SettingsForm::from_config(&self.forge.as_ref().unwrap().user_config);
                self.navigate(Page::Settings);
            }
            ui.add_space(12.0);
            if ui.button(self.t("ui_open_game_dir")).clicked() {
                let dir = self.forge.as_ref().unwrap().user_config.game_dir.clone();
                if dir.trim().is_empty() {
                    let msg = self.t("ui_loadout_no_gamedir");
                    self.warn(msg);
                } else {
                    open_in_file_manager(std::path::Path::new(&dir));
                }
            }
        });
    }

    // ── Mods ──────────────────────────────────────────────────────────────

    fn mods_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_mods"));
        // drag & drop archives onto the page
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.install_archives(dropped);
        }
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_mod_new")).clicked() {
                self.new_mod();
            }
            if ui.button(self.t("ui_refresh")).clicked() {
                if let Some(forge) = &mut self.forge {
                    forge.scan_mods();
                    let n = forge.mods.len();
                    let msg = self.tf("ui_mods_loaded_count", &[&n.to_string()]);
                    self.info(msg);
                }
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
        });
        ui.add_space(12.0);
        let user = self.forge.as_ref().unwrap().user_config.user_name.clone();
        let mods: Vec<(String, String, String, String)> = self
            .forge
            .as_ref()
            .unwrap()
            .mods
            .iter()
            .map(|m| {
                (
                    if m.name.is_empty() {
                        m.id.clone()
                    } else {
                        m.name.clone()
                    },
                    m.mod_version.clone(),
                    if m.author.is_empty() {
                        self.t("ui_unknown")
                    } else {
                        m.author.clone()
                    },
                    m.id.clone(),
                )
            })
            .collect();
        let mut open: Option<usize> = None;
        card(ui, "", |ui| {
            if mods.is_empty() {
                ui.label(egui::RichText::new(self.t("ui_mods_not_Found")).color(MUTED));
            }
            for (i, (name, version, author, _id)) in mods.iter().enumerate() {
                let editable = is_user_mod(author, &user);
                let resp = egui::Frame::new()
                    .fill(TITLEBAR)
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(name).strong().size(16.0));
                                ui.label(
                                    egui::RichText::new(format!("v{version} • {author}"))
                                        .color(MUTED)
                                        .size(12.0),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let (text, color) = if editable {
                                        (self.t("ui_editable"), SUCCESS)
                                    } else {
                                        (self.t("ui_external"), WARNING)
                                    };
                                    ui.label(egui::RichText::new(text).color(color));
                                },
                            );
                        });
                    })
                    .response;
                if resp.interact(egui::Sense::click()).double_clicked() {
                    open = Some(i);
                }
                ui.add_space(6.0);
            }
        });
        if let Some(i) = open {
            self.open_mod_edit(i);
        }
    }

    fn new_mod(&mut self) {
        let forge = self.forge.as_mut().unwrap();
        let id = generate_mod_id("new_mod", 8);
        let mut m = ModData::new(
            &id,
            "New Mod",
            "Your mod description",
            &forge.user_config.user_name.clone(),
            "1.0",
            &modforge_core::util::today(),
        );
        m.supports_game_versions = vec!["1.0".into(), "1.1".into(), "1.2".into()];
        forge.mods.push(m);
        let index = forge.mods.len() - 1;
        self.open_mod_edit(index);
    }

    fn import_mod(&mut self) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title(self.t("ui_select_mod_folder"))
            .pick_folder()
        else {
            return;
        };
        match load_mod(&folder) {
            Some(m) => {
                let forge = self.forge.as_mut().unwrap();
                if forge.mods.iter().any(|x| x.id == m.id) {
                    let msg = self.tf("ui_mod_already_exists", &[&m.id]);
                    self.warn(msg);
                } else {
                    let name = m.name.clone();
                    forge.mods.push(m);
                    let msg = self.tf("ui_mod_imported", &[&name]);
                    self.success(msg);
                }
            }
            None => {
                let msg = self.t("ui_import_failed_mod_null");
                self.warn(msg);
            }
        }
    }

    fn pick_and_install(&mut self) {
        let start = self
            .forge
            .as_ref()
            .unwrap()
            .user_config
            .nexus_mods_dir
            .clone();
        let mut dialog = rfd::FileDialog::new()
            .set_title(self.t("ui_mod_install"))
            .add_filter("Mod archives", &["zip", "7z", "rar", "tar", "gz", "tgz"]);
        if !start.trim().is_empty() {
            dialog = dialog.set_directory(start);
        }
        if let Some(files) = dialog.pick_files() {
            self.install_archives(files);
        }
    }

    fn install_archives(&mut self, files: Vec<PathBuf>) {
        let game_dir = self.forge.as_ref().unwrap().user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            let msg = self.t("ui_loadout_no_gamedir");
            self.warn(msg);
            return;
        }
        self.busy = Some(self.t("ui_loading"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mods = mods_dir(&game_dir);
            let mut placed = Vec::new();
            let mut errors = Vec::new();
            for file in files {
                match modforge_core::archive::install_archive(&file, &mods) {
                    Ok(names) => placed.extend(names),
                    Err(e) => errors.push(e.to_string()),
                }
            }
            let _ = tx.send(JobMsg::Installed(placed, errors));
        });
    }

    fn restore_pick(&mut self) {
        let trash = self.forge.as_ref().unwrap().config_dir.join("Trash");
        let entries = trash_list(&trash);
        if entries.is_empty() {
            let msg = self.t("ui_mod_trash_empty");
            self.info(msg);
        } else {
            self.modal = Some(Modal::RestoreMod {
                entries,
                selected: 0,
            });
        }
    }

    pub fn restore_mod(&mut self, entry: PathBuf) {
        let game_dir = self.forge.as_ref().unwrap().user_config.game_dir.clone();
        match trash_restore(&entry, &mods_dir(&game_dir)) {
            Ok(target) => {
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let msg = self.tf("ui_mod_restored", &[&name]);
                self.success(msg);
                if let Some(forge) = &mut self.forge {
                    forge.scan_mods();
                }
            }
            Err(e) => {
                let msg = self.tf("ui_mod_restore_failed", &[&e.to_string()]);
                self.error(msg);
            }
        }
    }

    pub fn open_mod_edit(&mut self, index: usize) {
        if let Some(m) = self.forge.as_ref().and_then(|f| f.mods.get(index)) {
            self.mod_form = ModForm::from_mod(m);
            self.edit_mod = Some(index);
            self.navigate(Page::ModEdit);
        }
    }

    fn mod_edit_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_mod_editor"));
        let Some(index) = self.edit_mod else {
            ui.label(self.t("ui_no_item"));
            return;
        };
        if self.forge.as_ref().is_none_or(|f| index >= f.mods.len()) {
            ui.label(self.t("ui_no_item"));
            return;
        }
        let labels = [
            self.t("ui_mod_id"),
            self.t("ui_mod_name"),
            self.t("ui_mod_author"),
            self.t("ui_mod_version"),
            self.t("ui_mod_creation"),
            self.t("ui_mod_description"),
            self.t("ui_mod_modifies_level"),
            self.t("ui_mod_supported_versions"),
            self.t("ui_add_version"),
        ];
        let form = &mut self.mod_form;
        card(ui, "", |ui| {
            egui::Grid::new("mod_form")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    ui.label(&labels[0]);
                    ui.text_edit_singleline(&mut form.id);
                    ui.end_row();
                    ui.label(&labels[1]);
                    ui.text_edit_singleline(&mut form.name);
                    ui.end_row();
                    ui.label(&labels[2]);
                    ui.text_edit_singleline(&mut form.author);
                    ui.end_row();
                    ui.label(&labels[3]);
                    ui.text_edit_singleline(&mut form.version);
                    ui.end_row();
                    ui.label(&labels[4]);
                    ui.text_edit_singleline(&mut form.created_on);
                    ui.end_row();
                    ui.label(&labels[5]);
                    ui.text_edit_multiline(&mut form.description);
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut form.modifies_level, &labels[6]);
                    ui.end_row();
                });
            ui.add_space(8.0);
            ui.label(egui::RichText::new(&labels[7]).strong().color(ACCENT));
            let mut remove: Option<usize> = None;
            for (i, v) in form.supported.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(v);
                    if ui.button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                form.supported.remove(i);
            }
            if ui.button(&labels[8]).clicked() {
                form.supported.push(String::new());
            }
        });
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_mod(index);
            }
            if primary_button(ui, &self.t("ui_mod_export")).clicked() {
                self.export_clicked(index);
            }
            if danger_button(ui, &self.t("ui_mod_delete")).clicked() {
                let name = self.mod_form.name.clone();
                self.modal = Some(Modal::Confirm {
                    title: self.t("ui_confirm_delete"),
                    body: self.tf("ui_delete_mod_confirm", &[&name]),
                    action: ConfirmAction::DeleteMod(index),
                });
            }
            if ui.button(self.t("ui_open_folder")).clicked() {
                let forge = self.forge.as_ref().unwrap();
                let folder = mod_folder(&forge.user_config.game_dir, &forge.mods[index].id);
                open_in_file_manager(&folder);
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    fn validate_mod_form(&mut self) -> bool {
        if self.mod_form.name.trim().is_empty() {
            let msg = self.t("ui_error_mod_name_required");
            self.error(msg);
            return false;
        }
        if self.mod_form.version.trim().is_empty() {
            let msg = self.t("ui_error_mod_version_required");
            self.error(msg);
            return false;
        }
        if !mod_id_valid(&self.mod_form.id) {
            let msg = self.tf("ui_modid_invalid", &[&self.mod_form.id.clone()]);
            self.error(msg);
            return false;
        }
        true
    }

    fn save_mod(&mut self, index: usize) -> bool {
        if !self.validate_mod_form() {
            return false;
        }
        let form = self.mod_form.clone();
        let forge = self.forge.as_mut().unwrap();
        form.apply(&mut forge.mods[index]);
        let game_dir = forge.user_config.game_dir.clone();
        let m = forge.mods[index].clone();
        let ok = write_manifest(&game_dir, &m);
        let folder = mod_folder(&game_dir, &m.id);
        modforge_core::cfg::save_mod_config(&folder, &m.id, &m.config);
        if ok {
            let msg = self.tf("ui_manifest_saved", &[&m.name]);
            self.success(msg);
        } else {
            let msg = self.t("ui_manifest_save_failed");
            self.error(msg);
        }
        ok
    }

    fn export_clicked(&mut self, index: usize) {
        if !mod_id_valid(&self.mod_form.id) {
            let msg = self.tf("ui_modid_invalid", &[&self.mod_form.id.clone()]);
            self.error(msg);
            return;
        }
        // apply form first so checks run on what will be exported
        // (Java checked the pre-edit state)
        let form = self.mod_form.clone();
        let forge = self.forge.as_mut().unwrap();
        form.apply(&mut forge.mods[index]);
        let game_dir = forge.user_config.game_dir.clone();
        let findings = check_mod_items(&forge.mods[index], &game_dir);
        if findings.is_empty() {
            self.start_export(index);
        } else {
            let errors = findings
                .iter()
                .filter(|f| f.issue.severity == modforge_core::catalog::Severity::Error)
                .count();
            let warnings = findings.len() - errors;
            let body = findings
                .iter()
                .take(40)
                .map(|f| {
                    let mark = if f.issue.severity == modforge_core::catalog::Severity::Error {
                        "✖"
                    } else {
                        "⚠"
                    };
                    format!("{mark} {} {}", f.item_id, f.issue)
                })
                .collect::<Vec<_>>()
                .join("\n");
            self.modal = Some(Modal::ExportCheck {
                mod_index: index,
                body,
                errors,
                warnings,
            });
        }
    }

    pub fn start_export(&mut self, index: usize) {
        let forge = self.forge.as_ref().unwrap();
        let m = forge.mods[index].clone();
        let game_dir = forge.user_config.game_dir.clone();
        let config_dir = forge.config_dir.clone();
        // manifest first, like Java
        write_manifest(&game_dir, &m);
        modforge_core::cfg::save_mod_config(&mod_folder(&game_dir, &m.id), &m.id, &m.config);
        self.busy = Some(self.t("ui_loading"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            export_mod(&m, &game_dir, &config_dir);
            let _ = tx.send(JobMsg::Exported(m.id.clone()));
        });
    }

    pub fn delete_mod(&mut self, index: usize) {
        let forge = self.forge.as_ref().unwrap();
        let game_dir = forge.user_config.game_dir.clone();
        let config_dir = forge.config_dir.clone();
        let id = forge.mods[index].id.clone();
        let folder = mod_folder(&game_dir, &id);
        if folder.exists() {
            match trash_move(&mods_dir(&game_dir), &folder, &config_dir.join("Trash")) {
                Ok(target) => {
                    let msg = self.tf("ui_mod_trashed", &[&id, &target.display().to_string()]);
                    self.success(msg);
                }
                Err(e) => {
                    let msg = self.tf("ui_delete_failed", &[&e.to_string()]);
                    self.error(msg);
                    return;
                }
            }
        }
        self.forge.as_mut().unwrap().mods.remove(index);
        self.edit_mod = None;
        self.navigate(Page::Mods);
    }

    // ── Items ─────────────────────────────────────────────────────────────

    pub fn mod_selector(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        value: &mut Option<usize>,
        include_base: bool,
    ) {
        let names: Vec<String> = self
            .forge
            .as_ref()
            .map(|f| {
                f.mods
                    .iter()
                    .map(|m| {
                        if m.name.is_empty() {
                            m.id.clone()
                        } else {
                            m.name.clone()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let current = match value {
            None => self.t("ui_base_game"),
            Some(i) => names
                .get(*i)
                .cloned()
                .unwrap_or_else(|| self.t("ui_base_game")),
        };
        egui::ComboBox::from_id_salt(id)
            .selected_text(current)
            .show_ui(ui, |ui| {
                if include_base {
                    ui.selectable_value(value, None, self.t("ui_base_game"));
                }
                if names.is_empty() {
                    ui.label(self.t("ui_mods_not_Found"));
                }
                for (i, name) in names.iter().enumerate() {
                    ui.selectable_value(value, Some(i), name);
                }
            });
    }

    pub fn source_items(&self, source: Option<usize>) -> Vec<ModItem> {
        let forge = self.forge.as_ref().unwrap();
        let data = match source {
            None => &forge.game,
            Some(i) => match forge.mods.get(i) {
                Some(m) => m,
                None => &forge.game,
            },
        };
        data.items.clone()
    }

    fn items_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_items"));
        ui.horizontal(|ui| {
            ui.label(self.t("ui_mod"));
            let mut source = self.item_source;
            self.mod_selector(ui, "items_mod", &mut source, true);
            if source != self.item_source {
                self.item_source = source;
                self.selected_item = None;
            }
            ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("items_type")
                .selected_text(self.item_type_filter.clone())
                .show_ui(ui, |ui| {
                    for name in all_type_display_names() {
                        ui.selectable_value(&mut self.item_type_filter, name.clone(), name);
                    }
                });
            let hint = self.t("ui_search_all");
            ui.add(
                egui::TextEdit::singleline(&mut self.item_search)
                    .hint_text(hint)
                    .desired_width(260.0),
            );
        });
        ui.add_space(8.0);
        let items = self.filtered_items();
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                egui::ScrollArea::vertical()
                    .max_height(560.0)
                    .show(ui, |ui| {
                        if items.is_empty() {
                            ui.label(
                                egui::RichText::new(self.t("ui_no_items_to_display")).color(MUTED),
                            );
                        }
                        for item in items.iter().take(2000) {
                            let selected = self.selected_item.as_ref().is_some_and(|s| s == item);
                            let label = if item.id.chars().count() > 45 {
                                format!("{}…", item.id.chars().take(45).collect::<String>())
                            } else {
                                item.id.clone()
                            };
                            if ui.selectable_label(selected, label).clicked() {
                                self.selected_item = Some(item.clone());
                            }
                        }
                        if items.len() > 2000 {
                            ui.label(
                                egui::RichText::new(format!("… {} more", items.len() - 2000))
                                    .color(MUTED),
                            );
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                self.item_detail(ui);
            });
        });
    }

    fn filtered_items(&self) -> Vec<ModItem> {
        let mut items = self.source_items(self.item_source);
        if self.item_type_filter != "All Types" {
            items.retain(|i| i.entry.display_name() == self.item_type_filter);
        }
        if !self.item_search.trim().is_empty() {
            let needle = self.item_search.to_lowercase();
            items.retain(|i| i.id.to_lowercase().contains(&needle));
        }
        items.sort_by(|a, b| a.id.cmp(&b.id));
        items
    }

    fn item_detail(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.selected_item.clone() else {
            ui.label(egui::RichText::new(self.t("ui_select_item")).strong());
            ui.label(egui::RichText::new(self.t("ui_details_appear_here")).color(MUTED));
            return;
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&item.id).strong().size(16.0));
            ui.label(
                egui::RichText::new(item.entry.class)
                    .color(ACCENT)
                    .size(12.0),
            );
            if let Some(tex) = self.icon_texture(ui.ctx(), &item) {
                ui.image((tex.id(), egui::vec2(48.0, 48.0)));
            }
        });
        ui.label(
            egui::RichText::new(format!("{} {}", self.t("ui_path"), item.path))
                .color(MUTED)
                .size(12.0),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button(self.t("ui_copy_id")).clicked() {
                ui.ctx().copy_text(item.id.clone());
                let msg = self.tf("ui_copied_id", &[&item.id]);
                self.success(msg);
            }
            if ui.button(self.t("ui_copy_all_details")).clicked() {
                ui.ctx().copy_text(item.details());
                let msg = self.t("ui_copied_all_details");
                self.success(msg);
            }
            if ui.button(self.t("ui_edit_item")).clicked() {
                self.open_item_editor(item.clone(), self.item_source);
            }
            if ui.button(self.t("ui_add_to_mod")).clicked() {
                self.modal = Some(Modal::AddToMod {
                    item: Box::new(item.clone()),
                    selected: 0,
                });
            }
            if ui.button(self.t("ui_edit_lang")).clicked() {
                self.open_lang_editor_item(item.clone());
            }
            if ui.button(self.t("ui_starting_inventory_toggle")).clicked() {
                self.toggle_starting_inventory(&item);
            }
            if let Some(mod_index) = self.item_source {
                if danger_button(ui, "🗑").clicked() {
                    self.modal = Some(Modal::Confirm {
                        title: self.t("ui_delete_item_title"),
                        body: self.tf("ui_delete_item_confirm", &[&item.id]),
                        action: ConfirmAction::DeleteItem {
                            mod_index,
                            item: Box::new(item.clone()),
                        },
                    });
                }
            }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .max_height(460.0)
            .show(ui, |ui| {
                for attr in &item.attributes {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{}:", attr.name))
                                .color(ACCENT)
                                .size(13.0),
                        );
                        let value = attr.serialize();
                        let shown = if value.chars().count() > 300 {
                            format!("{}…", value.chars().take(300).collect::<String>())
                        } else {
                            value
                        };
                        ui.label(egui::RichText::new(shown).size(13.0));
                    });
                }
            });
    }

    fn icon_texture(&mut self, ctx: &egui::Context, item: &ModItem) -> Option<egui::TextureHandle> {
        let key = item.attr_string("icon_id")?;
        if let Some(tex) = self.icon_cache.get(&key) {
            return Some(tex.clone());
        }
        let forge = self.forge.as_ref()?;
        let mod_data = match self.item_source {
            Some(i) => forge.mods.get(i).unwrap_or(&forge.game),
            None => &forge.game,
        };
        let rgba = item_icon_rgba(item, mod_data, &forge.game)?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width as usize, rgba.height as usize],
            &rgba.pixels,
        );
        let tex = ctx.load_texture(format!("icon-{key}"), image, egui::TextureOptions::LINEAR);
        self.icon_cache.insert(key, tex.clone());
        Some(tex)
    }

    fn toggle_starting_inventory(&mut self, item: &ModItem) {
        let Some(mod_index) = self.item_source else {
            let msg = self.t("ui_starting_inventory_not_in_mod");
            self.warn(msg);
            return;
        };
        let forge = self.forge.as_ref().unwrap();
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            let msg = self.t("ui_starting_inventory_not_in_mod");
            self.warn(msg);
            return;
        }
        let Some(name) = item.attr_string("Name") else {
            let msg = self.t("ui_starting_inventory_not_in_mod");
            self.warn(msg);
            return;
        };
        let folder = mod_folder(&game_dir, &forge.mods[mod_index].id);
        let mut names = starting_inventory_read(&folder);
        let added = if names.contains(&name) {
            names.retain(|n| n != &name);
            false
        } else {
            names.push(name.clone());
            true
        };
        let _ = starting_inventory_write(&folder, &names);
        let key = if added {
            "ui_starting_inventory_added"
        } else {
            "ui_starting_inventory_removed"
        };
        let msg = self.tf(key, &[&name]);
        self.success(msg);
    }

    // ── Localization browser ──────────────────────────────────────────────

    fn lang_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_local_loaded"));
        ui.horizontal(|ui| {
            ui.label(self.t("ui_mod"));
            let mut source = self.lang_source;
            self.mod_selector(ui, "lang_mod", &mut source, true);
            self.lang_source = source;
            ui.label(self.t("ui_lang"));
            egui::ComboBox::from_id_salt("lang_choice")
                .selected_text(self.lang_choice.display_name())
                .show_ui(ui, |ui| {
                    for lang in Language::valid() {
                        ui.selectable_value(&mut self.lang_choice, lang, lang.display_name());
                    }
                });
            ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("lang_type")
                .selected_text(self.lang_type_filter.clone())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.lang_type_filter,
                        "All Attributes".to_string(),
                        "All Attributes",
                    );
                    ui.selectable_value(
                        &mut self.lang_type_filter,
                        "Only with Item".to_string(),
                        "Only with Item",
                    );
                    for hint in LANG_ATTR_HINTS {
                        ui.selectable_value(&mut self.lang_type_filter, hint.to_string(), *hint);
                    }
                });
            let hint = self.t("ui_search_keys_or_values");
            ui.add(
                egui::TextEdit::singleline(&mut self.lang_search)
                    .hint_text(hint)
                    .desired_width(240.0),
            );
        });
        ui.add_space(8.0);
        let entries = self.lang_entries();
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.55).max(320.0);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                egui::ScrollArea::vertical()
                    .max_height(560.0)
                    .show(ui, |ui| {
                        if entries.is_empty() {
                            let lang = self.lang_choice.display_name().to_string();
                            ui.label(
                                egui::RichText::new(self.tf("ui_no_localization_data", &[&lang]))
                                    .color(MUTED),
                            );
                        }
                        for (key, value, attr, item) in entries.iter().take(2000) {
                            let selected = self
                                .lang_selected
                                .as_ref()
                                .is_some_and(|(k, _, _, _)| k == key);
                            let mut label = key.clone();
                            if let Some(a) = attr {
                                label.push_str(&format!("  [{a}]"));
                            }
                            if let Some(it) = item {
                                label.push_str(&format!("  · {}", it.id));
                            }
                            if ui
                                .selectable_label(
                                    selected,
                                    egui::RichText::new(label).monospace().size(12.0),
                                )
                                .clicked()
                            {
                                self.lang_selected =
                                    Some((key.clone(), value.clone(), attr.clone(), item.clone()));
                            }
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                if let Some((key, value, attr, item)) = self.lang_selected.clone() {
                    ui.label(egui::RichText::new(&key).strong().monospace());
                    if let Some(a) = &attr {
                        ui.label(egui::RichText::new(a).color(ACCENT));
                    }
                    ui.add_space(6.0);
                    ui.label(&value);
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(self.t("ui_copy_key")).clicked() {
                            ui.ctx().copy_text(key.clone());
                            let msg = self.tf("ui_copied_key", &[&key]);
                            self.success(msg);
                        }
                        if ui.button(self.t("ui_copy_value")).clicked() {
                            ui.ctx().copy_text(value.clone());
                            let msg = self.t("ui_copied_value");
                            self.success(msg);
                        }
                        if ui.button(self.t("ui_edit_lang")).clicked() {
                            match &item {
                                Some(it) => self.open_lang_editor_item(it.clone()),
                                None => {
                                    self.open_lang_editor_standalone(key.clone(), value.clone())
                                }
                            }
                        }
                        if let Some(it) = &item {
                            if ui.button(self.t("ui_go_to_item_edit")).clicked() {
                                self.open_item_editor(it.clone(), self.lang_source);
                            }
                        }
                    });
                } else {
                    ui.label(egui::RichText::new(self.t("ui_select_entry")).color(MUTED));
                }
            });
        });
    }

    fn lang_entries(&self) -> Vec<(String, String, Option<String>, Option<ModItem>)> {
        let forge = self.forge.as_ref().unwrap();
        let data = match self.lang_source {
            None => &forge.game,
            Some(i) => forge.mods.get(i).unwrap_or(&forge.game),
        };
        let Some(map) = data.localizations.get(&self.lang_choice) else {
            return Vec::new();
        };
        // attach first item referencing each key
        let mut by_key: std::collections::HashMap<String, (String, ModItem)> =
            std::collections::HashMap::new();
        for item in &data.items {
            for attr in item.lang_attributes() {
                by_key
                    .entry(attr.serialize())
                    .or_insert_with(|| (attr.name.clone(), item.clone()));
            }
        }
        let needle = self.lang_search.to_lowercase();
        let mut out: Vec<(String, String, Option<String>, Option<ModItem>)> = map
            .iter()
            .filter(|(k, v)| {
                needle.is_empty()
                    || k.to_lowercase().contains(&needle)
                    || v.to_lowercase().contains(&needle)
            })
            .map(|(k, v)| {
                let (attr, item) = match by_key.get(k) {
                    Some((a, i)) => (Some(a.clone()), Some(i.clone())),
                    None => (None, None),
                };
                (k.clone(), v.clone(), attr, item)
            })
            .filter(|(_, _, attr, item)| match self.lang_type_filter.as_str() {
                "All Attributes" => true,
                "Only with Item" => item.is_some(),
                hint => attr.as_deref() == Some(hint),
            })
            .collect();
        out.sort_by(|a, b| (&a.2, &a.0).cmp(&(&b.2, &b.0)));
        out
    }

    // ── Archive ───────────────────────────────────────────────────────────

    fn archive_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_archive_title"));
        ui.label(egui::RichText::new(self.t("ui_archive_description")).color(MUTED));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .selectable_label(!self.archive.compress, self.t("ui_archive_mode_decompress"))
                .clicked()
                && self.archive.compress
            {
                self.archive = ArchiveState::default();
            }
            if ui
                .selectable_label(self.archive.compress, self.t("ui_archive_mode_compress"))
                .clicked()
                && !self.archive.compress
            {
                self.archive = ArchiveState {
                    compress: true,
                    ..Default::default()
                };
            }
        });
        ui.add_space(10.0);
        let compress = self.archive.compress;
        card(ui, "", |ui| {
            ui.label(if compress {
                self.t("ui_archive_input_hint_compress")
            } else {
                self.t("ui_archive_input_hint_decompress")
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&self.archive.input).monospace());
                if ui.button(self.t("ui_browse")).clicked() {
                    if compress {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.archive.input = p.display().to_string();
                        }
                    } else if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Archive", &["pak", "zip"])
                        .pick_file()
                    {
                        if modforge_core::pak::is_zip_like(&p) {
                            self.archive.input = p.display().to_string();
                        } else {
                            let msg =
                                self.tf("ui_archive_not_archive", &[&p.display().to_string()]);
                            self.warn(msg);
                        }
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(if compress {
                self.t("ui_archive_output_hint_compress")
            } else {
                self.t("ui_archive_output_hint_decompress")
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&self.archive.output).monospace());
                if ui.button(self.t("ui_browse")).clicked() {
                    if compress {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("PAK", &["pak", "zip"])
                            .save_file()
                        {
                            let mut path = p.display().to_string();
                            let lo = path.to_lowercase();
                            if !lo.ends_with(".pak") && !lo.ends_with(".zip") {
                                path.push_str(".pak");
                            }
                            self.archive.output = path;
                        }
                    } else if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.archive.output = p.display().to_string();
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            let ready = !self.archive.input.is_empty() && !self.archive.output.is_empty();
            if ui
                .add_enabled(
                    ready && self.busy.is_none(),
                    egui::Button::new(self.t("ui_go")),
                )
                .clicked()
            {
                self.run_archive();
            }
            if let Some(out) = &self.archive.done_output {
                if ui.button(self.t("ui_open_folder")).clicked() {
                    let dir = if out.is_dir() {
                        out.clone()
                    } else {
                        out.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                    };
                    open_in_file_manager(&dir);
                }
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    fn run_archive(&mut self) {
        let state = self.archive.clone();
        self.archive.done_output = Some(PathBuf::from(&state.output));
        self.busy = Some(self.t("ui_loading"));
        let tx = self.tx.clone();
        let success_text = self.tf(
            "ui_archive_success",
            &[if state.compress {
                "Compress"
            } else {
                "Decompress"
            }],
        );
        let fail_text = format!(
            "{}\n{}",
            self.t("ui_archive_failed"),
            self.t("ui_archive_failed_reason")
        );
        std::thread::spawn(move || {
            let input = PathBuf::from(&state.input);
            let output = PathBuf::from(&state.output);
            let result = if state.compress {
                modforge_core::pak::pack_folder(&input, &output, |_| true)
            } else {
                modforge_core::pak::unpack_archive(&input, &output, |_| true, true).map(|_| ())
            };
            let (text, ok) = match result {
                Ok(()) => (
                    format!("{success_text}\n{}\n→ {}", state.input, state.output),
                    true,
                ),
                Err(e) => (format!("{fail_text}\n{e}"), false),
            };
            let _ = tx.send(JobMsg::ArchiveDone(text, ok));
        });
    }

    // ── Image convert ─────────────────────────────────────────────────────

    fn convert_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_image_convert"));
        ui.label(egui::RichText::new(self.t("ui_image_instruction")).color(MUTED));
        ui.add_space(10.0);
        card(ui, "DDS ↔ PNG", |ui| {
            ui.horizontal(|ui| {
                if ui.button(self.t("ui_browse")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        self.convert.input = p.display().to_string();
                        self.convert.done = false;
                    }
                }
                if ui.button(self.t("ui_kcd_folder")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.convert.input = p.display().to_string();
                        self.convert.done = false;
                    }
                }
                ui.label(egui::RichText::new(&self.convert.input).monospace());
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.convert.to_png, true, "DDS → PNG");
                ui.selectable_value(&mut self.convert.to_png, false, "PNG → DDS");
            });
        });
        ui.horizontal(|ui| {
            let ready = !self.convert.input.is_empty();
            if ui
                .add_enabled(
                    ready && self.busy.is_none(),
                    egui::Button::new(self.t("ui_convert_images")),
                )
                .clicked()
            {
                let input = PathBuf::from(&self.convert.input);
                let to_png = self.convert.to_png;
                self.busy = Some(self.t("ui_loading"));
                let tx = self.tx.clone();
                let done = self.t("ui_conversion_complete");
                let failed = self.t("ui_conversion_failed");
                std::thread::spawn(move || {
                    match modforge_core::image::convert_images(&input, to_png) {
                        Ok(outputs) => {
                            let _ = tx.send(JobMsg::Converted(
                                format!("{done} {} file(s)", outputs.len()),
                                true,
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(JobMsg::Converted(format!("{failed}: {e}"), false));
                        }
                    }
                });
                self.convert.done = true;
            }
            if self.convert.done
                && !self.convert.input.is_empty()
                && ui.button(self.t("ui_open_folder")).clicked()
            {
                let p = PathBuf::from(&self.convert.input);
                let dir = if p.is_dir() {
                    p
                } else {
                    p.parent().map(|x| x.to_path_buf()).unwrap_or_default()
                };
                open_in_file_manager(&dir);
            }
            if ui.button(self.t("ui_back")).clicked() {
                self.navigate_back();
            }
        });
    }

    // ── KCD converter ─────────────────────────────────────────────────────

    fn kcd_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_kcd_title"));
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(first) = dropped.first() {
            self.kcd.input = first.display().to_string();
        }
        card(ui, "", |ui| {
            ui.label(self.t("ui_kcd_input_label"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.kcd.input).desired_width(520.0));
                if ui.button(self.t("ui_kcd_file")).clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("DDS", &["dds"])
                        .pick_file()
                    {
                        self.kcd.input = p.display().to_string();
                    }
                }
                if ui.button(self.t("ui_kcd_folder")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.kcd.input = p.display().to_string();
                    }
                }
            });
            ui.add_space(8.0);
            ui.label(self.t("ui_kcd_output_label"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.kcd.output).desired_width(520.0));
                if ui.button(self.t("ui_kcd_file")).clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("TIFF", &["tif", "tiff"])
                        .save_file()
                    {
                        self.kcd.output = p.display().to_string();
                    }
                }
                if ui.button(self.t("ui_kcd_folder")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.kcd.output = p.display().to_string();
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(self.t("ui_kcd_options"))
                    .strong()
                    .color(ACCENT),
            );
            let kcd_labels = [
                self.t("ui_kcd_save_raw"),
                self.t("ui_kcd_separate_gloss"),
                self.t("ui_kcd_delete_source"),
                self.t("ui_kcd_recursive"),
                self.t("ui_kcd_remember_paths"),
            ];
            for (flag, text) in [
                &mut self.kcd.save_raw,
                &mut self.kcd.separate_gloss,
                &mut self.kcd.delete_source,
                &mut self.kcd.recursive,
                &mut self.kcd.remember_paths,
            ]
            .into_iter()
            .zip(&kcd_labels)
            {
                ui.checkbox(flag, text);
            }
        });
        if ui
            .add_enabled(
                self.busy.is_none(),
                egui::Button::new(self.t("ui_kcd_convert")),
            )
            .clicked()
        {
            self.run_kcd_convert();
        }
        ui.add_space(10.0);
        card(ui, &self.t("ui_kcd_log"), |ui| {
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.kcd_log {
                        ui.label(egui::RichText::new(line).monospace().size(12.0));
                    }
                });
        });
    }

    fn run_kcd_convert(&mut self) {
        let prefs_path = self
            .forge
            .as_ref()
            .unwrap()
            .config_dir
            .join("kcd-converter.properties");
        let _ = self.kcd.save(&prefs_path);
        if self.kcd.input.trim().is_empty() || self.kcd.output.trim().is_empty() {
            let msg = self.t("ui_kcd_missing_paths");
            self.warn(msg);
            return;
        }
        let prefs = self.kcd.clone();
        self.kcd_log.clear();
        self.busy = Some(self.t("ui_loading"));
        let tx = self.tx.clone();
        let texts = (
            self.t("ui_kcd_log_starting"),
            self.tf("ui_kcd_log_input", &[&prefs.input]),
            self.tf("ui_kcd_log_output", &[&prefs.output]),
            self.t("ui_kcd_log_done"),
        );
        std::thread::spawn(move || {
            let mut log = vec![texts.0, texts.1, texts.2];
            let input = PathBuf::from(&prefs.input);
            let output = PathBuf::from(&prefs.output);
            let mut opts = modforge_tex::convert::Options {
                save_raw_dds: prefs.save_raw,
                separate_gloss: prefs.separate_gloss,
                delete_sources: prefs.delete_source,
                ..Default::default()
            };
            let result: Result<Vec<String>, String> = (|| {
                if input.is_dir() {
                    let results =
                        modforge_tex::convert::batch(&input, Some(&output), &opts, prefs.recursive)
                            .map_err(|e| e.to_string())?;
                    let mut lines = Vec::new();
                    let mut failed = 0;
                    for (file, r) in &results {
                        match r {
                            Ok(_) => lines.push(format!("ok    {}", file.display())),
                            Err(e) => {
                                failed += 1;
                                lines.push(format!("FAIL  {}: {e}", file.display()));
                            }
                        }
                    }
                    if failed > 0 {
                        return Err(format!("{failed} file(s) failed"));
                    }
                    Ok(lines)
                } else if input
                    .extension()
                    .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("dds"))
                {
                    if output
                        .extension()
                        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("tif"))
                    {
                        opts.output_file = Some(output.clone());
                    } else {
                        opts.output_dir = Some(output.clone());
                    }
                    let written =
                        modforge_tex::convert::convert(&input, &opts).map_err(|e| e.to_string())?;
                    Ok(written
                        .iter()
                        .map(|p| format!("wrote {}", p.display()))
                        .collect())
                } else {
                    Err(format!(
                        "Input path is not a .dds file or a directory: {}",
                        prefs.input
                    ))
                }
            })();
            let ok = result.is_ok();
            match result {
                Ok(lines) => {
                    log.extend(lines);
                    log.push(texts.3);
                }
                Err(e) => log.push(format!("ERROR: {e}")),
            }
            let _ = tx.send(JobMsg::KcdDone(log, ok));
        });
    }

    // ── Loadouts ──────────────────────────────────────────────────────────

    fn loadouts_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_loadouts"));
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("loadout_slot")
                .selected_text(self.loadout_slot.clone())
                .show_ui(ui, |ui| {
                    for slot in LOADOUT_SLOTS {
                        ui.selectable_value(&mut self.loadout_slot, slot.to_string(), slot);
                    }
                });
            if ui.button(self.t("ui_loadout_save")).clicked() {
                let path = self
                    .forge
                    .as_ref()
                    .unwrap()
                    .config_dir
                    .join("loadouts.properties");
                match self.loadouts.save(&path) {
                    Ok(()) => {
                        let msg = self.t("ui_loadout_saved");
                        self.success(msg);
                    }
                    Err(e) => {
                        let msg = self.tf("ui_loadout_save_failed", &[&e.to_string()]);
                        self.error(msg);
                    }
                }
            }
            if primary_button(ui, &self.t("ui_loadout_apply")).clicked() {
                self.apply_loadout();
            }
            if ui.button(self.t("ui_loadout_clear")).clicked() {
                let slot = self.loadout_slot.clone();
                let _ = self.loadouts.clear(&slot);
            }
        });
        ui.add_space(10.0);
        let slot = self.loadout_slot.clone();
        let active: Vec<String> = self
            .loadouts
            .get(&slot)
            .map(|s| s.to_vec())
            .unwrap_or_default();
        let all_mods: Vec<(String, String)> = self
            .forge
            .as_ref()
            .unwrap()
            .mods
            .iter()
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        let available: Vec<(String, String)> = all_mods
            .iter()
            .filter(|(id, _)| !active.contains(id))
            .cloned()
            .collect();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.label(
                    egui::RichText::new(self.t("ui_loadout_available"))
                        .strong()
                        .color(ACCENT),
                );
                egui::ScrollArea::vertical()
                    .max_height(340.0)
                    .id_salt("loadout_avail")
                    .show(ui, |ui| {
                        for (id, name) in &available {
                            let selected =
                                self.loadout_available_sel.as_deref() == Some(id.as_str());
                            let resp = ui.selectable_label(selected, format!("{name} ({id})"));
                            if resp.clicked() {
                                self.loadout_available_sel = Some(id.clone());
                            }
                            if resp.double_clicked() {
                                let _ = self.loadouts.add(&slot, id);
                            }
                        }
                    });
            });
            ui.vertical(|ui| {
                ui.add_space(40.0);
                if ui.button(self.t("ui_loadout_add")).clicked() {
                    if let Some(id) = self.loadout_available_sel.clone() {
                        let _ = self.loadouts.add(&slot, &id);
                    }
                }
                if ui.button(self.t("ui_loadout_remove")).clicked() {
                    if let Some(id) = self.loadout_active_sel.clone() {
                        let _ = self.loadouts.remove(&slot, &id);
                    }
                }
                if ui.button(self.t("ui_loadout_up")).clicked() {
                    if let Some(id) = self.loadout_active_sel.clone() {
                        let _ = self.loadouts.move_by(&slot, &id, -1);
                    }
                }
                if ui.button(self.t("ui_loadout_down")).clicked() {
                    if let Some(id) = self.loadout_active_sel.clone() {
                        let _ = self.loadouts.move_by(&slot, &id, 1);
                    }
                }
            });
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.label(
                    egui::RichText::new(self.t("ui_loadout_active"))
                        .strong()
                        .color(ACCENT),
                );
                egui::ScrollArea::vertical()
                    .max_height(340.0)
                    .id_salt("loadout_active")
                    .show(ui, |ui| {
                        for id in &active {
                            let name = all_mods
                                .iter()
                                .find(|(mid, _)| mid == id)
                                .map(|(_, n)| n.clone())
                                .unwrap_or_else(|| id.clone());
                            let selected = self.loadout_active_sel.as_deref() == Some(id.as_str());
                            let resp = ui.selectable_label(selected, format!("{name} ({id})"));
                            if resp.clicked() {
                                self.loadout_active_sel = Some(id.clone());
                            }
                            if resp.double_clicked() {
                                let _ = self.loadouts.remove(&slot, id);
                            }
                        }
                    });
            });
        });
        ui.add_space(10.0);
        card(ui, &self.t("ui_loadout_buffs"), |ui| {
            let sums = self.loadout_buff_sums(&active);
            if sums.is_empty() {
                ui.label(egui::RichText::new("—").color(MUTED));
            }
            for sum in sums {
                ui.label(
                    egui::RichText::new(format!(
                        "{}{}{}",
                        sum.key,
                        sum.operation,
                        modforge_core::util::format_double(sum.value)
                    ))
                    .monospace(),
                );
            }
        });
    }

    fn loadout_buff_sums(&self, active: &[String]) -> Vec<modforge_core::mods::BuffParamSum> {
        let forge = self.forge.as_ref().unwrap();
        let mut params = Vec::new();
        for id in active {
            if let Some(m) = forge.mods.iter().find(|m| &m.id == id) {
                for item in &m.items {
                    for attr in &item.attributes {
                        if let modforge_core::model::AttrValue::BuffParams(list) = &attr.value {
                            for p in list {
                                params.push((p.key.clone(), p.op, p.value));
                            }
                        }
                    }
                }
            }
        }
        modforge_core::mods::aggregate_buff_params(params)
    }

    fn apply_loadout(&mut self) {
        let forge = self.forge.as_ref().unwrap();
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            let msg = self.t("ui_loadout_no_gamedir");
            self.warn(msg);
            return;
        }
        let slot = self.loadout_slot.clone();
        let ids: Vec<String> = self
            .loadouts
            .get(&slot)
            .map(|s| s.to_vec())
            .unwrap_or_default();
        if ids.is_empty() {
            let msg = self.tf("ui_loadout_empty", &[&slot]);
            self.warn(msg);
            return;
        }
        let invalid = invalid_mod_ids(ids.iter().map(String::as_str));
        if !invalid.is_empty() {
            let msg = self.tf("ui_loadout_invalid_ids", &[&invalid.join(", ")]);
            self.warn(msg);
        }
        match write_mod_order(&mods_dir(&game_dir), &ids) {
            Ok(_) => {
                let msg = self.tf("ui_loadout_applied", &[&slot]);
                self.success(msg);
            }
            Err(e) => {
                let msg = self.tf("ui_loadout_apply_failed", &[&e.to_string()]);
                self.error(msg);
            }
        }
    }

    // ── Conflicts ─────────────────────────────────────────────────────────

    fn conflicts_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_conflicts"));
        ui.horizontal(|ui| {
            let lookup_label = self.t("ui_conflicts_lookup_names");
            ui.checkbox(&mut self.conflict_prefs.lookup_workshop_names, lookup_label);
            if primary_button(ui, &self.t("ui_conflicts_scan")).clicked() {
                self.start_conflict_scan();
            }
            let has_scan = self.conflict_scan.is_some();
            if ui
                .add_enabled(
                    has_scan,
                    egui::Button::new(self.t("ui_conflicts_whitelist")),
                )
                .clicked()
            {
                let mut labels: Vec<String> = self
                    .conflict_scan
                    .as_ref()
                    .map(|s| s.mod_labels.clone())
                    .unwrap_or_default();
                for l in &self.conflict_prefs.whitelist {
                    if !labels.contains(l) {
                        labels.push(l.clone());
                    }
                }
                labels.sort();
                let selected = labels
                    .iter()
                    .map(|l| self.conflict_prefs.whitelist.contains(l))
                    .collect();
                self.modal = Some(Modal::Whitelist { labels, selected });
            }
            if ui
                .add_enabled(has_scan, egui::Button::new(self.t("ui_conflicts_export")))
                .clicked()
            {
                self.export_conflict_report();
            }
        });
        ui.add_space(10.0);
        if let Some(report) = &self.conflict_report {
            ui.horizontal(|ui| {
                for (label, value) in [
                    (self.t("ui_conflicts_mods"), report.mods_scanned.to_string()),
                    (
                        self.t("ui_conflicts_found"),
                        format!("{} / {}", report.conflicting_mods, report.conflicting_files),
                    ),
                    (
                        self.t("ui_conflicts_hidden"),
                        report.hidden_files.to_string(),
                    ),
                ] {
                    card(ui, "", |ui| {
                        ui.label(egui::RichText::new(label).color(MUTED).size(12.0));
                        ui.label(egui::RichText::new(value).size(22.0).strong());
                    });
                }
            });
        }
        card(ui, "", |ui| {
            egui::ScrollArea::vertical()
                .max_height(480.0)
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(&self.conflict_text)
                            .monospace()
                            .size(12.0),
                    );
                });
        });
    }

    fn start_conflict_scan(&mut self) {
        let forge = self.forge.as_ref().unwrap();
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            let msg = self.t("ui_loadout_no_gamedir");
            self.warn(msg);
            return;
        }
        let _ = self
            .conflict_prefs
            .save(&forge.config_dir.join("conflict-checker.properties"));
        let lookup = self.conflict_prefs.lookup_workshop_names;
        let titles_path = forge.config_dir.join("workshop-titles.properties");
        self.busy = Some(self.t("ui_conflicts_scanning"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let game = PathBuf::from(&game_dir);
            let mut roots = vec![(mods_dir(&game_dir), modforge_core::conflicts::Source::Local)];
            if let Some(ws) = modforge_core::conflicts::workshop_dir(&game) {
                roots.push((ws, modforge_core::conflicts::Source::Workshop));
            }
            let titles = std::sync::Mutex::new(if lookup {
                modforge_core::conflicts::WorkshopTitles::with_http(titles_path)
            } else {
                modforge_core::conflicts::WorkshopTitles::load(titles_path)
            });
            let resolver =
                |source: modforge_core::conflicts::Source, folder: &str, dir: &std::path::Path| {
                    if let Some(name) = modforge_core::conflicts::manifest_name(dir) {
                        return name;
                    }
                    if source == modforge_core::conflicts::Source::Workshop {
                        if let Ok(mut t) = titles.lock() {
                            if let Some(title) = t.title(folder) {
                                return title;
                            }
                        }
                        return format!("Workshop {folder}");
                    }
                    folder.to_string()
                };
            let scan = modforge_core::conflicts::scan(&roots, &resolver);
            if let Ok(mut t) = titles.lock() {
                t.flush();
            }
            let _ = tx.send(JobMsg::ConflictScan(Box::new(scan)));
        });
    }

    fn export_conflict_report(&mut self) {
        let Some(report) = &self.conflict_report else {
            return;
        };
        let stamp = modforge_core::util::timestamp(false);
        let default_name = format!("KCD2_Conflicts_{stamp}.txt");
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("Text", &["txt"])
            .save_file()
        {
            let text = modforge_core::conflicts::report_now(report);
            match std::fs::write(&path, text) {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let msg = self.tf("ui_conflicts_exported", &[&name]);
                    self.success(msg);
                }
                Err(e) => self.error(e.to_string()),
            }
        }
    }

    // ── Settings ──────────────────────────────────────────────────────────

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_settings"));
        let (user_hint, auto_label, nexus_hint) = (
            self.t("ui_username_placeholder"),
            self.t("ui_load_game_data_startup"),
            self.t("ui_nexus_dir_placeholder"),
        );
        card(ui, "", |ui| {
            egui::Grid::new("settings_form")
                .num_columns(3)
                .spacing([12.0, 12.0])
                .show(ui, |ui| {
                    ui.label(self.t("ui_game_directory"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.game_dir)
                            .hint_text("e.g. C:/SteamLibrary/…/KingdomComeDeliverance2")
                            .desired_width(460.0),
                    );
                    if ui.button(self.t("ui_browse")).clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.settings.game_dir = p.display().to_string();
                            let problems = game_dir_problems(&self.settings.game_dir);
                            if let Some(first) = problems.first() {
                                let problem = self.t(first);
                                let msg = self.tf("ui_gamedir_invalid", &[&problem]);
                                self.error(msg);
                            } else {
                                let msg = self.t("ui_gamedir_set");
                                self.success(msg);
                            }
                        }
                    }
                    ui.end_row();
                    ui.label(self.t("ui_author_name"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.user_name)
                            .hint_text(&user_hint)
                            .desired_width(460.0),
                    );
                    ui.label("");
                    ui.end_row();
                    ui.label(self.t("ui_language"));
                    egui::ComboBox::from_id_salt("settings_lang")
                        .selected_text(self.settings.language.display_name())
                        .show_ui(ui, |ui| {
                            for lang in Language::valid() {
                                ui.selectable_value(
                                    &mut self.settings.language,
                                    lang,
                                    lang.display_name(),
                                );
                            }
                        });
                    ui.label("");
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.settings.auto_load, &auto_label);
                    ui.label("");
                    ui.end_row();
                    ui.label(self.t("ui_nexus_dir"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.nexus_dir)
                            .hint_text(&nexus_hint)
                            .desired_width(460.0),
                    );
                    if ui.button(self.t("ui_browse")).clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.settings.nexus_dir = p.display().to_string();
                        }
                    }
                    ui.end_row();
                });
        });
        ui.horizontal(|ui| {
            if primary_button(ui, &self.t("ui_settings_save")).clicked() {
                self.save_settings();
            }
            if ui.button(self.t("ui_refresh_all")).clicked() {
                self.reload_all();
            }
        });
    }

    fn save_settings(&mut self) {
        if let Some(problem) = author_name_problem(&self.settings.user_name) {
            let msg = self.t(&problem);
            self.error(msg);
            return;
        }
        let problems = game_dir_problems(&self.settings.game_dir);
        if !self.settings.game_dir.trim().is_empty() {
            if let Some(first) = problems.first() {
                let problem = self.t(first);
                let msg = self.tf("ui_gamedir_invalid", &[&problem]);
                self.error(msg);
                return;
            }
        }
        let forge = self.forge.as_mut().unwrap();
        forge.user_config.game_dir = self.settings.game_dir.trim().to_string();
        forge.user_config.user_name = self.settings.user_name.trim().to_string();
        forge.user_config.nexus_mods_dir = self.settings.nexus_dir.trim().to_string();
        forge.user_config.language = self.settings.language;
        forge.user_config.auto_load_game_data = self.settings.auto_load;
        forge.save_user_config();
        self.lang_choice = self.settings.language;
        let msg = self.t("ui_settings_saved");
        self.success(msg);
    }

    fn reload_all(&mut self) {
        // take the forge out, reload on a thread, swap back
        if let Some(mut forge) = self.forge.take() {
            self.busy = Some(self.t("ui_loading"));
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                forge.reload();
                let _ = tx.send(JobMsg::Reloaded(Box::new(forge)));
            });
        }
    }
}
