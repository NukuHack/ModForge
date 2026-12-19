//! Materials page: browse/edit `.mtl` material definitions from
//! the game Data paks, a folder, or a single pak/file. Pak entries
//! are read-only in place (Save as… writes a loose copy); loose
//! files save in place (Ctrl+S).

use super::{
    attr_row, load_button, mod_folder, muted_label, muted_small, pick_file, pick_folder,
    search_field, truncate_ellipsis, vscroll_min, App, JobMsg, PathBuf, ACCENT, MUTED, WARNING,
};
use modforge_core::material::{Material, MaterialChild, MaterialFile};

fn material_mut(file: &mut MaterialFile, index: usize) -> Option<&mut Material> {
    file.material_mut(index)
}

/// Editable attribute rows; returns true when anything changed.
/// `remove` collects the row index to delete after the grid.
fn attr_rows(
    ui: &mut egui::Ui,
    _id_prefix: &str,
    attrs: &mut [(String, String)],
    remove: &mut Option<usize>,
) -> bool {
    // Manual rows, not a Grid: a Grid sizes columns to content,
    // so the value column collapsed to a few chars. Row width
    // captured once (see widgets::attr_row).
    let row_width = ui.available_width();
    let mut changed = false;
    for (i, (name, value)) in attrs.iter_mut().enumerate() {
        let (row_changed, row_remove) = attr_row(ui, row_width, name, value);
        changed |= row_changed;
        if row_remove {
            *remove = Some(i);
        }
    }
    changed
}

impl App {
    pub(super) fn materials_page(&mut self, ui: &mut egui::Ui, generic: bool) {
        self.kind_header(
            ui,
            &self.t("ui_materials"),
            "Browse and edit .mtl materials; pak entries save as a loose copy.",
        );
        ui.horizontal(|ui| {
            let mut source = self.materials.source.mod_index();
            self.mod_selector(ui, "materials_mod", &mut source, true);
            if source != self.materials.source.mod_index() {
                // Selector only picks the source; loading is the
                // Load button in the list area (or Settings).
                self.materials.source = super::MaterialsSource::from_mod_index(source);
            }
            if ui.button("Open folder…").clicked()
                && let Some(dir) = pick_folder()
            {
                let label = dir.display().to_string();
                self.load_materials_from(dir, label);
            }
            if ui.button("Open pak/file…").clicked()
                && let Some(file) = pick_file("Materials", &["pak", "mtl", "zip"])
            {
                let label = file.display().to_string();
                self.load_materials_from(file, label);
            }
            search_field(
                ui,
                &mut self.materials.search,
                "filter path/shader/surface/texture",
                260.0,
                Some("materials_search"),
            );
            let selected = self.materials.selected;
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
        });
        if !self.materials.source_label.is_empty() {
            muted_small(
                ui,
                format!(
                    "{} — {} material file(s){}",
                    self.materials.source_label,
                    self.materials.entries.len(),
                    if self.materials.dirty {
                        " · unsaved changes"
                    } else {
                        ""
                    }
                ),
            );
        }
        ui.add_space(8.0);

        // Filtered indices cached by search text.
        if self
            .materials
            .filter_cache
            .as_ref()
            .is_none_or(|(search, _)| *search != self.materials.search)
        {
            let needle = self.materials.search.clone();
            let indices: Vec<usize> = self
                .materials
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.matches_search(&needle))
                .map(|(i, _)| i)
                .collect();
            self.materials.filter_cache = Some((self.materials.search.clone(), indices));
        }

        let list_height = self.page_list_height(210.0);
        let mut select: Option<usize> = None;
        let mut load_clicked = false;
        ui.horizontal_top(|ui| {
            // Same two-column layout as Items: list ~42% of the
            // page, detail fills the rest. The old fixed 400px
            // list + shrink-wrapped detail jumped around with
            // label lengths and squeezed fields to a few chars.
            let list_width = (ui.available_width() * 0.42).max(280.0);
            let label_chars = (((list_width - 90.0) / 7.0) as usize).clamp(16, 80);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                ui.set_max_width(list_width);
                let entries = &self.materials.entries;
                let selected = self.materials.selected;
                let indices: &[usize] = self
                    .materials
                    .filter_cache
                    .as_ref()
                    .map_or(&[], |(_, indices)| indices);
                if self.materials.loaded_source != Some(self.materials.source) {
                    if load_button(ui, "Load materials") {
                        load_clicked = true;
                    }
                    muted_label(
                        ui,
                        "Nothing loads by itself — Load, open a folder/pak, or Load now in Settings.",
                    );
                } else if indices.is_empty() {
                    muted_label(ui, "No materials match.");
                }
                let row_count = if self.materials.loaded_source == Some(self.materials.source) {
                    indices.len()
                } else {
                    0
                };
                vscroll_min("materials_list", 300.0, list_height).show_rows(
                    ui,
                    24.0,
                    row_count,
                    |ui, range| {
                        for &idx in &indices[range] {
                            let entry = &entries[idx];
                            ui.horizontal(|ui| {
                                let full = entry.collected.inner.clone();
                                if ui
                                    .selectable_label(
                                        selected == Some(idx),
                                        truncate_ellipsis(full.clone(), label_chars, label_chars),
                                    )
                                    .on_hover_text(full)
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
                    },
                );
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if self.materials.loaded_source == Some(self.materials.source) {
                    if generic {
                        match self
                            .materials
                            .selected
                            .and_then(|i| self.materials.entries.get(i))
                        {
                            Some(entry) => {
                                let c = &entry.collected;
                                let file = modforge_core::files::IndexedFile::from_parts(
                                    c.pak.clone(),
                                    c.source.clone(),
                                    c.inner.clone(),
                                    c.size,
                                    c.loose.clone(),
                                );
                                self.generic_detail_ui(ui, list_height, &file);
                            }
                            None => muted_label(ui, "Select a material to inspect it."),
                        }
                    } else {
                        self.material_detail(ui, list_height);
                    }
                } else {
                    muted_label(ui, "Select a material to inspect it.");
                }
            });
        });
        if load_clicked {
            let source = self.materials.source;
            self.load_materials_source(source);
        }
        if let Some(idx) = select {
            self.materials.selected = Some(idx);
            self.materials.material_index = 0;
        }
    }

    fn material_detail(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.materials.selected else {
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
        let novel = entry.collected.file.novel_shapes();
        if !novel.is_empty() {
            ui.label(
                egui::RichText::new(format!("Novel shapes: {}", novel.join(", ")))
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
                let mut remove = None;
                changed |= attr_rows(ui, "material_attrs", &mut material.attrs, &mut remove);
                if let Some(i) = remove {
                    material.attrs.remove(i);
                    changed = true;
                }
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
                            for (ti, texture) in textures.textures.iter_mut().enumerate() {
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
                                let mut remove = None;
                                changed |= attr_rows(
                                    ui,
                                    &format!("texture_attrs_{ti}"),
                                    &mut texture.attrs,
                                    &mut remove,
                                );
                                if let Some(i) = remove {
                                    texture.attrs.remove(i);
                                    changed = true;
                                }
                                if let Some(tex_mod) = &mut texture.tex_mod {
                                    muted_small(ui, "TexMod");
                                    let mut remove = None;
                                    changed |= attr_rows(
                                        ui,
                                        &format!("texmod_attrs_{ti}"),
                                        &mut tex_mod.attrs,
                                        &mut remove,
                                    );
                                    if let Some(i) = remove {
                                        tex_mod.attrs.remove(i);
                                        changed = true;
                                    }
                                }
                            }
                        }
                        MaterialChild::PublicParams(attrs) => {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("PublicParams").strong());
                            let mut remove = None;
                            changed |= attr_rows(ui, "public_params", attrs, &mut remove);
                            if let Some(i) = remove {
                                attrs.remove(i);
                                changed = true;
                            }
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
                            let mut remove = None;
                            changed |= attr_rows(ui, "vertex_deform", attrs, &mut remove);
                            if let Some(i) = remove {
                                attrs.remove(i);
                                changed = true;
                            }
                            for node in children.iter() {
                                muted_small(ui, node.summary());
                            }
                        }
                        MaterialChild::SubMaterials(_) => {}
                        MaterialChild::FeatureSlots(attrs)
                        | MaterialChild::MaterialPropagationFlags(attrs) => {
                            ui.add_space(8.0);
                            let mut remove = None;
                            changed |= attr_rows(ui, "feature_block", attrs, &mut remove);
                            if let Some(i) = remove {
                                attrs.remove(i);
                                changed = true;
                            }
                        }
                        MaterialChild::Decals(decals) => {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!("Decals ({})", decals.decals.len()))
                                    .strong(),
                            );
                            for attrs in &mut decals.decals {
                                let mut remove = None;
                                changed |= attr_rows(ui, "decal", attrs, &mut remove);
                                if let Some(i) = remove {
                                    attrs.remove(i);
                                    changed = true;
                                }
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
            self.open_relation(&super::AttrLink::Texture(file));
        }
        if changed {
            if let Some(entry) = self.materials.entries.get_mut(selected) {
                entry.recompute_dirty();
            }
            self.materials.refresh_dirty();
            self.materials.filter_cache = None;
        }
    }

    /// Load materials for the mod-selector source: base game
    /// Data, or the selected mod's folder (loose + its paks).
    pub fn load_materials_source(&mut self, source: super::MaterialsSource) {
        self.materials.pending_source = Some(source);
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let game_dir = forge.user_config.game_dir.clone();
        if game_dir.trim().is_empty() {
            self.warn("No game directory configured (Settings).".to_owned());
            return;
        }
        match source {
            super::MaterialsSource::BaseGame => {
                let data = modforge_core::paths::data_dir(&game_dir);
                self.load_materials_from(data, format!("{game_dir}/Data"));
            }
            super::MaterialsSource::Mod(index) => {
                let Some(m) = forge.mods.get(index) else {
                    return;
                };
                let folder = mod_folder(&game_dir, &m.id);
                let label = format!("mod {}", m.id);
                self.load_materials_from(folder, label);
            }
        }
    }

    pub fn load_materials_from(&mut self, path: PathBuf, label: String) {
        if let Some(source) = self.materials.pending_source.take() {
            if self.materials.dirty {
                // Put it back: applied on confirm, dropped on cancel
                // only in the sense the selector never moved.
                self.materials.pending_source = Some(source);
            } else {
                self.materials.source = source;
            }
        }
        if self.materials.dirty {
            self.confirm_discard(crate::app::PendingDiscard::LoadMaterials(path, label));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.materials.source;
        self.spawn_job("ui_loading", move |tx| {
            let (entries, skipped) = modforge_core::material::collect_materials(&path);
            // Search haystacks built here, not on the UI thread.
            let entries = entries
                .into_iter()
                .map(super::MaterialEntryState::new)
                .collect();
            let _ = tx.send(JobMsg::MaterialsLoaded(source, label, entries, skipped));
        });
    }

    /// Ctrl+S / Save button: write the selected loose material.
    pub fn save_material(&mut self) {
        let Some(selected) = self.materials.selected else {
            return;
        };
        let Some(entry) = self.materials.entries.get_mut(selected) else {
            return;
        };
        let Some(path) = entry.collected.loose.clone() else {
            self.warn("This material is inside a pak — use Save as… for a loose copy.".to_owned());
            return;
        };
        if !entry.cached_dirty {
            return;
        }
        let text = entry.collected.file.serialize();
        match modforge_core::util::write_xml(&text, &path) {
            Ok(()) => {
                entry.saved_text = Some(text);
                entry.cached_dirty = false;
                self.materials.refresh_dirty();
                self.success(format!("Saved {}", path.display()));
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }

    pub(super) fn save_material_as(&mut self) {
        let Some(selected) = self.materials.selected else {
            return;
        };
        let Some(entry) = self.materials.entries.get_mut(selected) else {
            return;
        };
        let file_name = entry
            .collected
            .inner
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
        let text = entry.collected.file.serialize();
        match modforge_core::util::write_xml(&text, &path) {
            Ok(()) => {
                // Adopt the destination: further saves go there
                // and the entry is clean.
                entry.collected.loose = Some(path.clone());
                entry.saved_text = Some(text);
                entry.cached_dirty = false;
                self.materials.refresh_dirty();
                self.success(format!("Saved {}", path.display()));
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }
}
