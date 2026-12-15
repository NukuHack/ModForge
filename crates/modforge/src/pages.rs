//! Page UIs: Home, Mods, Mod Edit, Items, Localization, Archive,
//! Image Convert, KCD Converter, Loadouts, Conflicts, Settings.

use crate::app::{
    open_in_file_manager, App, ConfirmAction, JobMsg, Modal, Page, ACCENT, DANGER, MUTED, SUCCESS,
    SURFACE, TEXT, TITLEBAR, WARNING,
};
use modforge_core::language::Language;
use modforge_core::model::{ItemEntry, ModData, ModItem, LANG_ATTR_HINTS};
use modforge_core::mods::{
    author_name_problem, bump_version, game_dir_problems, generate_mod_id, invalid_mod_ids,
    is_user_mod, mod_id_valid, pak_fingerprint, starting_inventory_read, starting_inventory_write,
    trash_list, trash_move, trash_restore, write_mod_order, LoadoutSlot,
};
use modforge_core::paths::{mod_folder, mods_dir};
use modforge_core::services::{
    check_mod_items, export_mod, item_icon_rgba, load_mod, write_manifest,
};
use std::fmt::Write as _;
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
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

#[derive(Default)]
pub struct AudioState {
    pub files: Vec<PathBuf>,
    pub dir: Option<PathBuf>,
    pub search: String,
    pub playing: Option<PathBuf>,
    pub stream: Option<rodio::OutputStream>,
    pub sink: Option<rodio::Sink>,
}

#[derive(Default)]
pub struct SkinState {
    pub input: String,
    pub output: String,
    pub groups: [bool; 8],
    pub current: Option<String>,
}

#[derive(Default)]
pub struct MergeState {
    pub sources: Vec<PathBuf>,
    pub plan: Option<modforge_core::pak::MergePlan>,
    pub choices: std::collections::HashMap<String, usize>,
    pub output: String,
}

#[derive(Default)]
pub struct ScriptsState {
    pub mod_index: Option<usize>,
    pub scripts: Vec<modforge_core::lua::LuaScript>,
    pub selected: Option<usize>,
    pub text: String,
    pub dirty: bool,
    pub search: String,
    /// Autocomplete popup state for the script editor.
    pub completion_selected: usize,
    pub completion_prefix: String,
    /// Editor cursor as a byte offset into `text`, from the last frame.
    pub editor_cursor: Option<usize>,
    pub editor_focused: bool,
    /// (cursor, prefix) the user dismissed with Esc; the popup stays
    /// hidden until either changes.
    pub completion_dismissed: Option<(usize, String)>,
    /// Entities (.ent) tab of the Scripts page.
    pub show_entities: bool,
    pub entities: Vec<modforge_core::entities::EntityDef>,
    pub entity_selected: Option<usize>,
    pub entity_name: String,
    pub entity_script: String,
    pub entity_invisible: bool,
    pub new_entity_name: String,
    pub new_entity_script: String,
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

pub fn primary_button_sized(ui: &mut egui::Ui, text: &str, size: egui::Vec2) -> egui::Response {
    ui.add_sized(
        size,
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
            Page::Audio => self.audio_page(ui),
            Page::Skin => self.skin_page(ui),
            Page::Merge => self.merge_page(ui),
            Page::Scripts => self.scripts_page(ui),
            Page::Config => self.config_page(ui),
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
            let btn = egui::vec2(320.0, 38.0);
            if primary_button_sized(ui, &self.t("ui_open_mods"), btn).clicked() {
                self.navigate(Page::Mods);
            }
            if primary_button_sized(ui, &self.t("ui_open_items"), btn).clicked() {
                self.navigate(Page::Items);
            }
            if ui
                .add_sized(btn, egui::Button::new(self.t("ui_settings")))
                .clicked()
            {
                self.settings =
                    SettingsForm::from_config(&self.forge.as_ref().unwrap().user_config);
                self.navigate(Page::Settings);
            }
            // recently opened mods (roadmap)
            let recent: Vec<(usize, String)> = self
                .recent
                .ids
                .iter()
                .filter_map(|id| {
                    self.forge
                        .as_ref()?
                        .mods
                        .iter()
                        .position(|m| &m.id == id)
                        .map(|i| {
                            let m = &self.forge.as_ref().unwrap().mods[i];
                            (
                                i,
                                if m.name.is_empty() {
                                    m.id.clone()
                                } else {
                                    m.name.clone()
                                },
                            )
                        })
                })
                .collect();
            if !recent.is_empty() {
                ui.add_space(16.0);
                ui.label(egui::RichText::new(self.t("ui_recent_mods")).color(MUTED));
                let mut open = None;
                for (i, name) in &recent {
                    if ui.add_sized(btn, egui::Button::new(name)).clicked() {
                        open = Some(*i);
                    }
                }
                if let Some(i) = open {
                    self.open_mod_edit(i);
                    return;
                }
            }
            ui.add_space(12.0);
            if ui
                .add_sized(btn, egui::Button::new("▶ Launch game (Steam)"))
                .clicked()
            {
                crate::app::open_in_browser("steam://rungameid/1771300");
            }
            if ui
                .add_sized(btn, egui::Button::new(self.t("ui_open_game_dir")))
                .clicked()
            {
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
                {
                    self.rescan_mods();
                    let n = self.forge.as_ref().map_or(0, |f| f.mods.len());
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
        ui.add_space(8.0);
        let hint = self.t("ui_search_all");
        ui.add(
            egui::TextEdit::singleline(&mut self.mod_search)
                .id_source("mod_search")
                .hint_text(hint)
                .desired_width(280.0),
        );
        ui.add_space(8.0);
        let user = self.forge.as_ref().unwrap().user_config.user_name.clone();
        let mods: Vec<(usize, String, String, String, String)> = self
            .forge
            .as_ref()
            .unwrap()
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                let q = self.mod_search.trim().to_lowercase();
                q.is_empty()
                    || m.name.to_lowercase().contains(&q)
                    || m.id.to_lowercase().contains(&q)
                    || m.author.to_lowercase().contains(&q)
            })
            .map(|(idx, m)| {
                let _ = idx;
                (
                    idx,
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
            for (i, name, version, author, id) in &mods {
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
                                    if ui.small_button(self.t("ui_copy_id")).clicked() {
                                        ui.ctx().copy_text(id.clone());
                                    }
                                },
                            );
                        });
                    })
                    .response;
                if resp.interact(egui::Sense::click()).double_clicked() {
                    open = Some(*i);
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
        self.mark_unexported(index);
        self.open_mod_edit(index);
    }

    fn import_mod(&mut self) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title(self.t("ui_select_mod_folder"))
            .pick_folder()
        else {
            return;
        };
        if let Some(m) = load_mod(&folder) {
            let forge = self.forge.as_mut().unwrap();
            if forge.mods.iter().any(|x| x.id == m.id) {
                let msg = self.tf("ui_mod_already_exists", &[&m.id]);
                self.warn(msg);
            } else {
                let name = m.name.clone();
                forge.mods.push(m);
                let idx = forge.mods.len() - 1;
                self.mark_unexported(idx);
                let msg = self.tf("ui_mod_imported", &[&name]);
                self.success(msg);
            }
        } else {
            let msg = self.t("ui_import_failed_mod_null");
            self.warn(msg);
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
        if self.busy.is_some() {
            return;
        }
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
                    Ok(names) => {
                        for name in &names {
                            let _ = modforge_core::mods::enable_in_mod_order(&mods, name);
                        }
                        placed.extend(names);
                    }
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

    pub fn restore_mod(&mut self, entry: &std::path::Path) {
        let game_dir = self.forge.as_ref().unwrap().user_config.game_dir.clone();
        match trash_restore(entry, &mods_dir(&game_dir)) {
            Ok(target) => {
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let msg = self.tf("ui_mod_restored", &[&name]);
                self.success(msg);
                self.rescan_mods();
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
            let id = m.id.clone();
            self.recent.push(&id);
            if let Some(forge) = &self.forge {
                let _ = self
                    .recent
                    .save(&forge.config_dir.join("recent-mods.properties"));
            }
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
                let forge = self.forge.as_ref().unwrap();
                let folder = mod_folder(
                    &forge.user_config.game_dir,
                    forge.mods.get(index).map_or("", |m| &m.id),
                );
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
        for v in &self.mod_form.supported {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            // game expects ^\d+\.\d+(\.\d+|\*)?$
            let parts: Vec<&str> = v.split('.').collect();
            let ok = (2..=3).contains(&parts.len())
                && parts[..2]
                    .iter()
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                && parts.get(2).is_none_or(|p| {
                    *p == "*" || (!p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                });
            if !ok {
                self.error(format!(
                    "Invalid game version: {v} (expected e.g. 1.2 or 1.2.*)"
                ));
                return false;
            }
        }
        true
    }

    fn save_mod(&mut self, index: usize) -> bool {
        if !self.validate_mod_form() {
            return false;
        }
        // renaming onto another mod's id would overwrite it
        if self.forge.as_ref().is_some_and(|f| {
            f.mods
                .iter()
                .enumerate()
                .any(|(i, m)| i != index && m.id == self.mod_form.id)
        }) {
            let msg = self.tf("ui_mod_already_exists", &[&self.mod_form.id.clone()]);
            self.error(msg);
            return false;
        }
        let form = self.mod_form.clone();
        let forge = self.forge.as_mut().unwrap();
        let Some(slot) = forge.mods.get_mut(index) else {
            return false;
        };
        form.apply(slot);
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            let msg = self.t("ui_loadout_no_gamedir");
            self.warn(msg);
            return false;
        }
        let m = forge.mods[index].clone();
        let ok = write_manifest(&game_dir, &m);
        let folder = mod_folder(&game_dir, &m.id);
        let _ = modforge_core::cfg::save_mod_config(&folder, &m.id, &m.config);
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
        let Some(slot) = forge.mods.get_mut(index) else {
            return;
        };
        form.apply(slot);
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
                    format!("{mark} {} {}", f.item_id.as_deref().unwrap_or(""), f.issue)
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
        if self.busy.is_some() {
            return;
        }
        let forge = self.forge.as_ref().unwrap();
        let Some(m) = forge.mods.get(index).cloned() else {
            return;
        };
        if forge.user_config.game_dir.trim().is_empty() {
            let msg = self.t("ui_loadout_no_gamedir");
            self.warn(msg);
            return;
        }
        let game_dir = forge.user_config.game_dir.clone();
        let config_dir = forge.config_dir.clone();
        // manifest first, like Java
        let _ = write_manifest(&game_dir, &m);
        let _ =
            modforge_core::cfg::save_mod_config(&mod_folder(&game_dir, &m.id), &m.id, &m.config);
        self.busy = Some(self.t("ui_loading"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // roadmap: automatic version bump when the build changes
            let folder = mod_folder(&game_dir, &m.id);
            let before = pak_fingerprint(&folder);
            let had_paks = before != pak_fingerprint(&folder.join("does-not-exist"));
            let export_error = export_mod(&m, &game_dir, &config_dir)
                .err()
                .map(|e| e.to_string());
            let after = pak_fingerprint(&folder);
            let bumped = (had_paks && after != before).then(|| {
                let mut m2 = m.clone();
                m2.mod_version = bump_version(&m.mod_version);
                let _ = write_manifest(&game_dir, &m2);
                m2.mod_version
            });
            let bumped = if export_error.is_some() { None } else { bumped };
            let _ = tx.send(JobMsg::Exported(m.id.clone(), bumped, export_error));
        });
    }

    pub fn delete_mod(&mut self, index: usize) {
        let forge = self.forge.as_ref().unwrap();
        let game_dir = forge.user_config.game_dir.clone();
        let config_dir = forge.config_dir.clone();
        let Some(id) = forge.mods.get(index).map(|m| m.id.clone()) else {
            return;
        };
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
        let forge = self.forge.as_mut().unwrap();
        if index < forge.mods.len() {
            forge.mods.remove(index);
        }
        self.unexported.remove(&id);
        self.edit_mod = None;
        self.navigate(Page::Mods);
    }

    // ── Items ─────────────────────────────────────────────────────────────

    pub fn mod_selector(
        &self,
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

    pub fn source_items(&self, source: Option<usize>) -> &[ModItem] {
        let forge = self.forge.as_ref().unwrap();
        let data = match source {
            None => &forge.game,
            Some(i) => match forge.mods.get(i) {
                Some(m) => m,
                None => &forge.game,
            },
        };
        &data.items
    }

    fn items_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_items"));
        ui.horizontal(|ui| {
            // item history (also mouse side buttons / Alt+arrows)
            let pos = self.item_history_pos;
            let can_back = pos.is_some_and(|p| p > 0);
            let can_forward =
                pos.is_some_and(|p| p + 1 < self.item_history.len());
            if ui
                .add_enabled(can_back, egui::Button::new("◀"))
                .on_hover_text("Previous item (mouse back button / Alt+Left)")
                .clicked()
            {
                self.navigate_item_history(-1);
            }
            if ui
                .add_enabled(can_forward, egui::Button::new("▶"))
                .on_hover_text("Next item (mouse forward button / Alt+Right)")
                .clicked()
            {
                self.navigate_item_history(1);
            }
            if let Some(p) = pos {
                ui.label(
                    egui::RichText::new(format!("{}/{}", p + 1, self.item_history.len()))
                        .color(MUTED)
                        .size(11.0),
                )
                .on_hover_text("Item history — kept across restarts, entries only drop when their mod is deleted");
            }
            ui.separator();
            ui.label(self.t("ui_mod"));
            let mut source = self.item_source;
            self.mod_selector(ui, "items_mod", &mut source, true);
            if source != self.item_source {
                self.item_source = source;
                self.selected_item = None;
            }
            ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("items_type")
                .selected_text(match self.item_type_filter {
                    Some(entry) => entry.display_name(),
                    None => "All Types".to_owned(),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.item_type_filter, None, "All Types");
                    let mut entries: Vec<&'static ItemEntry> = ItemEntry::all()
                        .iter()
                        .filter(|e| e.show_in_display)
                        .collect();
                    entries.sort_by_key(|e| e.display_name());
                    entries.dedup_by_key(|e| e.class);
                    for entry in entries {
                        ui.selectable_value(
                            &mut self.item_type_filter,
                            Some(entry),
                            entry.display_name(),
                        );
                    }
                });
            let hint = self.t("ui_search_all");
            ui.add(
                egui::TextEdit::singleline(&mut self.item_search)
                    .id_source("item_search")
                    .hint_text(hint)
                    .desired_width(260.0),
            );
        });
        ui.add_space(8.0);
        let items = self.filtered_item_indices();
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                {
                    if items.is_empty() {
                        ui.label(
                            egui::RichText::new(self.t("ui_no_items_to_display")).color(MUTED),
                        );
                    }
                    let row_count = items.len();
                    let mut clicked: Option<ModItem> = None;
                    egui::ScrollArea::vertical()
                        .id_salt("items_list")
                        .min_scrolled_height(320.0)
                        .auto_shrink([false, false])
                        .max_height(560.0)
                        .show_rows(ui, 24.0, row_count, |ui, range| {
                            for &idx in &items[range] {
                                // clone only the visible row (bounded),
                                // not the whole source list per frame
                                let item = &self.source_items(self.item_source)[idx].clone();
                                let selected =
                                    self.selected_item.as_ref().is_some_and(|s| s == item);
                                let label = {
                                    let text =
                                        format!("{} · {}", item.entry.class, item.display_label());
                                    if text.chars().count() > 52 {
                                        format!("{}…", text.chars().take(52).collect::<String>())
                                    } else {
                                        text
                                    }
                                };
                                ui.horizontal(|ui| {
                                    if let Some(tex) = self.icon_texture(ui.ctx(), item) {
                                        ui.image((tex.id(), egui::vec2(20.0, 20.0)));
                                    } else {
                                        ui.add_space(24.0);
                                    }
                                    if ui.selectable_label(selected, label).clicked() {
                                        clicked = Some(item.clone());
                                    }
                                });
                            }
                        });
                    if let Some(item) = clicked {
                        self.select_item(item);
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                self.item_detail(ui);
            });
        });
    }

    fn filtered_item_indices(&mut self) -> Vec<usize> {
        // egui is immediate-mode: this ran a full scan + sort over every
        // base-game row on every frame. Cache keyed by generation (item
        // mutations bump it), source, type filter and search text.
        let key = crate::app::FilterKey {
            generation: self.items_generation,
            source: self.item_source,
            entry: self.item_type_filter,
            search: self.item_search.clone(),
        };
        if let Some((cached_key, indices)) = &self.filter_cache {
            if *cached_key == key {
                return indices.clone();
            }
        }
        let source = self.source_items(self.item_source);
        let needle = self.item_search.trim();
        let mut indices: Vec<usize> = source
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                self.item_type_filter
                    .is_none_or(|entry| std::ptr::eq(entry, i.entry))
                    && (needle.is_empty()
                        || modforge_core::util::contains_ignore_case(&i.id, needle)
                        || modforge_core::util::contains_ignore_case(i.display_label_ref(), needle))
            })
            .map(|(idx, _)| idx)
            .collect();
        indices.sort_by(|&a, &b| source[a].id.cmp(&source[b].id));
        self.filter_cache = Some((key, indices.clone()));
        indices
    }

    fn related_bundle(&mut self, item: &ModItem) -> Vec<ModItem> {
        let key = crate::app::BundleKey {
            generation: self.items_generation,
            source: self.item_source,
            class: item.entry.class,
            id: item.id.clone(),
        };
        if let Some((cached_key, bundle)) = &self.bundle_cache {
            if *cached_key == key {
                return bundle.clone();
            }
        }
        let bundle = self.compute_related_bundle(item);
        self.bundle_cache = Some((key, bundle.clone()));
        bundle
    }

    fn compute_related_bundle(&self, item: &ModItem) -> Vec<ModItem> {
        let Some(forge) = &self.forge else {
            return vec![item.clone()];
        };
        // pool: current source first, then base game (mod rows often
        // reference vanilla partners); borrowed, only the bundle clones
        let mut pool: Vec<&ModItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let sources: Vec<&Vec<ModItem>> = match self.item_source {
            Some(i) => vec![
                &forge.mods.get(i).unwrap_or(&forge.game).items,
                &forge.game.items,
            ],
            None => vec![&forge.game.items],
        };
        for src in sources {
            for it in src {
                if seen.insert((it.entry.class, it.id.as_str())) {
                    pool.push(it);
                }
            }
        }
        modforge_core::relations::bundle_refs(item, &pool)
            .into_iter()
            .cloned()
            .collect()
    }

    fn item_detail(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.selected_item.clone() else {
            ui.label(egui::RichText::new(self.t("ui_select_item")).strong());
            ui.label(egui::RichText::new(self.t("ui_details_appear_here")).color(MUTED));
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(item.display_label())
                    .strong()
                    .size(16.0),
            );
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
        // Related items (Perk <-> PerkBuff <-> Buff etc.), excluding the
        // item itself — it is already on screen, listing it again under
        // Related was a duplicate. The full bundle (with self) is still
        // what the copy-bundle actions operate on.
        let bundle = self.related_bundle(&item);
        let related: Vec<ModItem> = bundle
            .iter()
            .filter(|rel| !(rel.entry.class == item.entry.class && rel.id == item.id))
            .cloned()
            .collect();
        let mut jump: Option<ModItem> = None;
        // One scroll area for actions + related + attributes, with its
        // own id so it never shares scroll state with the items list,
        // and auto_shrink off so the scrollbar stays at the right edge
        // instead of jumping with the widest visible row.
        egui::ScrollArea::vertical()
            .id_salt("item_detail")
            .min_scrolled_height(320.0)
            .auto_shrink([false, false])
            .max_height(560.0)
            .show(ui, |ui| {
                ui.group(|ui| {
                    ui.label(egui::RichText::new("Actions").strong().color(ACCENT));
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
                            self.open_lang_editor_item(&item);
                        }
                        if ui.button(self.t("ui_starting_inventory_toggle")).clicked() {
                            self.toggle_starting_inventory(&item);
                        }
                        if self.item_source.is_some()
                            && item.icon_id().is_some()
                            && ui.button(self.t("ui_replace_icon")).clicked()
                        {
                            self.replace_icon(&item);
                        }
                        if let Some(mod_index) = self.item_source {
                            if danger_button(ui, "✕").clicked() {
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
                });
                if !related.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(format!("Related ({}):", related.len()))
                            .strong()
                            .color(ACCENT),
                    );
                    for rel in &related {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(rel.entry.class).color(MUTED).size(12.0));
                            if ui.selectable_label(false, rel.display_label()).clicked() {
                                jump = Some(rel.clone());
                            }
                            ui.label(
                                egui::RichText::new(&rel.id)
                                    .color(MUTED)
                                    .size(11.0)
                                    .monospace(),
                            );
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Copy bundle to mod…").clicked() {
                            self.modal = Some(Modal::AddBundleToMod {
                                items: bundle.clone(),
                                selected: self.item_source.unwrap_or(0),
                                new_ids: true,
                            });
                        }
                        if let Some(mod_index) = self.item_source {
                            if ui.button("Duplicate bundle here (new ids)").clicked() {
                                self.add_bundle_to_mod(&bundle, mod_index, true);
                            }
                        }
                    });
                }
                // STORM items have no attribute rows; show the document
                // XML where an ordinary item's data would be.
                if let Some(storm) = item.storm() {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("XML preview").strong().color(ACCENT));
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(storm.serialize())
                                .monospace()
                                .size(12.0),
                        )
                        .selectable(true),
                    );
                }
                ui.add_space(8.0);
                for attr in item.attributes() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{}:", attr.name))
                                .color(ACCENT)
                                .size(13.0),
                        );
                        let value = attr.display_value();
                        let shown = if value.chars().count() > 300 {
                            format!("{}…", value.chars().take(300).collect::<String>())
                        } else {
                            value
                        };
                        ui.label(egui::RichText::new(shown).size(13.0));
                    });
                }
            });
        if let Some(target) = jump {
            self.select_item(target);
        }
    }

    fn icon_texture(&mut self, ctx: &egui::Context, item: &ModItem) -> Option<egui::TextureHandle> {
        let icon_id = item.icon_id()?;
        // same icon id in different mods can be different art
        let key = (self.item_source, icon_id);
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
        let tex = ctx.load_texture(
            format!("icon-{:?}-{}", key.0, key.1),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.icon_cache.insert(key, tex.clone());
        Some(tex)
    }

    fn replace_icon(&mut self, item: &ModItem) {
        let Some(mod_index) = self.item_source else {
            return;
        };
        let Some(icon_id) = item.icon_id() else {
            return;
        };
        let Some(file) = rfd::FileDialog::new()
            .set_title(self.t("ui_replace_icon"))
            .add_filter(
                "Images",
                &["png", "dds", "jpg", "jpeg", "tga", "bmp", "webp"],
            )
            .pick_file()
        else {
            return;
        };
        let bytes = match std::fs::read(&file) {
            Ok(b) => b,
            Err(e) => {
                self.error(e.to_string());
                return;
            }
        };
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // icons are UI textures: BC7 via the Unknown profile
        let result = modforge_core::image::import_texture(
            &name,
            &bytes,
            Some(modforge_core::image::FormatProfile::Unknown),
        );
        let Some(dds) = result.converted_dds else {
            self.error(result.summary());
            return;
        };
        let forge = self.forge.as_mut().unwrap();
        let m = &mut forge.mods[mod_index];
        let path = modforge_core::model::ItemPath::new(
            Some(&format!("{}.pak", m.id)),
            &format!("Libs/UI/Textures/Icons/{}.dds", icon_id.to_lowercase()),
        );
        m.icons.retain(|i| i.path != path);
        m.icons.push(modforge_core::model::Icon { data: dds, path });
        self.icon_cache.remove(&(self.item_source, icon_id.clone()));
        self.icon_cache
            .remove(&(self.item_source, icon_id.to_lowercase()));
        let msg = self.tf("ui_icon_replaced", &[&icon_id]);
        self.success(msg);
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
                        "All Attributes".to_owned(),
                        "All Attributes",
                    );
                    ui.selectable_value(
                        &mut self.lang_type_filter,
                        "Only with Item".to_owned(),
                        "Only with Item",
                    );
                    for hint in LANG_ATTR_HINTS {
                        ui.selectable_value(&mut self.lang_type_filter, hint.to_string(), *hint);
                    }
                });
            let hint = self.t("ui_search_keys_or_values");
            ui.add(
                egui::TextEdit::singleline(&mut self.lang_search)
                    .id_source("lang_search")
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
                if entries.is_empty() {
                    let lang = self.lang_choice.display_name().to_owned();
                    ui.label(
                        egui::RichText::new(self.tf("ui_no_localization_data", &[&lang]))
                            .color(MUTED),
                    );
                }
                // Virtualized rows: base-game localization is tens of
                // thousands of entries; laying out even 2000 labels per
                // frame made this page run at ~2fps. Only the visible
                // rows exist as widgets now.
                let mut clicked: Option<usize> = None;
                egui::ScrollArea::vertical()
                    .id_salt("lang_list")
                    .min_scrolled_height(320.0)
                    .auto_shrink([false, false])
                    .max_height(560.0)
                    .show_rows(ui, 22.0, entries.len(), |ui, range| {
                        for idx in range {
                            let (key, _value, attr, item) = &entries[idx];
                            let selected = self
                                .lang_selected
                                .as_ref()
                                .is_some_and(|(k, _, _, _)| k == key);
                            let mut label = key.clone();
                            if let Some(a) = attr {
                                let _ = write!(label, "  [{a}]");
                            }
                            if let Some(it) = item {
                                let _ = write!(label, "  · {}", it.id);
                            }
                            if ui
                                .selectable_label(
                                    selected,
                                    egui::RichText::new(label).monospace().size(12.0),
                                )
                                .clicked()
                            {
                                clicked = Some(idx);
                            }
                        }
                    });
                if let Some(idx) = clicked {
                    let (key, value, attr, item) = &entries[idx];
                    self.lang_selected =
                        Some((key.clone(), value.clone(), attr.clone(), item.clone()));
                }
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
                                Some(it) => self.open_lang_editor_item(it),
                                None => {
                                    self.open_lang_editor_standalone(key.clone(), value.clone());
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

    fn lang_entries(&mut self) -> crate::app::LangRows {
        let key = (
            self.items_generation,
            self.lang_source,
            self.lang_choice,
            self.lang_type_filter.clone(),
            self.lang_search.clone(),
        );
        if let Some((cached_key, entries)) = &self.lang_cache {
            if *cached_key == key {
                return entries.clone();
            }
        }
        let entries = std::rc::Rc::new(self.build_lang_entries());
        self.lang_cache = Some((key, entries.clone()));
        entries
    }

    fn build_lang_entries(&self) -> Vec<crate::app::LangRow> {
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
                    .or_insert_with(|| (attr.name.to_owned(), item.clone()));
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
                            if !modforge_core::util::ends_with_ignore_case(&lo, ".pak")
                                && !modforge_core::util::ends_with_ignore_case(&lo, ".zip")
                            {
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
                .id_salt("kcd_log")
                .auto_shrink([false, false])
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
            let mut opts = modforge_core::tex::convert::Options {
                save_raw_dds: prefs.save_raw,
                separate_gloss: prefs.separate_gloss,
                delete_sources: prefs.delete_source,
                ..Default::default()
            };
            let result: Result<Vec<String>, String> = (|| {
                if input.is_dir() {
                    let results = modforge_core::tex::convert::batch(
                        &input,
                        Some(&output),
                        &opts,
                        prefs.recursive,
                    )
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
                        opts.output = modforge_core::tex::convert::Output::File(output.clone());
                    } else {
                        opts.output = modforge_core::tex::convert::Output::Dir(output.clone());
                    }
                    let written = modforge_core::tex::convert::convert(&input, &opts)
                        .map_err(|e| e.to_string())?;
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
                .selected_text(self.loadout_slot.label())
                .show_ui(ui, |ui| {
                    for slot in LoadoutSlot::ALL {
                        ui.selectable_value(&mut self.loadout_slot, slot, slot.label());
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
                let slot = self.loadout_slot;
                self.loadouts.clear(slot);
            }
        });
        ui.add_space(10.0);
        let slot = self.loadout_slot;
        let active: Vec<String> = self.loadouts.get(slot).to_vec();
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
                    .auto_shrink([false, false])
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
                                self.loadouts.add(slot, id);
                            }
                        }
                    });
            });
            ui.vertical(|ui| {
                ui.add_space(40.0);
                if ui.button(self.t("ui_loadout_add")).clicked() {
                    if let Some(id) = self.loadout_available_sel.clone() {
                        self.loadouts.add(slot, &id);
                    }
                }
                if ui.button(self.t("ui_loadout_remove")).clicked() {
                    if let Some(id) = self.loadout_active_sel.clone() {
                        self.loadouts.remove(slot, &id);
                    }
                }
                if ui.button(self.t("ui_loadout_up")).clicked() {
                    if let Some(id) = self.loadout_active_sel.clone() {
                        self.loadouts.move_by(slot, &id, -1);
                    }
                }
                if ui.button(self.t("ui_loadout_down")).clicked() {
                    if let Some(id) = self.loadout_active_sel.clone() {
                        self.loadouts.move_by(slot, &id, 1);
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
                    .auto_shrink([false, false])
                    .max_height(340.0)
                    .id_salt("loadout_active")
                    .show(ui, |ui| {
                        for id in &active {
                            let name = all_mods
                                .iter()
                                .find(|(mid, _)| mid == id)
                                .map_or_else(|| id.clone(), |(_, n)| n.clone());
                            let selected = self.loadout_active_sel.as_deref() == Some(id.as_str());
                            let resp = ui.selectable_label(selected, format!("{name} ({id})"));
                            if resp.clicked() {
                                self.loadout_active_sel = Some(id.clone());
                            }
                            if resp.double_clicked() {
                                self.loadouts.remove(slot, id);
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
                        sum.operation.as_char(),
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
                    for attr in item.attributes() {
                        if let modforge_core::model::AttrValue::BuffParams(list) = &attr.value {
                            for p in list {
                                if let modforge_core::model::BuffParam::Op { key, op, value } = p {
                                    params.push((key.clone(), *op, *value));
                                }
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
        let slot = self.loadout_slot;
        let ids: Vec<String> = self.loadouts.get(slot).to_vec();
        // empty loadout applies as "delete mod_order.txt" (alphabetical)
        let invalid = invalid_mod_ids(ids.iter().map(String::as_str));
        if !invalid.is_empty() {
            let msg = self.tf("ui_loadout_invalid_ids", &[&invalid.join(", ")]);
            self.error(msg);
            return;
        }
        // roadmap: conflict-check the active loadout when writing mod_order.txt
        {
            let only: std::collections::BTreeSet<String> = ids.iter().cloned().collect();
            let roots = vec![(mods_dir(&game_dir), modforge_core::conflicts::Source::Local)];
            let resolver = |_: modforge_core::conflicts::Source,
                            folder: &str,
                            dir: &std::path::Path| {
                modforge_core::conflicts::manifest_name(dir).unwrap_or_else(|| folder.to_owned())
            };
            let scan = modforge_core::conflicts::scan_only(&roots, &only, &resolver);
            if !scan.conflicts.is_empty() {
                let n = scan.conflicts.len();
                let msg = self.tf("ui_loadout_conflicts", &[&n.to_string()]);
                self.warn(msg);
            }
        }
        match write_mod_order(&mods_dir(&game_dir), &ids) {
            Ok(_) => {
                let msg = self.tf("ui_loadout_applied", &[slot.label()]);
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
                let entries = labels
                    .into_iter()
                    .map(|l| {
                        let selected = self.conflict_prefs.whitelist.contains(&l);
                        (l, selected)
                    })
                    .collect();
                self.modal = Some(Modal::Whitelist { entries });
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
                .id_salt("merge_preview")
                .auto_shrink([false, false])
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
                    folder.to_owned()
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
                            if modforge_core::paths::is_mods_only_workspace(
                                &self.settings.game_dir,
                            ) {
                                self.warn(
                                    "Mods-only folder: browsing/editing mods works,                                      base-game data is unavailable"
                                        .to_owned(),
                                );
                            } else if let Some(first) = problems.first() {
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
                    ui.label("");
                    if ui.button("Detect via Steam").clicked() {
                        match modforge_core::steam::detect_game_dir() {
                            Some(dir) => {
                                self.settings.game_dir = dir.display().to_string();
                                let msg = self.t("ui_gamedir_set");
                                self.success(msg);
                            }
                            None => {
                                self.warn("KCD2 not found in any Steam library".to_owned());
                            }
                        }
                    }
                    ui.label("");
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
        if !self.settings.game_dir.trim().is_empty()
            && !modforge_core::paths::is_mods_only_workspace(&self.settings.game_dir)
        {
            if let Some(first) = problems.first() {
                let problem = self.t(first);
                let msg = self.tf("ui_gamedir_invalid", &[&problem]);
                self.error(msg);
                return;
            }
        }
        let game_dir_changed = self
            .forge
            .as_ref()
            .is_some_and(|f| f.user_config.game_dir != self.settings.game_dir.trim());
        let forge = self.forge.as_mut().unwrap();
        forge.user_config.game_dir = self.settings.game_dir.trim().to_owned();
        forge.user_config.user_name = self.settings.user_name.trim().to_owned();
        forge.user_config.nexus_mods_dir = self.settings.nexus_dir.trim().to_owned();
        forge.user_config.language = self.settings.language;
        forge.user_config.auto_load_game_data = self.settings.auto_load;
        let _ = forge.save_user_config();
        self.lang_choice = self.settings.language;
        let msg = self.t("ui_settings_saved");
        self.success(msg);
        if game_dir_changed {
            // loaded mods belong to the old install; reload everything
            self.reload_all();
        }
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

    fn import_table_diff(&mut self, index: usize) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Folder with modified tables (XML or paks)")
            .pick_folder()
        else {
            return;
        };
        let forge = self.forge.as_ref().unwrap();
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
        let forge = self.forge.as_mut().unwrap();
        if let Some(m) = forge.mods.get_mut(index) {
            m.add_items(diff);
        }
        self.mark_unexported(index);
        self.success(format!(
            "Imported {count} changed row(s) from {} modified",
            modified.len()
        ));
    }

    fn audio_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_audio"));
        ui.label(
            egui::RichText::new(
                "Browse and play .ogg voiceover/audio files. Export packs Localization/Dialog into <Language>.pak.",
            )
            .color(MUTED),
        );
        ui.horizontal(|ui| {
            if ui.button("Open folder…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.scan_audio_dir(dir);
                }
            }
            if ui.button("Open file…").clicked() {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Audio", &["ogg", "wav", "mp3"])
                    .pick_file()
                {
                    self.audio.files = vec![file.clone()];
                    self.play_audio(file);
                }
            }
            if self.audio.sink.as_ref().is_some_and(|s| !s.empty()) && ui.button("⏹ Stop").clicked()
            {
                if let Some(sink) = &self.audio.sink {
                    sink.stop();
                }
                self.audio.playing = None;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.audio.search)
                    .hint_text("filter")
                    .desired_width(220.0),
            );
        });
        if let Some(dir) = &self.audio.dir {
            ui.label(
                egui::RichText::new(format!(
                    "{} ({} files)",
                    dir.display(),
                    self.audio.files.len()
                ))
                .color(MUTED)
                .size(12.0),
            );
        }
        ui.add_space(8.0);
        let needle = self.audio.search.to_lowercase();
        let files: Vec<PathBuf> = self
            .audio
            .files
            .iter()
            .filter(|f| needle.is_empty() || f.to_string_lossy().to_lowercase().contains(&needle))
            .cloned()
            .collect();
        let mut play: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .id_salt("audio_list")
            .min_scrolled_height(320.0)
            .auto_shrink([false, false])
            .max_height(560.0)
            .show_rows(ui, 24.0, files.len(), |ui, range| {
                for file in &files[range] {
                    ui.horizontal(|ui| {
                        let playing = self.audio.playing.as_ref() == Some(file);
                        if ui.button(if playing { "⏸" } else { "▶" }).clicked() {
                            play = Some(file.clone());
                        }
                        ui.label(file.file_name().map_or_else(
                            || file.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        ));
                        ui.label(
                            egui::RichText::new(file.display().to_string())
                                .color(MUTED)
                                .size(11.0),
                        );
                    });
                }
            });
        if let Some(file) = play {
            self.play_audio(file);
        }
    }

    fn scan_audio_dir(&mut self, dir: PathBuf) {
        let mut files = Vec::new();
        let _ = modforge_core::pak::collect_files(&dir, &dir, &mut files);
        files.retain(|f| {
            f.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("ogg")
                    || e.eq_ignore_ascii_case("wav")
                    || e.eq_ignore_ascii_case("mp3")
            })
        });
        files.sort();
        self.audio.files = files;
        self.audio.dir = Some(dir);
    }

    fn play_audio(&mut self, file: PathBuf) {
        use rodio::Source as _;
        if self.audio.stream.is_none() {
            match rodio::OutputStream::try_default() {
                Ok((stream, handle)) => {
                    self.audio.sink = rodio::Sink::try_new(&handle).ok();
                    self.audio.stream = Some(stream);
                }
                Err(e) => {
                    self.error(format!("No audio output: {e}"));
                    return;
                }
            }
        }
        let Some(sink) = &self.audio.sink else {
            self.error("No audio output".to_owned());
            return;
        };
        sink.stop();
        match std::fs::File::open(&file)
            .map(std::io::BufReader::new)
            .and_then(|r| rodio::Decoder::new(r).map_err(std::io::Error::other))
        {
            Ok(source) => {
                sink.append(source.convert_samples::<f32>());
                sink.play();
                self.audio.playing = Some(file);
            }
            Err(e) => self.error(format!("Cannot play {}: {e}", file.display())),
        }
    }

    fn config_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_config"));
        let game_dir = self
            .forge
            .as_ref()
            .map(|f| f.user_config.game_dir.clone())
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            for name in ["user.cfg", "autoexec.cfg"] {
                if ui.button(format!("Game {name}")).clicked() {
                    if game_dir.trim().is_empty() {
                        self.warn(self.t("ui_loadout_no_gamedir"));
                    } else {
                        self.open_config(PathBuf::from(&game_dir).join(name));
                    }
                }
            }
            if ui.button("Open .cfg file…").clicked() {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Config", &["cfg"])
                    .pick_file()
                {
                    self.open_config(file);
                }
            }
            if self.config_doc.is_some() && ui.button("Save").clicked() {
                self.save_config();
            }
        });
        let Some(path) = self.config_path.clone() else {
            ui.label(
                egui::RichText::new(
                    "Open a cfg file. Comments and blank lines are preserved on save.",
                )
                .color(MUTED),
            );
            return;
        };
        ui.label(
            egui::RichText::new(format!(
                "{}{}",
                path.display(),
                if self.config_dirty { "  (unsaved)" } else { "" }
            ))
            .color(MUTED)
            .size(12.0),
        );
        // known cvars quick-add
        ui.horizontal_wrapped(|ui| {
            ui.label("Add:");
            for (key, desc, values) in modforge_core::cfg::KNOWN_CVARS {
                let present = self
                    .config_doc
                    .as_ref()
                    .is_some_and(|d| d.get(key).is_some());
                if !present
                    && ui
                        .small_button(*key)
                        .on_hover_text(format!("{desc} (e.g. {})", values.join(", ")))
                        .clicked()
                {
                    if let Some(doc) = &mut self.config_doc {
                        doc.set(key, values.first().copied().unwrap_or(""), Some(desc));
                        self.config_dirty = true;
                    }
                }
            }
        });
        ui.add_space(8.0);
        let mut remove: Option<usize> = None;
        let mut add_setting = false;
        let mut add_comment = false;
        if let Some(doc) = &mut self.config_doc {
            egui::ScrollArea::vertical()
                .id_salt("config_lines")
                .auto_shrink([false, false])
                .max_height(520.0)
                .show(ui, |ui| {
                    for (i, line) in doc.lines.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            match line {
                                modforge_core::cfg::CfgLine::Setting {
                                    key,
                                    value,
                                    comment,
                                } => {
                                    ui.add(egui::TextEdit::singleline(key).desired_width(220.0));
                                    ui.label("=");
                                    if ui
                                        .add(egui::TextEdit::singleline(value).desired_width(160.0))
                                        .changed()
                                    {
                                        self.config_dirty = true;
                                    }
                                    let mut c = comment.clone().unwrap_or_default();
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut c)
                                                .hint_text("; comment")
                                                .desired_width(260.0),
                                        )
                                        .changed()
                                    {
                                        *comment = if c.trim().is_empty() { None } else { Some(c) };
                                        self.config_dirty = true;
                                    }
                                }
                                modforge_core::cfg::CfgLine::Raw(text) => {
                                    if ui
                                        .add(egui::TextEdit::singleline(text).desired_width(660.0))
                                        .changed()
                                    {
                                        self.config_dirty = true;
                                    }
                                }
                            }
                            if ui.small_button("✕").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                });
            if let Some(i) = remove {
                doc.lines.remove(i);
                self.config_dirty = true;
            }
        }
        ui.horizontal(|ui| {
            if ui.button("＋ Setting").clicked() {
                add_setting = true;
            }
            if ui.button("＋ Comment").clicked() {
                add_comment = true;
            }
        });
        if let Some(doc) = &mut self.config_doc {
            if add_setting {
                doc.lines.push(modforge_core::cfg::CfgLine::Setting {
                    key: "new_cvar".to_owned(),
                    value: String::new(),
                    comment: None,
                });
                self.config_dirty = true;
            }
            if add_comment {
                doc.lines
                    .push(modforge_core::cfg::CfgLine::Raw("; comment".to_owned()));
                self.config_dirty = true;
            }
        }
    }

    fn open_config(&mut self, path: PathBuf) {
        self.config_doc = Some(modforge_core::cfg::CfgDocument::load(&path));
        self.config_path = Some(path);
        self.config_dirty = false;
    }

    fn save_config(&mut self) {
        let (Some(doc), Some(path)) = (&self.config_doc, &self.config_path) else {
            return;
        };
        match doc.save(path) {
            Ok(()) => {
                self.config_dirty = false;
                self.success(format!("Saved {}", path.display()));
            }
            Err(e) => self.error(format!("Save failed: {e}")),
        }
    }

    fn skin_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_skin"));
        ui.label(
            egui::RichText::new(
                "Patch .skin hiding groups (vertex-color alpha): checked groups are hidden when the item is equipped. Input can be a .skin file or a folder of them; output a file or folder.",
            )
            .color(MUTED),
        );
        ui.horizontal(|ui| {
            ui.label("Input:");
            ui.add(egui::TextEdit::singleline(&mut self.skin.input).desired_width(420.0));
            if ui.button("File…").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Skin", &["skin"])
                    .pick_file()
                {
                    self.skin.input = f.display().to_string();
                    self.skin_inspect();
                }
            }
            if ui.button("Folder…").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    self.skin.input = d.display().to_string();
                    self.skin.current = None;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Output:");
            ui.add(egui::TextEdit::singleline(&mut self.skin.output).desired_width(420.0));
            if ui.button("Folder…").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    self.skin.output = d.display().to_string();
                }
            }
        });
        if let Some(current) = &self.skin.current {
            ui.label(egui::RichText::new(current.clone()).color(MUTED));
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Hiding groups").strong().color(ACCENT));
        ui.horizontal(|ui| {
            for (i, group) in self.skin.groups.iter_mut().enumerate() {
                ui.checkbox(group, format!("{i}"));
            }
        });
        ui.label(
            egui::RichText::new(format!(
                "alpha byte: 0x{:02X}",
                modforge_core::skin::groups_to_alpha(self.skin.groups)
            ))
            .color(MUTED)
            .size(12.0),
        );
        if primary_button(ui, "Patch").clicked() {
            self.skin_patch();
        }
    }

    fn skin_inspect(&mut self) {
        let path = PathBuf::from(&self.skin.input);
        match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|data| modforge_core::skin::SkinFile::parse(&data).map_err(|e| e.to_string()))
        {
            Ok(skin) => match skin.hiding_groups() {
                Some(alpha) => {
                    self.skin.groups = modforge_core::skin::alpha_to_groups(alpha);
                    self.skin.current = Some(format!("Current alpha: 0x{alpha:02X}"));
                }
                None => {
                    self.skin.current =
                        Some("No vertex-color chunk — one will be generated".to_owned());
                }
            },
            Err(e) => self.skin.current = Some(format!("Cannot read: {e}")),
        }
    }

    fn skin_patch(&mut self) {
        let input = PathBuf::from(self.skin.input.trim());
        let output = PathBuf::from(self.skin.output.trim());
        if self.skin.input.trim().is_empty() || self.skin.output.trim().is_empty() {
            self.warn("Pick input and output first".to_owned());
            return;
        }
        let alpha = modforge_core::skin::groups_to_alpha(self.skin.groups);
        let patch_one = |src: &PathBuf, dest: &PathBuf| -> Result<(), String> {
            let data = std::fs::read(src).map_err(|e| e.to_string())?;
            let mut skin =
                modforge_core::skin::SkinFile::parse(&data).map_err(|e| e.to_string())?;
            skin.patch_hiding_groups(alpha).map_err(|e| e.to_string())?;
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(dest, skin.to_bytes()).map_err(|e| e.to_string())
        };
        if input.is_dir() {
            let mut files = Vec::new();
            let _ = modforge_core::pak::collect_files(&input, &input, &mut files);
            files.retain(|f| {
                f.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("skin"))
            });
            if files.is_empty() {
                self.warn("No .skin files in that folder".to_owned());
                return;
            }
            let (mut ok, mut failed) = (0usize, Vec::new());
            for file in &files {
                let rel = file.strip_prefix(&input).unwrap_or(file);
                match patch_one(file, &output.join(rel)) {
                    Ok(()) => ok += 1,
                    Err(e) => failed.push(format!("{}: {e}", file.display())),
                }
            }
            if failed.is_empty() {
                self.success(format!("Patched {ok} .skin file(s)"));
            } else {
                self.error(format!(
                    "Patched {ok}, failed {}: {}",
                    failed.len(),
                    failed.join("; ")
                ));
            }
        } else {
            let dest = if output.is_dir()
                || !output
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("skin"))
            {
                output.join(input.file_name().unwrap_or_default())
            } else {
                output
            };
            match patch_one(&input, &dest) {
                Ok(()) => self.success(format!("Patched {}", dest.display())),
                Err(e) => self.error(e),
            }
        }
    }

    fn merge_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_merge"));
        ui.label(
            egui::RichText::new(
                "Merge several .pak files into one. Identical duplicates merge automatically; entries with different content are conflicts you resolve by picking the winning source.",
            )
            .color(MUTED),
        );
        ui.horizontal(|ui| {
            if ui.button("Add paks…").clicked() {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak", "zip"])
                    .pick_files()
                {
                    for f in files {
                        if !self.merge.sources.contains(&f) {
                            self.merge.sources.push(f);
                        }
                    }
                    self.merge.plan = None;
                    self.merge.choices.clear();
                }
            }
            if ui.button("Add folder…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let mut files = Vec::new();
                    let _ = modforge_core::pak::collect_files(&dir, &dir, &mut files);
                    files.retain(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")));
                    files.sort();
                    for f in files {
                        if !self.merge.sources.contains(&f) {
                            self.merge.sources.push(f);
                        }
                    }
                    self.merge.plan = None;
                    self.merge.choices.clear();
                }
            }
            if ui.button("Clear").clicked() {
                self.merge = MergeState::default();
            }
        });
        let mut remove: Option<usize> = None;
        for (i, source) in self.merge.sources.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{}. {}", i + 1, source.display()));
                if ui.small_button("✕").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.merge.sources.remove(i);
            self.merge.plan = None;
            self.merge.choices.clear();
        }
        if self.merge.sources.len() >= 2 && ui.button("Analyze").clicked() {
            match modforge_core::pak::plan_merge(&self.merge.sources) {
                Ok(plan) => {
                    self.merge.choices.clear();
                    self.merge.plan = Some(plan);
                }
                Err(e) => self.error(e.to_string()),
            }
        }
        let Some(plan) = &self.merge.plan else {
            return;
        };
        let conflicts = plan.conflicts();
        ui.add_space(8.0);
        ui.label(format!(
            "{} entries, {} identical duplicate(s) auto-merged, {} conflict(s)",
            plan.entries.len(),
            plan.identical_duplicates(),
            conflicts.len()
        ));
        if !conflicts.is_empty() {
            ui.label(
                egui::RichText::new("Resolve conflicts — pick the winning source:")
                    .strong()
                    .color(WARNING),
            );
            let conflict_keys: Vec<String> = conflicts.iter().map(|k| (*k).clone()).collect();
            egui::ScrollArea::vertical()
                .id_salt("conflict_keys")
                .auto_shrink([false, false])
                .max_height(320.0)
                .show(ui, |ui| {
                    for key in &conflict_keys {
                        let display = plan
                            .display_names
                            .get(key)
                            .cloned()
                            .unwrap_or_else(|| key.clone());
                        ui.label(egui::RichText::new(display).monospace());
                        ui.horizontal_wrapped(|ui| {
                            for candidate in &plan.entries[key] {
                                let source_name =
                                    plan.sources[candidate.source].file_name().map_or_else(
                                        || format!("source {}", candidate.source + 1),
                                        |n| n.to_string_lossy().into_owned(),
                                    );
                                let selected =
                                    self.merge.choices.get(key) == Some(&candidate.source);
                                if ui
                                    .selectable_label(
                                        selected,
                                        format!("{} ({} bytes)", source_name, candidate.size),
                                    )
                                    .clicked()
                                {
                                    self.merge.choices.insert(key.clone(), candidate.source);
                                }
                            }
                        });
                    }
                });
        }
        let unresolved = conflicts
            .iter()
            .filter(|k| !self.merge.choices.contains_key(k.as_str()))
            .count();
        ui.horizontal(|ui| {
            ui.label("Output:");
            ui.add(egui::TextEdit::singleline(&mut self.merge.output).desired_width(380.0));
            if ui.button("Save as…").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Pak", &["pak"])
                    .set_file_name("merged.pak")
                    .save_file()
                {
                    self.merge.output = f.display().to_string();
                }
            }
        });
        let can_merge = unresolved == 0 && !self.merge.output.trim().is_empty();
        if ui
            .add_enabled(can_merge, egui::Button::new("Merge"))
            .clicked()
        {
            let dest = PathBuf::from(self.merge.output.trim());
            match modforge_core::pak::execute_merge(plan, &self.merge.choices, &dest) {
                Ok(report) => self.success(format!(
                    "Merged {} entries ({} conflicts resolved) into {}",
                    report.entries,
                    report.conflicts_resolved,
                    dest.display()
                )),
                Err(e) => self.error(e.to_string()),
            }
        } else if unresolved > 0 {
            ui.label(
                egui::RichText::new(format!("{unresolved} conflict(s) still unresolved"))
                    .color(WARNING),
            );
        }
    }

    fn scripts_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_scripts"));
        let forge = self.forge.as_ref().unwrap();
        if forge.mods.is_empty() {
            ui.label("No mods loaded".to_owned());
            return;
        }
        if self.scripts.mod_index.is_none() {
            self.scripts.mod_index = self.edit_mod.or(Some(0));
            self.scripts_reload();
        }
        let mut selector = self.scripts.mod_index;
        ui.horizontal(|ui| {
            self.mod_selector(ui, "scripts_mod", &mut selector, false);
            if ui.button("Reload").clicked() {
                self.scripts_reload();
            }
            ui.separator();
            if ui
                .selectable_label(!self.scripts.show_entities, "Scripts")
                .clicked()
            {
                self.scripts.show_entities = false;
            }
            if ui
                .selectable_label(self.scripts.show_entities, "Entities (.ent)")
                .clicked()
            {
                self.scripts.show_entities = true;
            }
            if !self.scripts.show_entities {
                ui.separator();
                if ui.button("New entry point").clicked() {
                    self.scripts_new_entry();
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.scripts.search)
                        .hint_text("filter scripts")
                        .desired_width(200.0),
                );
            }
        });
        if selector != self.scripts.mod_index {
            self.scripts.mod_index = selector;
            self.scripts_reload();
        }
        let Some(index) = self.scripts.mod_index else {
            return;
        };
        let (mod_id, mod_name) = {
            let forge = self.forge.as_ref().unwrap();
            match forge.mods.get(index) {
                Some(m) => (m.id.clone(), m.name.clone()),
                None => return,
            }
        };
        if self.scripts.show_entities {
            self.entities_section(ui, &mod_id);
            return;
        }
        // checks
        let has_entry = self
            .scripts
            .scripts
            .iter()
            .any(|s| s.is_entry_point(&mod_id));
        if !has_entry {
            ui.label(
                egui::RichText::new(format!(
                    "No entry point Scripts/Mods/{mod_id}.lua — Lua code will not run"
                ))
                .color(WARNING),
            );
        }
        let known: std::collections::HashSet<String> = self
            .scripts
            .scripts
            .iter()
            .map(|s| s.inner.to_lowercase())
            .collect();
        let mut missing: Vec<String> = Vec::new();
        for script in &self.scripts.scripts {
            if let Ok(text) = script.read() {
                for r in modforge_core::lua::load_script_refs(&text) {
                    if !known.contains(&r.to_lowercase()) && !missing.contains(&r) {
                        missing.push(r);
                    }
                }
            }
        }
        if !missing.is_empty() {
            ui.label(
                egui::RichText::new(format!(
                    "LoadScript targets not in this mod: {}",
                    missing.join(", ")
                ))
                .color(WARNING),
            );
        }
        ui.add_space(6.0);
        let needle = self.scripts.search.to_lowercase();
        let mut open: Option<usize> = None;
        ui.horizontal_top(|ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("scripts_list")
                .min_scrolled_height(320.0)
                .max_width(340.0)
                .max_height(560.0)
                .show(ui, |ui| {
                    for (i, script) in self.scripts.scripts.iter().enumerate() {
                        if !needle.is_empty() && !script.inner.to_lowercase().contains(&needle) {
                            continue;
                        }
                        let tag = if script.is_entry_point(&mod_id) {
                            " ★"
                        } else if script.loose.is_none() {
                            " (pak)"
                        } else {
                            ""
                        };
                        let selected = self.scripts.selected == Some(i);
                        if ui
                            .selectable_label(selected, format!("{}{tag}", script.inner))
                            .clicked()
                        {
                            open = Some(i);
                        }
                    }
                    if self.scripts.scripts.is_empty() {
                        ui.label(egui::RichText::new("No .lua scripts in this mod").color(MUTED));
                    }
                });
            ui.vertical(|ui| {
                if let Some(selected) = self.scripts.selected {
                    if let Some(script) = self.scripts.scripts.get(selected) {
                        ui.label(
                            egui::RichText::new(format!(
                                "{}{}",
                                script.inner,
                                if self.scripts.dirty {
                                    "  (unsaved)"
                                } else {
                                    ""
                                }
                            ))
                            .monospace()
                            .color(MUTED),
                        );
                    }
                }
                self.scripts_editor(ui);
                for problem in modforge_core::lua::syntax_problems(&self.scripts.text) {
                    ui.label(egui::RichText::new(problem).color(DANGER));
                }
                ui.horizontal(|ui| {
                    if primary_button(ui, "Save").clicked() {
                        self.scripts_save(&mod_id);
                    }
                    let _ = &mod_name;
                });
            });
        });
        if let Some(i) = open {
            self.scripts_open(i);
        }
    }

    /// Current autocomplete candidates, honouring Esc dismissal and
    /// resetting the selection when the typed prefix changes.
    fn scripts_completions(&mut self) -> Option<modforge_core::lua::Completions> {
        let cursor = self.scripts.editor_cursor?;
        let comp = modforge_core::lua::completions(&self.scripts.text, cursor)?;
        if self.scripts.completion_dismissed.as_ref() == Some(&(cursor, comp.prefix.clone())) {
            return None;
        }
        if comp.prefix != self.scripts.completion_prefix {
            self.scripts.completion_prefix.clone_from(&comp.prefix);
            self.scripts.completion_selected = 0;
        }
        self.scripts.completion_selected = self
            .scripts
            .completion_selected
            .min(comp.items.len().saturating_sub(1));
        Some(comp)
    }

    /// The Lua code editor with API autocomplete popup. Keys are consumed
    /// before the TextEdit sees them while the popup is open, so Tab/Enter
    /// accept instead of indenting/newline and arrows move the selection
    /// instead of the cursor. The GUI cannot be screenshot-verified in
    /// the sandbox; this needs nukuhack's eyes on a real machine.
    fn scripts_editor(&mut self, ui: &mut egui::Ui) {
        let mut accept: Option<usize> = None;
        if self.scripts.editor_focused {
            if let Some(comp) = self.scripts_completions() {
                let count = comp.items.len();
                let (down, up, esc, tab, enter) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    )
                });
                if down {
                    self.scripts.completion_selected =
                        (self.scripts.completion_selected + 1) % count;
                }
                if up {
                    self.scripts.completion_selected =
                        (self.scripts.completion_selected + count - 1) % count;
                }
                if esc {
                    if let Some(cursor) = self.scripts.editor_cursor {
                        self.scripts.completion_dismissed = Some((cursor, comp.prefix));
                    }
                }
                if tab || enter {
                    accept = Some(self.scripts.completion_selected);
                }
            }
        }

        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
            let mut job = lua_highlight(text.as_str());
            job.wrap.max_width = wrap_width;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let mut output = egui::TextEdit::multiline(&mut self.scripts.text)
            .code_editor()
            .desired_width(760.0)
            .desired_rows(28)
            .layouter(&mut layouter)
            .show(ui);
        if output.response.changed() {
            self.scripts.dirty = true;
        }
        self.scripts.editor_focused = output.response.has_focus();
        let cursor_char = output.cursor_range.map(|r| r.primary.index.0);
        self.scripts.editor_cursor = cursor_char.map(|c| char_to_byte(&self.scripts.text, c));

        if accept.is_none() && self.scripts.editor_focused {
            if let (Some(comp), Some(cursor_char)) = (self.scripts_completions(), cursor_char) {
                accept = self.scripts_completion_popup(ui, &output, &comp, cursor_char);
            }
        }

        if let Some(index) = accept {
            if let (Some(cursor), Some(comp)) =
                (self.scripts.editor_cursor, self.scripts_completions())
            {
                if let Some(item) = comp.items.get(index).cloned() {
                    let new_cursor = modforge_core::lua::apply_completion(
                        &mut self.scripts.text,
                        cursor,
                        &comp,
                        &item,
                    );
                    self.scripts.dirty = true;
                    self.scripts.editor_cursor = Some(new_cursor);
                    self.scripts.completion_dismissed = None;
                    let char_index = byte_to_char(&self.scripts.text, new_cursor);
                    let range = egui::text::CCursorRange::one(egui::text::CCursor::new(char_index));
                    output.state.cursor.set_char_range(Some(range));
                    output.state.store(ui.ctx(), output.response.id);
                    ui.ctx().request_repaint();
                }
            }
        }
        ui.label(
            egui::RichText::new(
                "Autocomplete: type a name or System. — ↑↓ select, Tab/Enter accept, Esc dismiss",
            )
            .color(MUTED)
            .size(11.0),
        );
    }

    /// Draw the completion popup under the cursor; returns the clicked
    /// item index, if any.
    fn scripts_completion_popup(
        &mut self,
        ui: &egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        comp: &modforge_core::lua::Completions,
        cursor_char: usize,
    ) -> Option<usize> {
        let cursor_rect = output
            .galley
            .pos_from_cursor(egui::text::CCursor::new(cursor_char));
        let mut pos = output.galley_pos + cursor_rect.left_bottom().to_vec2();
        let screen = ui.ctx().content_rect();
        pos.x = pos.x.min(screen.right() - 460.0).max(screen.left());
        if pos.y + 340.0 > screen.bottom() {
            pos.y = (output.galley_pos.y + cursor_rect.top() - 340.0).max(screen.top());
        }
        let selected = self.scripts.completion_selected;
        let start = selected
            .saturating_sub(5)
            .min(comp.items.len().saturating_sub(12));
        let mut hovered: Option<usize> = None;
        let mut clicked: Option<usize> = None;
        egui::Area::new(egui::Id::unique("lua_completion_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(440.0);
                    for (i, item) in comp.items.iter().enumerate().skip(start).take(12) {
                        let mut label = format!("{}  {}", item.insert, item.detail);
                        if label.chars().count() > 64 {
                            label = label.chars().take(63).collect::<String>() + "…";
                        }
                        let resp = ui.selectable_label(
                            i == selected,
                            egui::RichText::new(label).monospace().size(12.5),
                        );
                        if resp.hovered() {
                            hovered = Some(i);
                        }
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                    if let Some(item) = comp.items.get(selected) {
                        if !item.summary.is_empty() {
                            ui.separator();
                            ui.label(egui::RichText::new(&item.summary).color(MUTED).size(12.0));
                        }
                    }
                });
            });
        if let Some(i) = hovered {
            self.scripts.completion_selected = i;
        }
        clicked
    }

    /// Entities (.ent) tab: list, edit, create, and jump to the Lua.
    /// A script path that does not exist yet is a warning with a
    /// "Create script" button, never a rejection — the .ent can be
    /// made first and the Lua second, with made-up names throughout.
    fn entities_section(&mut self, ui: &mut egui::Ui, mod_id: &str) {
        use modforge_core::entities::{default_script_path, normalize_script_path};
        ui.label(
            egui::RichText::new(
                "Entity classes: Data/Entities/<Name>.ent points at a Lua class script. \
                 Names and script paths can be made up — create the .ent first, the script after.",
            )
            .color(MUTED),
        );
        ui.add_space(6.0);
        let entities = self.scripts.entities.clone();
        let known: std::collections::HashSet<String> = self
            .scripts
            .scripts
            .iter()
            .map(|s| s.inner.to_lowercase())
            .collect();
        let mut select: Option<usize> = None;
        let mut save = false;
        let mut create = false;
        let mut open_script = false;
        let mut create_script = false;
        let mut pick_for_edit = false;
        let mut pick_for_new = false;
        ui.horizontal_top(|ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("entities_list")
                .min_scrolled_height(320.0)
                .max_width(340.0)
                .max_height(560.0)
                .show(ui, |ui| {
                    for (i, ent) in entities.iter().enumerate() {
                        let tag = match &ent.script {
                            None => " (no script)",
                            Some(script) if !known.contains(&script.to_lowercase()) => {
                                " (script missing)"
                            }
                            Some(_) if ent.loose.is_none() => " (pak)",
                            Some(_) => "",
                        };
                        let selected = self.scripts.entity_selected == Some(i);
                        if ui
                            .selectable_label(selected, format!("{}{tag}", ent.name))
                            .clicked()
                        {
                            select = Some(i);
                        }
                    }
                    if entities.is_empty() {
                        ui.label(
                            egui::RichText::new("No .ent entities in this mod yet").color(MUTED),
                        );
                    }
                });
            ui.vertical(|ui| {
                if let Some(ent) = self.scripts.entity_selected.and_then(|i| entities.get(i)) {
                    ui.label(egui::RichText::new(&ent.inner).monospace().color(MUTED));
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.scripts.entity_name)
                                .desired_width(300.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Script");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.scripts.entity_script)
                                .hint_text("Scripts/Entities/MyThing.lua (made-up is fine)")
                                .desired_width(420.0),
                        );
                        if ui.button("Pick .lua…").clicked() {
                            pick_for_edit = true;
                        }
                    });
                    ui.checkbox(
                        &mut self.scripts.entity_invisible,
                        "Invisible (editor helper)",
                    );
                    for (attr, value) in &ent.extra_attrs {
                        ui.label(
                            egui::RichText::new(format!("{attr}=\"{value}\" (preserved)"))
                                .color(MUTED)
                                .size(12.0),
                        );
                    }
                    let script = normalize_script_path(&self.scripts.entity_script);
                    match &script {
                        None => {
                            ui.label(
                                egui::RichText::new(
                                    "No script — valid for area/volume-style entities.",
                                )
                                .color(MUTED),
                            );
                        }
                        Some(script) if known.contains(&script.to_lowercase()) => {
                            ui.label(egui::RichText::new("Script is in this mod.").color(SUCCESS));
                        }
                        Some(_) => {
                            ui.label(
                                egui::RichText::new(
                                    "Script not in this mod yet — save the .ent anyway, \
                                     or create the script now.",
                                )
                                .color(WARNING),
                            );
                        }
                    }
                    ui.horizontal(|ui| {
                        if primary_button(ui, "Save .ent").clicked() {
                            save = true;
                        }
                        if let Some(script) = &script {
                            if known.contains(&script.to_lowercase()) {
                                if ui.button("Open script").clicked() {
                                    open_script = true;
                                }
                            } else if ui.button("Create script").clicked() {
                                create_script = true;
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.separator();
                }
                ui.label(egui::RichText::new("New entity").strong().color(TEXT));
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.scripts.new_entity_name)
                            .hint_text("MyThing")
                            .desired_width(300.0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Script");
                    let hint = if self.scripts.new_entity_name.trim().is_empty() {
                        "Scripts/Entities/MyThing.lua".to_owned()
                    } else {
                        default_script_path(self.scripts.new_entity_name.trim())
                    };
                    ui.add(
                        egui::TextEdit::singleline(&mut self.scripts.new_entity_script)
                            .hint_text(hint)
                            .desired_width(420.0),
                    );
                    if ui.button("Pick .lua…").clicked() {
                        pick_for_new = true;
                    }
                });
                ui.label(
                    egui::RichText::new(
                        "Leave Script empty for the default path. The file does not \
                         need to exist yet.",
                    )
                    .color(MUTED)
                    .size(12.0),
                );
                if primary_button(ui, "Create .ent").clicked() {
                    create = true;
                }
            });
        });
        if let Some(i) = select {
            self.scripts.entity_selected = Some(i);
            if let Some(ent) = self.scripts.entities.get(i) {
                self.scripts.entity_name.clone_from(&ent.name);
                self.scripts.entity_script = ent.script.clone().unwrap_or_default();
                self.scripts.entity_invisible = ent.invisible;
            }
        }
        if pick_for_edit {
            if let Some(path) = self.pick_lua_script(mod_id) {
                self.scripts.entity_script = path;
            }
        }
        if pick_for_new {
            if let Some(path) = self.pick_lua_script(mod_id) {
                self.scripts.new_entity_script = path;
            }
        }
        if save {
            self.entity_save(mod_id);
        }
        if create {
            self.entity_create(mod_id);
        }
        if open_script {
            if let Some(script) = normalize_script_path(&self.scripts.entity_script) {
                if !self.scripts_open_inner(&script) {
                    self.warn(format!("{script} is not in this mod"));
                }
            }
        }
        if create_script {
            self.entity_create_script(mod_id);
        }
    }

    /// Optional file picker to connect an existing .lua: a file inside
    /// the mod's Data folder becomes its inner path; a file elsewhere
    /// becomes `Scripts/Entities/<file name>` (copy/create it there).
    fn pick_lua_script(&mut self, mod_id: &str) -> Option<String> {
        let forge = self.forge.as_ref().unwrap();
        let data = mod_folder(&forge.user_config.game_dir, mod_id).join("Data");
        let start = data.join("Scripts");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Pick entity Lua script")
            .add_filter("Lua scripts", &["lua"]);
        if start.is_dir() {
            dialog = dialog.set_directory(&start);
        } else if data.is_dir() {
            dialog = dialog.set_directory(&data);
        }
        let picked = dialog.pick_file()?;
        if let Ok(rel) = picked.strip_prefix(&data) {
            return modforge_core::entities::normalize_script_path(&rel.to_string_lossy());
        }
        let file_name = picked.file_name()?.to_string_lossy().into_owned();
        self.warn(format!(
            "Picked file is outside the mod's Data folder — using \
             Scripts/Entities/{file_name}; copy it there or use Create script"
        ));
        modforge_core::entities::normalize_script_path(&format!("Scripts/Entities/{file_name}"))
    }

    fn entity_save(&mut self, mod_id: &str) {
        use modforge_core::entities::{entity_name_valid, normalize_script_path};
        let Some(selected) = self.scripts.entity_selected else {
            return;
        };
        let Some(mut ent) = self.scripts.entities.get(selected).cloned() else {
            return;
        };
        let name = self.scripts.entity_name.trim().to_owned();
        if !entity_name_valid(&name) {
            self.warn("Entity name is empty or contains path characters".to_owned());
            return;
        }
        ent.name = name;
        ent.script = if self.scripts.entity_script.trim().is_empty() {
            None
        } else {
            let Some(script) = normalize_script_path(&self.scripts.entity_script) else {
                self.warn("Script path escapes the mod (\"..\") — not saved".to_owned());
                return;
            };
            Some(script)
        };
        ent.invisible = self.scripts.entity_invisible;
        let forge = self.forge.as_ref().unwrap();
        // loose .ent saves in place; pak .ent becomes a loose override
        let dest = ent.loose.clone().unwrap_or_else(|| {
            mod_folder(&forge.user_config.game_dir, mod_id)
                .join("Data")
                .join(&ent.inner)
        });
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&dest, ent.render()) {
            Ok(()) => {
                self.success(format!("Saved {}", dest.display()));
                let inner = ent.inner;
                self.scripts_reload();
                self.entity_reselect(&inner);
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    fn entity_create(&mut self, mod_id: &str) {
        use modforge_core::entities::{
            default_script_path, entity_name_valid, normalize_script_path, EntityDef,
        };
        let name = self.scripts.new_entity_name.trim().to_owned();
        if !entity_name_valid(&name) {
            self.warn("Give the entity a name without path characters".to_owned());
            return;
        }
        let script_input = if self.scripts.new_entity_script.trim().is_empty() {
            default_script_path(&name)
        } else {
            self.scripts.new_entity_script.clone()
        };
        let Some(script) = normalize_script_path(&script_input) else {
            self.warn("Script path escapes the mod (\"..\") — not created".to_owned());
            return;
        };
        let forge = self.forge.as_ref().unwrap();
        let dest = mod_folder(&forge.user_config.game_dir, mod_id)
            .join("Data/Entities")
            .join(format!("{name}.ent"));
        if dest.exists() {
            self.warn(format!("{} already exists", dest.display()));
            return;
        }
        let ent = EntityDef {
            inner: format!("Entities/{name}.ent"),
            loose: Some(dest.clone()),
            pak: None,
            name,
            script: Some(script),
            invisible: false,
            extra_attrs: Vec::new(),
        };
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&dest, ent.render()) {
            Ok(()) => {
                self.success(format!(
                    "Created {} — script does not need to exist yet",
                    dest.display()
                ));
                self.scripts.new_entity_name.clear();
                self.scripts.new_entity_script.clear();
                let inner = ent.inner;
                self.scripts_reload();
                self.scripts.show_entities = true;
                self.entity_reselect(&inner);
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Create the selected entity's Lua from the entity template and
    /// open it in the script editor immediately.
    fn entity_create_script(&mut self, mod_id: &str) {
        use modforge_core::entities::{entity_script_template, normalize_script_path};
        let Some(script) = normalize_script_path(&self.scripts.entity_script) else {
            self.warn("No script path to create".to_owned());
            return;
        };
        let forge = self.forge.as_ref().unwrap();
        let dest = mod_folder(&forge.user_config.game_dir, mod_id)
            .join("Data")
            .join(&script);
        if dest.exists() {
            self.warn(format!("{} already exists", dest.display()));
            return;
        }
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let class = self.scripts.entity_name.trim().to_owned();
        match std::fs::write(&dest, entity_script_template(&class)) {
            Ok(()) => {
                self.success(format!("Created {}", dest.display()));
                // reload scripts but stay able to open the new file;
                // scripts_reload clears selections, so reopen by path
                let entity_inner = self
                    .scripts
                    .entity_selected
                    .and_then(|i| self.scripts.entities.get(i))
                    .map(|e| e.inner.clone());
                self.scripts_reload();
                if let Some(inner) = entity_inner {
                    self.entity_reselect(&inner);
                }
                if !self.scripts_open_inner(&script) {
                    self.warn(format!("Created {script} but could not open it"));
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    fn entity_reselect(&mut self, inner: &str) {
        self.scripts.entity_selected = self
            .scripts
            .entities
            .iter()
            .position(|e| e.inner.eq_ignore_ascii_case(inner));
        if let Some(ent) = self
            .scripts
            .entity_selected
            .and_then(|i| self.scripts.entities.get(i))
            .cloned()
        {
            self.scripts.entity_name = ent.name;
            self.scripts.entity_script = ent.script.unwrap_or_default();
            self.scripts.entity_invisible = ent.invisible;
        }
    }

    fn scripts_reload(&mut self) {
        let Some(index) = self.scripts.mod_index else {
            return;
        };
        let forge = self.forge.as_ref().unwrap();
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        let folder = mod_folder(&forge.user_config.game_dir, &m.id);
        self.scripts.scripts = modforge_core::lua::collect_scripts(&folder);
        self.scripts.selected = None;
        self.scripts.text.clear();
        self.scripts.dirty = false;
        self.scripts.editor_cursor = None;
        self.scripts.completion_dismissed = None;
        self.scripts.entities = modforge_core::entities::collect_entities(&folder);
        self.scripts.entity_selected = None;
    }

    /// Open a script in the editor by index into `scripts.scripts`.
    fn scripts_open(&mut self, index: usize) {
        let Some(script) = self.scripts.scripts.get(index).cloned() else {
            return;
        };
        self.scripts.selected = Some(index);
        self.scripts.show_entities = false;
        match script.read() {
            Ok(text) => {
                self.scripts.text = text;
                self.scripts.dirty = false;
                self.scripts.editor_cursor = None;
                self.scripts.completion_dismissed = None;
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Open the script at an inner path (e.g. from an .ent) in the
    /// editor. Returns false when the mod has no such script yet.
    fn scripts_open_inner(&mut self, inner: &str) -> bool {
        if let Some(i) = self
            .scripts
            .scripts
            .iter()
            .position(|s| s.inner.eq_ignore_ascii_case(inner))
        {
            self.scripts_open(i);
            true
        } else {
            false
        }
    }

    fn scripts_new_entry(&mut self) {
        let Some(index) = self.scripts.mod_index else {
            return;
        };
        let forge = self.forge.as_ref().unwrap();
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        let (id, name) = (m.id.clone(), m.name.clone());
        let path = mod_folder(&forge.user_config.game_dir, &id)
            .join("Data/Scripts/Mods")
            .join(format!("{id}.lua"));
        if path.exists() {
            self.warn("Entry point already exists".to_owned());
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&path, modforge_core::lua::entry_point_template(&id, &name)) {
            Ok(()) => {
                self.success(format!("Created {}", path.display()));
                self.scripts_reload();
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    fn scripts_save(&mut self, mod_id: &str) {
        let Some(selected) = self.scripts.selected else {
            return;
        };
        let Some(script) = self.scripts.scripts.get(selected).cloned() else {
            return;
        };
        let forge = self.forge.as_ref().unwrap();
        // loose scripts save in place; pak scripts become a loose override
        // under Data/ (export packs it into data.pak, which wins by path)
        let dest = script.loose.clone().unwrap_or_else(|| {
            mod_folder(&forge.user_config.game_dir, mod_id)
                .join("Data")
                .join(&script.inner)
        });
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&dest, &self.scripts.text) {
            Ok(()) => {
                self.scripts.dirty = false;
                self.success(format!("Saved {}", dest.display()));
                if script.loose.is_none() {
                    self.scripts_reload();
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

fn byte_to_char(text: &str, byte_index: usize) -> usize {
    text[..byte_index.min(text.len())].chars().count()
}

/// Minimal Lua syntax highlighting for the script editor.
fn lua_highlight(source: &str) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    const KEYWORDS: &[&str] = &[
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if",
        "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
    ];
    let font = egui::FontId::monospace(13.0);
    let plain = TextFormat::simple(font.clone(), TEXT);
    let mut job = LayoutJob::default();
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let push = |job: &mut LayoutJob, text: &str, color: egui::Color32| {
        if !text.is_empty() {
            job.append(text, 0.0, TextFormat::simple(font.clone(), color));
        }
    };
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'-' && bytes.get(i + 1) == Some(&b'-') {
            push(&mut job, &source[start..i], TEXT);
            let end = source[i..].find('\n').map_or(source.len(), |n| i + n);
            push(&mut job, &source[i..end], MUTED);
            i = end;
            start = i;
        } else if c == b'"' || c == b'\'' {
            push(&mut job, &source[start..i], TEXT);
            let mut end = i + 1;
            while end < bytes.len() && bytes[end] != c && bytes[end] != b'\n' {
                if bytes[end] == b'\\' {
                    end += 1;
                }
                end += 1;
            }
            let end = (end + 1).min(source.len());
            push(&mut job, &source[i..end], SUCCESS);
            i = end;
            start = i;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut end = i;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if KEYWORDS.contains(&&source[i..end]) {
                push(&mut job, &source[start..i], TEXT);
                push(&mut job, &source[i..end], ACCENT);
                start = end;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    push(&mut job, &source[start..], TEXT);
    let _ = plain;
    job
}
