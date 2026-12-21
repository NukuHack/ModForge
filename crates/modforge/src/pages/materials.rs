//! Materials page: browse/edit `.mtl` material definitions from
//! the game Data paks, a folder, or a single pak/file. Pak entries
//! are read-only in place (Save as… writes a loose copy); loose
//! files save in place (Ctrl+S).

use super::{
    attr_rows, ensure_filtered, kind_controls, kind_count, kind_status_line, list_column,
    list_column_ui, list_selectable, load_prompt, loading_prompt, muted_label, muted_small,
    stepped_pos, vscroll_min, warning_line, App, BrowserKind, EntryDoc as _, JobMsg, ListKey,
    PathBuf, ACCENT, LOAD_NOTE, MUTED, WARNING,
};
use modforge_core::material::{Material, MaterialChild, MaterialFile};

fn material_mut(file: &mut MaterialFile, index: usize) -> Option<&mut Material> {
    file.material_mut(index)
}

impl App {
    pub(super) fn materials_page(&mut self, ui: &mut egui::Ui) {
        let key = self.list_keyboard(ui, BrowserKind::Materials);
        kind_controls(ui, |ui| {
            let mods: &[modforge_core::model::ModData] =
                self.forge.as_ref().map_or(&[], |f| f.mods.as_slice());
            let labels = super::ModSelectorLabels {
                mod_label: self.t("ui_mod"),
                base_game: self.t("ui_base_game"),
                not_found: self.t("ui_mods_not_Found"),
            };
            let list = &mut self.browser.kinds[BrowserKind::Materials].list;
            let open = super::kind_toolbar(
                ui,
                mods,
                &labels,
                &mut list.pointed,
                &mut list.pending_source,
                &mut list.search,
                &super::KindToolbar {
                    selector_id: "materials_mod",
                    search_hint: "filter path/shader/surface/texture",
                    search_width: 260.0,
                    search_id: "materials_search",
                    file_filter: ("Materials", &["pak", "mtl", "zip"]),
                },
            );
            let selected = self.selected_index(BrowserKind::Materials);
            let can_save = selected
                .and_then(|i| self.materials.entries.get(i))
                .is_some_and(|e| e.collected.loose.is_some() && e.dirty());
            if ui
                .add_enabled(can_save, egui::Button::new("Save"))
                .clicked()
            {
                self.save_material();
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Save as…"))
                .clicked()
            {
                self.save_material_as();
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Copy XML"))
                .clicked()
                && let Some(entry) = selected.and_then(|i| self.materials.entries.get(i))
            {
                ui.ctx().copy_text(entry.collected.file.serialize());
                self.success("Material XML copied.".to_owned());
            }
            if let Some(path) = open {
                let label = path.display().to_string();
                self.load_materials_from(path, label);
            }
        });
        ensure_filtered(
            &mut self.materials.filter_cache,
            &self.browser.kinds[BrowserKind::Materials].list.search,
            &self.materials.entries,
            super::EntryState::matches_search,
        );

        let list_height = self.browser_list_height();
        let indices: super::IndexRows = self
            .materials
            .filter_cache
            .as_ref()
            .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
        let loaded = self.kind_load_state(BrowserKind::Materials).is_loaded();
        let pointed = self.browser.kinds[BrowserKind::Materials]
            .list
            .pointed
            .clone();
        let status = if loaded {
            let label = if self.materials.source_label.is_empty() {
                self.source_label_for(&pointed)
            } else {
                self.materials.source_label.clone()
            };
            format!(
                "{} — {}{}",
                label,
                kind_count(indices.len(), self.materials.entries.len(), "materials"),
                if self.materials.dirty {
                    " · unsaved changes"
                } else {
                    ""
                }
            )
        } else {
            self.not_loaded_status(&pointed, self.materials.loaded_source.as_ref())
        };
        kind_status_line(ui, Some((status.as_str(), MUTED)));
        let mut keyboard_select = false;
        let mut enter = false;
        let mut select: Option<usize> = None;
        if loaded {
            match key {
                Some(ListKey::Up | ListKey::Down) => {
                    let selected = self.selected_index(BrowserKind::Materials);
                    let pos = indices.iter().position(|&i| Some(i) == selected);
                    if let Some(pos) = stepped_pos(pos, indices.len(), key == Some(ListKey::Down)) {
                        self.scroll_list_to("materials_list", pos, 24.0, list_height);
                        keyboard_select = true;
                        select = Some(indices[pos]);
                    }
                }
                Some(ListKey::Enter) => enter = true,
                None => {}
            }
        }
        let mut load_clicked = false;
        let scroll = self.take_list_scroll("materials_list");
        let mut visible = 0..0;
        ui.horizontal_top(|ui| {
            // Same two-column layout as Items: list ~42% of the
            // page, detail fills the rest. The old fixed 400px
            // list + shrink-wrapped detail jumped around with
            // label lengths and squeezed fields to a few chars.
            let (list_width, _) = list_column(ui, 90.0, 16, 80);
            list_column_ui(ui, list_width, |ui| {
                let entries = &self.materials.entries;
                let selected = self.selected_index(BrowserKind::Materials);
                let indices: &[usize] = &indices;
                if !self.kind_load_state(BrowserKind::Materials).is_loaded() {
                    if self.materials.load_gate.is_loading() || self.busy.is_some() {
                        loading_prompt(ui, &self.t("ui_loading"), LOAD_NOTE);
                    } else if load_prompt(ui, "Load materials", LOAD_NOTE) {
                        load_clicked = true;
                    }
                } else if indices.is_empty() {
                    self.empty_list_label(ui, self.materials.entries.len(), "materials");
                }
                let row_count = if self.kind_load_state(BrowserKind::Materials).is_loaded() {
                    indices.len()
                } else {
                    0
                };
                let mut area = vscroll_min("materials_list", 320.0, list_height);
                if let Some(offset) = scroll {
                    area = area.vertical_scroll_offset(offset);
                }
                area.show_rows(ui, 24.0, row_count, |ui, range| {
                    visible = range.clone();
                    for &idx in &indices[range] {
                        let entry = &entries[idx];
                        ui.horizontal(|ui| {
                            let full = &entry.collected.inner;
                            if list_selectable(ui, selected == Some(idx), full, list_width - 90.0)
                                .on_hover_text(full.as_str())
                                .clicked()
                            {
                                select = Some(idx);
                            }
                            if let Some(shader) = entry.collected.file.root.shader() {
                                ui.label(egui::RichText::new(shader).color(MUTED).size(11.0));
                            }
                            if entry.dirty() {
                                ui.label(egui::RichText::new("●").color(WARNING).size(11.0));
                            }
                        });
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if self.kind_load_state(BrowserKind::Materials).is_loaded() {
                    self.material_detail(ui, list_height);
                } else {
                    muted_label(ui, "Select a material to inspect it.");
                }
            });
        });
        self.note_list_visible("materials_list", visible);
        if load_clicked {
            let source = self.browser.kinds[BrowserKind::Materials]
                .list
                .pointed
                .clone();
            self.load_materials_source(&source);
        }
        if let Some(idx) = select {
            self.select_kind_entry(BrowserKind::Materials, idx);
            self.materials.material_index = 0;
            if !keyboard_select {
                self.record_nav();
            }
        }
        if enter && self.selected_index(BrowserKind::Materials).is_some() {
            // Enter toggles the raw section (the typed
            // editor is already the detail pane).
            let expanded = self.browser.kinds[BrowserKind::Materials].raw_expanded;
            self.browser.kinds[BrowserKind::Materials].raw_expanded = !expanded;
        }
    }

    fn material_detail(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.selected_index(BrowserKind::Materials) else {
            muted_label(ui, "Select a material to inspect it.");
            return;
        };
        if selected >= self.materials.entries.len() {
            return;
        }
        // Drafts are taken out so the entry can be borrowed mutably.
        let mut new_attr_name = std::mem::take(&mut self.materials.new_attr_name);
        let mut new_attr_value = std::mem::take(&mut self.materials.new_attr_value);
        let mut new_param_name = std::mem::take(&mut self.materials.new_param_name);
        let mut new_param_value = std::mem::take(&mut self.materials.new_param_value);
        let mut material_index = self.materials.material_index;
        let mut changed = false;
        let mut open_texture: Option<String> = None;

        let raw_dirty = {
            let c = &self.materials.entries[selected].collected;
            let file = modforge_core::files::IndexedFile::from_parts(
                c.pak.clone(),
                c.source.clone(),
                c.inner.clone(),
                c.size,
                c.loose.clone(),
            );
            self.raw_dirty_for(&file)
        };
        let entry = &mut self.materials.entries[selected];
        entry.ensure_saved_text();
        ui.label(
            egui::RichText::new(entry.collected.location())
                .strong()
                .color(ACCENT),
        );
        muted_small(
            ui,
            if entry.collected.loose.is_some() {
                "loose file — Save writes in place"
            } else {
                "inside a pak — Save as… writes a loose copy"
            },
        );
        warning_line(ui, "Novel shapes", &entry.novel);
        warning_line(
            ui,
            "Edited save will drop/move",
            entry.collected.lossy_warnings(),
        );
        if raw_dirty {
            ui.label(
                egui::RichText::new(
                    "Unsaved raw XML edits for this material — save or discard them                      before saving the typed form.",
                )
                .color(WARNING)
                .size(12.0),
            );
        }
        // Sub-material selector.
        let sub_names: Vec<String> = entry
            .collected
            .file
            .materials()
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if i == 0 {
                    "Root".to_owned()
                } else {
                    m.name().unwrap_or("(unnamed)").to_owned()
                }
            })
            .collect();
        if sub_names.len() > 1 {
            ui.horizontal(|ui| {
                for (i, name) in sub_names.iter().enumerate() {
                    if ui.selectable_label(material_index == i, name).clicked() {
                        material_index = i;
                    }
                }
            });
        }
        if material_index >= sub_names.len() {
            material_index = 0;
        }

        egui::ScrollArea::vertical()
            .id_salt("material_detail")
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let Some(material) = material_mut(&mut entry.collected.file, material_index) else {
                    return;
                };
                ui.label(egui::RichText::new("Attributes").strong());
                changed |= attr_rows(ui, &mut material.attrs);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut new_attr_name)
                            .hint_text("new attribute")
                            .desired_width(220.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut new_attr_value)
                            .hint_text("value")
                            .desired_width(220.0),
                    );
                    if ui.button("Add attribute").clicked()
                        && modforge_core::util::is_xml_name(new_attr_name.trim())
                    {
                        material
                            .set_attr(new_attr_name.trim(), std::mem::take(&mut new_attr_value));
                        new_attr_name.clear();
                        changed = true;
                    }
                });

                for child in &mut material.children {
                    match child {
                        MaterialChild::Textures(textures) => {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("Textures").strong());
                            for texture in &mut textures.textures {
                                // Texture file is a clickable
                                // relation to Browser Textures.
                                let file = texture.file().unwrap_or("").to_owned();
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} —",
                                            texture.map().unwrap_or("?")
                                        ))
                                        .color(ACCENT),
                                    );
                                    if !file.is_empty()
                                        && ui
                                            .link(&file)
                                            .on_hover_text("Open in Browser Textures")
                                            .clicked()
                                    {
                                        open_texture = Some(file.clone());
                                    }
                                });
                                changed |= attr_rows(ui, &mut texture.attrs);
                                if let Some(tex_mod) = &mut texture.tex_mod {
                                    muted_small(ui, "TexMod");
                                    changed |= attr_rows(ui, &mut tex_mod.attrs);
                                }
                            }
                        }
                        MaterialChild::PublicParams(attrs) => {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("PublicParams").strong());
                            changed |= attr_rows(ui, attrs);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut new_param_name)
                                        .hint_text("new param")
                                        .desired_width(220.0),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut new_param_value)
                                        .hint_text("value")
                                        .desired_width(220.0),
                                );
                                if ui.button("Add param").clicked()
                                    && modforge_core::util::is_xml_name(new_param_name.trim())
                                {
                                    let name = new_param_name.trim().to_owned();
                                    let value = std::mem::take(&mut new_param_value);
                                    match attrs.iter_mut().find(|(n, _)| *n == name) {
                                        Some(slot) => slot.1 = value,
                                        None => attrs.push((name, value)),
                                    }
                                    new_param_name.clear();
                                    changed = true;
                                }
                            });
                        }
                        MaterialChild::VertexDeform { attrs, children } => {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("VertexDeform").strong());
                            changed |= attr_rows(ui, attrs);
                            for node in children.iter() {
                                muted_small(ui, node.summary());
                            }
                        }
                        MaterialChild::SubMaterials(_) => {}
                        MaterialChild::FeatureSlots(attrs)
                        | MaterialChild::MaterialPropagationFlags(attrs) => {
                            ui.add_space(8.0);
                            changed |= attr_rows(ui, attrs);
                        }
                        MaterialChild::Decals(decals) => {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!("Decals ({})", decals.decals.len()))
                                    .strong(),
                            );
                            for attrs in &mut decals.decals {
                                changed |= attr_rows(ui, attrs);
                            }
                        }
                        MaterialChild::Unknown(node) => {
                            ui.add_space(8.0);
                            muted_small(ui, format!("Preserved as-is: {}", node.summary()));
                        }
                    }
                }
            });

        self.materials.material_index = material_index;
        self.materials.new_attr_name = new_attr_name;
        self.materials.new_attr_value = new_attr_value;
        self.materials.new_param_name = new_param_name;
        self.materials.new_param_value = new_param_value;
        if let Some(file) = open_texture {
            self.goto_relation(&super::AttrLink::Texture(file));
        }
        if changed {
            if let Some(entry) = self.materials.entries.get_mut(selected) {
                entry.recompute_dirty();
            }
            self.materials.refresh_dirty();
            self.materials.filter_cache = None;
        }
        // Raw section: the .mtl as a plain file (XML tree /
        // text / hex, clone/extract/copy path) under the
        // typed form — same list, selection and search.
        if let Some(entry) = self.materials.entries.get(selected) {
            let c = &entry.collected;
            let file = modforge_core::files::IndexedFile::from_parts(
                c.pak.clone(),
                c.source.clone(),
                c.inner.clone(),
                c.size,
                c.loose.clone(),
            );
            let typed_dirty = entry.dirty();
            self.raw_section_ui(
                ui,
                super::RawSection {
                    kind: BrowserKind::Materials,
                    height,
                    hex_only: false,
                    actions: super::RawActions::Full,
                    typed_dirty,
                },
                &file,
            );
        }
    }

    /// Load materials for the mod-selector source: base game
    /// Data, or the selected mod's folder (loose + its paks).
    pub fn load_materials_source(&mut self, source: &super::PageSource) {
        self.browser.kinds[BrowserKind::Materials]
            .list
            .pending_source = Some(source.clone());
        if let Some((path, label)) = self.resolve_load_source(source) {
            self.load_materials_from(path, label);
        }
    }

    pub fn load_materials_from(&mut self, path: PathBuf, label: String) {
        let list = &mut self.browser.kinds[BrowserKind::Materials].list;
        super::take_pending_source(
            &mut list.pending_source,
            &mut list.pointed,
            self.materials.dirty,
            self.discard_confirmed,
        );
        if (self.materials.dirty || self.files.dirty()) && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::LoadMaterials(path, label));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.browser.kinds[BrowserKind::Materials]
            .list
            .pointed
            .clone();
        let discard_fingerprint = if self.discard_confirmed {
            self.materials.dirty_fingerprint(&self.files)
        } else {
            None
        };
        crate::jobs::spawn_gated!(self, self.materials.load_gate, source, |token, tx| {
            let (entries, skipped) = modforge_core::material::collect_materials(&path);
            // Search haystacks built here, not on the UI thread.
            let entries = entries
                .into_iter()
                .map(super::MaterialEntryState::new)
                .collect();
            let _ = tx.send(JobMsg::MaterialsLoaded(
                token,
                label,
                entries,
                skipped,
                discard_fingerprint,
            ));
        });
    }

    /// Ctrl+S / Save button: write the selected loose material.
    pub fn save_material(&mut self) {
        let Some(selected) = self.selected_index(BrowserKind::Materials) else {
            return;
        };
        if let Some(entry) = self.materials.entries.get(selected) {
            let c = &entry.collected;
            let file = modforge_core::files::IndexedFile::from_parts(
                c.pak.clone(),
                c.source.clone(),
                c.inner.clone(),
                c.size,
                c.loose.clone(),
            );
            if self.raw_dirty_for(&file) {
                self.warn(
                    "Unsaved raw XML edits for this material — save or discard them first."
                        .to_owned(),
                );
                return;
            }
        }
        let Some(entry) = self.materials.entries.get_mut(selected) else {
            return;
        };
        match entry.save_loose() {
            super::EntrySave::Idle => {}
            super::EntrySave::PakOnly => {
                self.warn(
                    "This material is inside a pak — use Save as… for a loose copy.".to_owned(),
                );
            }
            super::EntrySave::Saved { path, lossy } => {
                self.materials.refresh_dirty();
                self.invalidate_previews();
                self.success(super::EntrySave::saved_message(&path, &lossy));
            }
            super::EntrySave::Failed(path, e) => {
                self.error(format!("Cannot save {}: {e}", path.display()));
            }
        }
    }

    pub(super) fn save_material_as(&mut self) {
        let Some(selected) = self.selected_index(BrowserKind::Materials) else {
            return;
        };
        let Some(entry) = self.materials.entries.get_mut(selected) else {
            return;
        };
        let file_name = entry
            .collected
            .inner_path()
            .rsplit('/')
            .next()
            .unwrap_or("material.mtl")
            .to_owned();
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Material", &["mtl"])
            .set_file_name(&file_name)
            .save_file()
        else {
            return;
        };
        match entry.save_as(path) {
            super::EntrySave::Saved { path, lossy } => {
                self.materials.refresh_dirty();
                self.invalidate_previews();
                self.success(super::EntrySave::saved_message(&path, &lossy));
            }
            super::EntrySave::Failed(path, e) => {
                self.error(format!("Cannot save {}: {e}", path.display()));
            }
            super::EntrySave::Idle | super::EntrySave::PakOnly => {}
        }
    }
}
