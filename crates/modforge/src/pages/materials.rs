//! Materials page: browse/edit `.mtl` material definitions from
//! the game Data paks, a folder, or a single pak/file. Pak entries
//! are read-only in place (Save as… writes a loose copy); loose
//! files save in place (Ctrl+S).

use super::{
    attr_rows, muted_label, muted_small, warning_line, App, BrowserKind, EntryDoc as _, JobMsg,
    PathBuf, ACCENT, WARNING,
};
use modforge_core::material::{Material, MaterialChild, MaterialFile};
use modforge_core::pak::Collected as _;

fn material_mut(file: &mut MaterialFile, index: usize) -> Option<&mut Material> {
    file.material_mut(index)
}

struct MaterialsKind;

impl super::entry_page::EntryKind for MaterialsKind {
    type Doc = modforge_core::material::CollectedMaterial;
    const KIND: BrowserKind = BrowserKind::Materials;
    const TOOLBAR: super::KindToolbar<'static> = super::KindToolbar {
        selector_id: "materials_mod",
        search_hint: "filter path/shader/surface/texture",
        search_width: 260.0,
        search_id: "materials_search",
        file_filter: ("Materials", &["pak", "mtl", "zip"]),
    };
    const LIST_ID: &'static str = "materials_list";
    const DETAIL_ID: &'static str = "materials_detail_scroll";
    const NOUN: &'static str = "materials";
    const LOAD_LABEL: &'static str = "Load materials";
    const EMPTY_DETAIL: &'static str = "Select a material to inspect it.";
    const COPY_DONE: &'static str = "Material XML copied.";
    const RAW_DIRTY_WARN: &'static str =
        "Unsaved raw XML edits for this material — save or discard them first.";
    const PAK_WARN: &'static str = "This material is inside a pak — use Save as… for a loose copy.";
    const SAVE_AS_FILTER: (&'static str, &'static [&'static str]) = ("Material", &["mtl"]);
    const SAVE_AS_DEFAULT_NAME: &'static str = "material.mtl";
    const FINGERPRINT_PREFIX: &'static str = "material";
    const RAW_ACTIONS: super::RawActions = super::RawActions::Full;

    fn pane(app: &App) -> &super::EntryPane<Self::Doc> {
        &app.materials.pane
    }
    fn pane_mut(app: &mut App) -> &mut super::EntryPane<Self::Doc> {
        &mut app.materials.pane
    }
    fn badge(entry: &super::EntryState<Self::Doc>) -> Option<String> {
        entry.collected.file.root.shader().map(str::to_owned)
    }
    fn collect(
        path: &std::path::Path,
        held: Option<&modforge_core::held_kinds::HeldSnapshot>,
    ) -> (Vec<super::EntryState<Self::Doc>>, usize) {
        let (entries, mut skipped) = modforge_core::material::collect_materials(path);
        let entries = match held {
            Some(snap) => {
                if !path.exists() {
                    skipped = 0;
                }
                let (entries, held_skipped) =
                    modforge_core::held_kinds::merge_held_materials(entries, snap);
                skipped += held_skipped;
                entries
            }
            None => entries,
        };
        (
            entries
                .into_iter()
                .map(super::MaterialEntryState::new)
                .collect(),
            skipped,
        )
    }
    fn loaded_msg(
        token: super::LoadToken<super::PageSource>,
        label: String,
        entries: Vec<super::EntryState<Self::Doc>>,
        skipped: usize,
        discard_fingerprint: Option<String>,
    ) -> JobMsg {
        JobMsg::MaterialsLoaded(token, label, entries, skipped, discard_fingerprint)
    }
    fn pending_discard(path: PathBuf, label: String) -> crate::app::PendingDiscard {
        crate::app::PendingDiscard::LoadMaterials(path, label)
    }
    fn detail(app: &mut App, ui: &mut egui::Ui, height: f32) {
        app.material_detail(ui, height);
    }
    fn on_select(app: &mut App) {
        app.materials.material_index = 0;
    }
}

impl App {
    pub(super) fn materials_page(&mut self, ui: &mut egui::Ui) {
        super::entry_page::entry_page::<MaterialsKind>(self, ui);
    }

    pub fn load_materials_source(&mut self, source: &super::PageSource) {
        <MaterialsKind as super::entry_page::EntryKind>::load_source(self, source);
    }
    pub fn load_materials_from(&mut self, path: PathBuf, label: String) {
        <MaterialsKind as super::entry_page::EntryKind>::load_from(self, path, label);
    }
    /// Ctrl+S / Save button: write the selected loose material.
    pub fn save_material(&mut self) {
        <MaterialsKind as super::entry_page::EntryKind>::save(self);
    }

    fn material_detail(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.selected_index(BrowserKind::Materials) else {
            muted_label(ui, "Select a material to inspect it.");
            return;
        };
        if selected >= self.materials.entries.len() {
            return;
        }
        if <MaterialsKind as super::entry_page::EntryKind>::text_mode_ui(self, ui, selected) {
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
            let file = c.indexed_file();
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
        warning_line(ui, "Novel shapes", entry.novel_shapes());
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
        // Sub-material selector over borrowed names (a fresh
        // Vec<String> of cloned names per frame before).
        let sub_count = entry.collected.file.material_count();
        if sub_count > 1 {
            ui.horizontal(|ui| {
                for (i, material) in entry.collected.file.materials().enumerate() {
                    let name = if i == 0 {
                        "Root"
                    } else {
                        material.name().unwrap_or("(unnamed)")
                    };
                    if ui.selectable_label(material_index == i, name).clicked() {
                        material_index = i;
                    }
                }
            });
        }
        if material_index >= sub_count {
            material_index = 0;
        }

        // Typed form flows in the detail pane scroll.
        {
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
                    material.set_attr(new_attr_name.trim(), std::mem::take(&mut new_attr_value));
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
        }

        self.materials.material_index = material_index;
        self.materials.new_attr_name = new_attr_name;
        self.materials.new_attr_value = new_attr_value;
        self.materials.new_param_name = new_param_name;
        self.materials.new_param_value = new_param_value;
        if let Some(file) = open_texture {
            self.goto_relation(&super::AttrLink::Texture(file));
        }
        if changed {
            self.materials.mark_changed(selected);
        }
        // Raw section under the typed form.
        <MaterialsKind as super::entry_page::EntryKind>::raw_section(self, ui, height, selected);
    }
}
