//! ADB page: browse/edit `.adb` Mannequin animation databases
//! from the game Data paks, a folder, or a single pak/file.
//! Pak entries are read-only in place (Save as… / Clone into
//! mod writes a loose copy); loose files save in place (Ctrl+S).
//! Same layout and loading rules as Materials/Files: picking a
//! source loads nothing, the Load button (or Settings) does.

use super::{
    attr_row, ensure_filtered, kind_controls, kind_status_line, load_prompt, mod_folder,
    muted_label, muted_small, pick_file, pick_folder, search_field, truncate_ellipsis, vscroll_min,
    App, JobMsg, PathBuf, PendingFileWrite, ACCENT, MUTED, WARNING,
};
use modforge_core::adb::{
    AnimDb, AnimEntry, Animation, BlendTiming, BlendVariant, Fragment, FragmentBlend,
    FragmentGroupChild, Layer, ProcEntry, Procedural, ProceduralParam,
};

/// Editable attribute rows over a projected `(name, value)` vec;
/// returns true when anything changed (edit or remove).
fn edit_attrs(ui: &mut egui::Ui, attrs: &mut Vec<(String, String)>) -> bool {
    let row_width = ui.available_width();
    let mut changed = false;
    let mut remove = None;
    for (i, (name, value)) in attrs.iter_mut().enumerate() {
        let (row_changed, row_remove) = attr_row(ui, row_width, name, value);
        changed |= row_changed;
        if row_remove {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        attrs.remove(i);
        changed = true;
    }
    changed
}

/// Project typed fields + extra attrs into one editable vec.
fn project(typed: &[(&str, &Option<String>)], extra: &[(String, String)]) -> Vec<(String, String)> {
    typed
        .iter()
        .filter_map(|(name, value)| value.as_ref().map(|v| ((*name).to_owned(), v.clone())))
        .chain(extra.iter().cloned())
        .collect()
}

/// Split an edited vec back into typed fields + extra attrs.
/// A renamed known attribute simply becomes an extra attr.
fn unproject(
    attrs: Vec<(String, String)>,
    typed: &mut [(&str, &mut Option<String>)],
    extra: &mut Vec<(String, String)>,
) {
    for (_, slot) in typed.iter_mut() {
        **slot = None;
    }
    extra.clear();
    for (name, value) in attrs {
        match typed.iter_mut().find(|(known, _)| *known == name) {
            Some((_, slot)) => **slot = Some(value),
            None => extra.push((name, value)),
        }
    }
}

fn root_attrs(db: &AnimDb) -> Vec<(String, String)> {
    project(
        &[("FragDef", &db.frag_def), ("TagDef", &db.tag_def)],
        &db.extra_attrs,
    )
}

fn apply_root_attrs(db: &mut AnimDb, attrs: Vec<(String, String)>) {
    let mut typed: [(&str, &mut Option<String>); 2] =
        [("FragDef", &mut db.frag_def), ("TagDef", &mut db.tag_def)];
    // extra_attrs borrowed separately below via split: unproject
    // needs both, so move extra out first.
    let mut extra = std::mem::take(&mut db.extra_attrs);
    unproject(attrs, &mut typed, &mut extra);
    db.extra_attrs = extra;
}

fn fragment_attrs(fragment: &Fragment) -> Vec<(String, String)> {
    project(
        &[
            ("BlendOutDuration", &fragment.blend_out_duration),
            ("GUID", &fragment.guid),
            ("Tags", &fragment.tags),
            ("FragTags", &fragment.frag_tags),
            ("selectTime", &fragment.select_time),
            ("startTime", &fragment.start_time),
            ("enterTime", &fragment.enter_time),
        ],
        &fragment.extra_attrs,
    )
}

fn apply_fragment_attrs(fragment: &mut Fragment, attrs: Vec<(String, String)>) {
    let mut extra = std::mem::take(&mut fragment.extra_attrs);
    let mut typed: [(&str, &mut Option<String>); 7] = [
        ("BlendOutDuration", &mut fragment.blend_out_duration),
        ("GUID", &mut fragment.guid),
        ("Tags", &mut fragment.tags),
        ("FragTags", &mut fragment.frag_tags),
        ("selectTime", &mut fragment.select_time),
        ("startTime", &mut fragment.start_time),
        ("enterTime", &mut fragment.enter_time),
    ];
    unproject(attrs, &mut typed, &mut extra);
    fragment.extra_attrs = extra;
}

fn blend_timing_attrs(timing: &BlendTiming) -> Vec<(String, String)> {
    project(
        &[
            ("ExitTime", &timing.exit_time),
            ("StartTime", &timing.start_time),
            ("Duration", &timing.duration),
            ("terminal", &timing.terminal),
        ],
        &timing.extra_attrs,
    )
}

fn apply_blend_timing_attrs(timing: &mut BlendTiming, attrs: Vec<(String, String)>) {
    let mut extra = std::mem::take(&mut timing.extra_attrs);
    let mut typed: [(&str, &mut Option<String>); 4] = [
        ("ExitTime", &mut timing.exit_time),
        ("StartTime", &mut timing.start_time),
        ("Duration", &mut timing.duration),
        ("terminal", &mut timing.terminal),
    ];
    unproject(attrs, &mut typed, &mut extra);
    timing.extra_attrs = extra;
}

/// Required-string typed field (`name`, `type`, `from`, …):
/// projected always (even empty), applied back or defaulted.
fn required_attrs(
    typed: &[(&str, &str)],
    optional: &[(&str, &Option<String>)],
    extra: &[(String, String)],
) -> Vec<(String, String)> {
    typed
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .chain(project(optional, extra))
        .collect()
}

fn apply_required(
    attrs: Vec<(String, String)>,
    required: &mut [(&str, &mut String)],
    optional: &mut [(&str, &mut Option<String>)],
    extra: &mut Vec<(String, String)>,
) {
    for (_, slot) in required.iter_mut() {
        slot.clear();
    }
    for (_, slot) in optional.iter_mut() {
        **slot = None;
    }
    extra.clear();
    for (name, value) in attrs {
        if let Some((_, slot)) = required.iter_mut().find(|(known, _)| *known == name) {
            **slot = value;
        } else if let Some((_, slot)) = optional.iter_mut().find(|(known, _)| *known == name) {
            **slot = Some(value);
        } else {
            extra.push((name, value));
        }
    }
}

/// Add-attribute row shared by root/fragment editors. Returns
/// the validated `(name, value)` to append, if clicked.
fn add_attr_row(
    ui: &mut egui::Ui,
    draft_name: &mut String,
    draft_value: &mut String,
) -> Option<(String, String)> {
    let mut added = None;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(draft_name)
                .hint_text("new attribute")
                .desired_width(220.0),
        );
        ui.add(
            egui::TextEdit::singleline(draft_value)
                .hint_text("value")
                .desired_width(220.0),
        );
        if ui.button("Add attribute").clicked()
            && modforge_core::util::is_xml_name(draft_name.trim())
        {
            added = Some((draft_name.trim().to_owned(), std::mem::take(draft_value)));
            draft_name.clear();
        }
    });
    added
}

fn animation_ui(ui: &mut egui::Ui, animation: &mut Animation) -> bool {
    let mut attrs = required_attrs(
        &[("name", &animation.name)],
        &[("flags", &animation.flags)],
        &animation.extra_attrs,
    );
    if !edit_attrs(ui, &mut attrs) {
        return false;
    }
    let mut extra = std::mem::take(&mut animation.extra_attrs);
    apply_required(
        attrs,
        &mut [("name", &mut animation.name)],
        &mut [("flags", &mut animation.flags)],
        &mut extra,
    );
    animation.extra_attrs = extra;
    true
}

fn procedural_ui(ui: &mut egui::Ui, procedural: &mut Procedural) -> bool {
    let mut changed = false;
    let mut attrs = required_attrs(&[("type", &procedural.kind)], &[], &procedural.extra_attrs);
    if edit_attrs(ui, &mut attrs) {
        let mut extra = std::mem::take(&mut procedural.extra_attrs);
        apply_required(
            attrs,
            &mut [("type", &mut procedural.kind)],
            &mut [],
            &mut extra,
        );
        procedural.extra_attrs = extra;
        changed = true;
    }
    for param in &mut procedural.params {
        muted_small(ui, format!("param <{}>", param.name));
        changed |= param_ui(ui, param);
    }
    for node in &procedural.extra_children {
        muted_small(ui, format!("Preserved as-is: {}", node.summary()));
    }
    changed
}

fn param_ui(ui: &mut egui::Ui, param: &mut ProceduralParam) -> bool {
    let mut attrs = required_attrs(
        &[("name", &param.name)],
        &[("value", &param.value)],
        &param.extra_attrs,
    );
    // The param element tag is its name in the file; the
    // projected "name" row edits that tag.
    if !edit_attrs(ui, &mut attrs) {
        return false;
    }
    let mut extra = std::mem::take(&mut param.extra_attrs);
    apply_required(
        attrs,
        &mut [("name", &mut param.name)],
        &mut [("value", &mut param.value)],
        &mut extra,
    );
    param.extra_attrs = extra;
    true
}

fn blend_timing_ui(ui: &mut egui::Ui, timing: &mut BlendTiming) -> bool {
    let mut attrs = blend_timing_attrs(timing);
    if !edit_attrs(ui, &mut attrs) {
        return false;
    }
    apply_blend_timing_attrs(timing, attrs);
    true
}

fn fragment_ui(
    ui: &mut egui::Ui,
    fragment: &mut Fragment,
    draft_name: &mut String,
    draft_value: &mut String,
) -> bool {
    let mut changed = false;
    let mut attrs = fragment_attrs(fragment);
    if edit_attrs(ui, &mut attrs) {
        apply_fragment_attrs(fragment, attrs);
        changed = true;
    }
    if let Some((name, value)) = add_attr_row(ui, draft_name, draft_value) {
        let mut attrs = fragment_attrs(fragment);
        attrs.push((name, value));
        apply_fragment_attrs(fragment, attrs);
        changed = true;
    }
    for layer in &mut fragment.layers {
        match layer {
            Layer::Anim(layer) => {
                ui.label(egui::RichText::new("AnimLayer").strong().color(ACCENT));
                for entry in &mut layer.entries {
                    match entry {
                        AnimEntry::Blend(timing) => {
                            muted_small(ui, "Blend");
                            changed |= blend_timing_ui(ui, timing);
                        }
                        AnimEntry::Animation(animation) => {
                            muted_small(ui, "Animation");
                            changed |= animation_ui(ui, animation);
                        }
                        AnimEntry::Unknown(node) => {
                            muted_small(ui, format!("Preserved as-is: {}", node.summary()));
                        }
                    }
                }
            }
            Layer::Proc(layer) => {
                ui.label(egui::RichText::new("ProcLayer").strong().color(ACCENT));
                for entry in &mut layer.entries {
                    match entry {
                        ProcEntry::Blend(timing) => {
                            muted_small(ui, "Blend");
                            changed |= blend_timing_ui(ui, timing);
                        }
                        ProcEntry::Procedural(procedural) => {
                            muted_small(ui, "Procedural");
                            changed |= procedural_ui(ui, procedural);
                        }
                        ProcEntry::Unknown(node) => {
                            muted_small(ui, format!("Preserved as-is: {}", node.summary()));
                        }
                    }
                }
            }
            Layer::Unknown(node) => {
                muted_small(ui, format!("Preserved as-is: {}", node.summary()));
            }
        }
    }
    changed
}

fn blend_ui(
    ui: &mut egui::Ui,
    blend: &mut FragmentBlend,
    draft_name: &mut String,
    draft_value: &mut String,
) -> bool {
    let mut changed = false;
    let mut attrs = required_attrs(
        &[("from", &blend.from), ("to", &blend.to)],
        &[],
        &blend.extra_attrs,
    );
    if edit_attrs(ui, &mut attrs) {
        let mut extra = std::mem::take(&mut blend.extra_attrs);
        apply_required(
            attrs,
            &mut [("from", &mut blend.from), ("to", &mut blend.to)],
            &mut [],
            &mut extra,
        );
        blend.extra_attrs = extra;
        changed = true;
    }
    for (vi, variant) in blend.variants.iter_mut().enumerate() {
        let title = format!(
            "Variant {vi}: {} → {}{}",
            variant.from,
            variant.to,
            variant
                .from_frag
                .as_ref()
                .map_or_else(String::new, |f| format!(" (fromFrag {f})"))
        );
        egui::CollapsingHeader::new(title)
            .id_salt(("adb_variant", vi, &variant.from, &variant.to))
            .show(ui, |ui| {
                changed |= variant_ui(ui, variant, draft_name, draft_value);
            });
    }
    for node in &blend.extra_children {
        muted_small(ui, format!("Preserved as-is: {}", node.summary()));
    }
    changed
}

fn variant_ui(
    ui: &mut egui::Ui,
    variant: &mut BlendVariant,
    draft_name: &mut String,
    draft_value: &mut String,
) -> bool {
    let mut changed = false;
    let mut attrs = required_attrs(
        &[("from", &variant.from), ("to", &variant.to)],
        &[("fromFrag", &variant.from_frag)],
        &variant.extra_attrs,
    );
    if edit_attrs(ui, &mut attrs) {
        let mut extra = std::mem::take(&mut variant.extra_attrs);
        apply_required(
            attrs,
            &mut [("from", &mut variant.from), ("to", &mut variant.to)],
            &mut [("fromFrag", &mut variant.from_frag)],
            &mut extra,
        );
        variant.extra_attrs = extra;
        changed = true;
    }
    for fragment in &mut variant.fragments {
        changed |= fragment_ui(ui, fragment, draft_name, draft_value);
    }
    for node in &variant.extra_children {
        muted_small(ui, format!("Preserved as-is: {}", node.summary()));
    }
    changed
}

impl App {
    pub(super) fn adb_page(&mut self, ui: &mut egui::Ui, generic: bool) {
        self.kind_header(
            ui,
            &self.t("ui_adb"),
            "Browse and edit .adb Mannequin animation databases.",
        );
        kind_controls(ui, |ui| {
            let mut source = self.adb.source.mod_index();
            let custom = self.adb.source.custom_label();
            let picked = self.mod_selector(ui, "adb_mod", &mut source, true, custom.as_deref());
            if picked {
                // Selector only picks the source; loading is the
                // Load button in the list area (or Settings).
                // The click matters: picking Base game over a
                // Custom source leaves `source` at None.
                self.adb.source = super::AdbSource::from_mod_index(source);
            }
            if ui.button("Open folder…").clicked()
                && let Some(dir) = pick_folder()
            {
                let label = dir.display().to_string();
                self.adb.pending_source = Some(super::PageSource::Custom(dir.clone()));
                self.load_adb_from(dir, label);
            }
            if ui.button("Open pak/file…").clicked()
                && let Some(file) = pick_file("Animation databases", &["pak", "adb", "zip"])
            {
                let label = file.display().to_string();
                self.adb.pending_source = Some(super::PageSource::Custom(file.clone()));
                self.load_adb_from(file, label);
            }
            search_field(
                ui,
                &mut self.adb.search,
                "filter path/group/animation",
                260.0,
                Some("adb_search"),
            );
            let selected = self.adb.selected;
            let can_save = selected
                .and_then(|i| self.adb.entries.get(i))
                .is_some_and(|e| e.collected.loose.is_some() && e.dirty());
            if ui
                .add_enabled(can_save, egui::Button::new("Save"))
                .clicked()
            {
                self.save_adb();
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Save as…"))
                .clicked()
            {
                self.save_adb_as();
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Copy XML"))
                .clicked()
                && let Some(entry) = selected.and_then(|i| self.adb.entries.get(i))
            {
                ui.ctx().copy_text(entry.collected.db.serialize());
                self.success("ADB XML copied.".to_owned());
            }
        });
        let status = (!self.adb.source_label.is_empty()).then(|| {
            format!(
                "{} — {} .adb file(s){}",
                self.adb.source_label,
                self.adb.entries.len(),
                if self.adb.dirty {
                    " · unsaved changes"
                } else {
                    ""
                }
            )
        });
        kind_status_line(ui, status.as_deref().map(|t| (t, MUTED)));

        ensure_filtered(
            &mut self.adb.filter_cache,
            &self.adb.search,
            &self.adb.entries,
            super::EntryState::matches_search,
        );

        let list_height = self.page_list_height(210.0);
        let mut select: Option<usize> = None;
        let mut load_clicked = false;
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            let label_chars = (((list_width - 90.0) / 7.0) as usize).clamp(16, 80);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                ui.set_max_width(list_width);
                let entries = &self.adb.entries;
                let selected = self.adb.selected;
                let indices: &[usize] = self
                    .adb
                    .filter_cache
                    .as_ref()
                    .map_or(&[], |(_, indices)| indices);
                if self.adb.loaded_source.as_ref() != Some(&self.adb.source) {
                    if load_prompt(
                        ui,
                        "Load adb",
                        "Nothing loads by itself — Load, open a folder/pak, or Load now in Settings.",
                    ) {
                        load_clicked = true;
                    }
                } else if indices.is_empty() {
                    muted_label(ui, "No .adb files match.");
                }
                let row_count = if self.adb.loaded_source.as_ref() == Some(&self.adb.source) {
                    indices.len()
                } else {
                    0
                };
                vscroll_min("adb_list", 320.0, list_height).show_rows(
                    ui,
                    24.0,
                    row_count,
                    |ui, range| {
                        for &idx in &indices[range] {
                            let entry = &entries[idx];
                            ui.horizontal(|ui| {
                                let full = &entry.collected.inner;
                                if ui
                                    .selectable_label(
                                        selected == Some(idx),
                                        &*truncate_ellipsis(full.into(), label_chars, label_chars),
                                    )
                                    .on_hover_text(full.as_str())
                                    .clicked()
                                {
                                    select = Some(idx);
                                }
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} frag",
                                        entry.collected.db.fragment_count()
                                    ))
                                    .color(MUTED)
                                    .size(11.0),
                                );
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
                if self.adb.loaded_source.as_ref() == Some(&self.adb.source) {
                    if generic {
                        match self.adb.selected.and_then(|i| self.adb.entries.get(i)) {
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
                            None => muted_label(ui, "Select an .adb file to inspect it."),
                        }
                    } else {
                        self.adb_detail(ui, list_height);
                    }
                } else {
                    muted_label(ui, "Select an .adb file to inspect it.");
                }
            });
        });
        if load_clicked {
            let source = self.adb.source.clone();
            self.load_adb_source(&source);
        }
        if let Some(idx) = select {
            self.adb.selected = Some(idx);
        }
    }

    fn adb_detail(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.adb.selected else {
            muted_label(ui, "Select an .adb file to inspect it.");
            return;
        };
        if selected >= self.adb.entries.len() {
            return;
        }
        // Clone row (needs &mut self for the selector).
        let mut clone_clicked = false;
        ui.horizontal(|ui| {
            let mut clone_mod = self.adb.clone_mod;
            self.mod_selector(ui, "adb_clone_mod", &mut clone_mod, false, None);
            self.adb.clone_mod = clone_mod;
            if ui
                .add_enabled(clone_mod.is_some(), egui::Button::new("Clone into mod"))
                .on_hover_text(
                    "Copy to <mod>/Data/<inner path> (edited XML clones the edited text)",
                )
                .clicked()
            {
                clone_clicked = true;
            }
        });
        if clone_clicked {
            self.clone_selected_adb();
            return;
        }

        let mut draft_name = std::mem::take(&mut self.adb.new_attr_name);
        let mut draft_value = std::mem::take(&mut self.adb.new_attr_value);
        let mut changed = false;

        let entry = &mut self.adb.entries[selected];
        entry.ensure_saved_text();
        ui.label(
            egui::RichText::new(entry.collected.location())
                .strong()
                .color(ACCENT),
        );
        let db = &entry.collected.db;
        muted_small(
            ui,
            format!(
                "{} · {} bytes · {} group(s), {} fragment(s), {} blend(s), {} animation name(s)",
                if entry.collected.loose.is_some() {
                    "loose file — Save writes in place"
                } else {
                    "inside a pak — Save as… / Clone writes a loose copy"
                },
                entry.collected.size,
                db.groups().count(),
                db.fragment_count(),
                db.blends().count(),
                db.animation_names().len(),
            ),
        );
        muted_small(
            ui,
            format!(
                "FragDef: {} · TagDef: {}",
                db.frag_def.as_deref().unwrap_or("(none)"),
                db.tag_def.as_deref().unwrap_or("(none)"),
            ),
        );
        let novel = db.novel_shapes();
        if !novel.is_empty() {
            ui.label(
                egui::RichText::new(format!("Novel shapes: {}", novel.join(", ")))
                    .color(WARNING)
                    .size(12.0),
            );
        }

        egui::ScrollArea::vertical()
            .id_salt("adb_detail")
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let db = &mut entry.collected.db;
                ui.label(egui::RichText::new("AnimDB attributes").strong());
                let mut attrs = root_attrs(db);
                if edit_attrs(ui, &mut attrs) {
                    apply_root_attrs(db, attrs);
                    changed = true;
                }
                if let Some((name, value)) = add_attr_row(ui, &mut draft_name, &mut draft_value) {
                    let mut attrs = root_attrs(db);
                    attrs.push((name, value));
                    apply_root_attrs(db, attrs);
                    changed = true;
                }

                for section in &mut db.sections {
                    match section {
                        modforge_core::adb::AnimDbSection::FragmentList(list) => {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "Fragment groups ({})",
                                    list.groups.len()
                                ))
                                .strong(),
                            );
                            for (gi, group) in list.groups.iter_mut().enumerate() {
                                let fragments = group.fragments().count();
                                egui::CollapsingHeader::new(format!(
                                    "{} ({fragments} fragment(s))",
                                    group.id
                                ))
                                .id_salt(("adb_group", gi, &group.id))
                                .show(ui, |ui| {
                                    let mut attrs = group.extra_attrs.clone();
                                    if edit_attrs(ui, &mut attrs) {
                                        group.extra_attrs = attrs;
                                        changed = true;
                                    }
                                    for (fi, child) in group.children.iter_mut().enumerate() {
                                        match child {
                                            FragmentGroupChild::Fragment(fragment) => {
                                                let title = format!(
                                                    "Fragment {fi}{}",
                                                    fragment
                                                        .tags
                                                        .as_ref()
                                                        .map_or_else(String::new, |t| {
                                                            format!(" [{t}]")
                                                        })
                                                );
                                                egui::CollapsingHeader::new(title)
                                                    .id_salt(("adb_fragment", gi, fi))
                                                    .show(ui, |ui| {
                                                        changed |= fragment_ui(
                                                            ui,
                                                            fragment,
                                                            &mut draft_name,
                                                            &mut draft_value,
                                                        );
                                                    });
                                            }
                                            FragmentGroupChild::Unknown(node) => {
                                                muted_small(
                                                    ui,
                                                    format!("Preserved as-is: {}", node.summary()),
                                                );
                                            }
                                        }
                                    }
                                });
                            }
                        }
                        modforge_core::adb::AnimDbSection::FragmentBlendList(list) => {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "Fragment blends ({})",
                                    list.blends.len()
                                ))
                                .strong(),
                            );
                            for (bi, blend) in list.blends.iter_mut().enumerate() {
                                egui::CollapsingHeader::new(format!(
                                    "{} → {} ({} variant(s))",
                                    blend.from,
                                    blend.to,
                                    blend.variants.len()
                                ))
                                .id_salt(("adb_blend", bi, &blend.from, &blend.to))
                                .show(ui, |ui| {
                                    changed |=
                                        blend_ui(ui, blend, &mut draft_name, &mut draft_value);
                                });
                            }
                            for node in &list.extra_children {
                                muted_small(ui, format!("Preserved as-is: {}", node.summary()));
                            }
                        }
                        modforge_core::adb::AnimDbSection::SubAdbs(list) => {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!("SubADBs ({})", list.sub_dbs.len()))
                                    .strong(),
                            );
                            for sub in &list.sub_dbs {
                                muted_small(
                                    ui,
                                    format!(
                                        "{} — {} fragment id(s){}",
                                        sub.file.as_deref().unwrap_or("(no File)"),
                                        sub.fragment_ids.len(),
                                        sub.optional.as_ref().map_or_else(String::new, |o| {
                                            format!(", optional={o}")
                                        }),
                                    ),
                                );
                            }
                        }
                        modforge_core::adb::AnimDbSection::Unknown(node) => {
                            ui.add_space(8.0);
                            muted_small(ui, format!("Preserved as-is: {}", node.summary()));
                        }
                    }
                }
            });

        self.adb.new_attr_name = draft_name;
        self.adb.new_attr_value = draft_value;
        // Animation names are clickable relations to Browser
        // Files (generic): the .caf/.anim file behind the name.
        let anim_names: Vec<String> = self
            .adb
            .entries
            .get(selected)
            .map(|e| {
                e.collected
                    .db
                    .animation_names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if !anim_names.is_empty() {
            let mut open_anim: Option<String> = None;
            egui::CollapsingHeader::new(format!(
                "Animation names ({}) — click to find the file",
                anim_names.len()
            ))
            .id_salt("adb_anim_names")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for name in &anim_names {
                        if ui
                            .link(name)
                            .on_hover_text("Open in Browser Files (generic)")
                            .clicked()
                        {
                            open_anim = Some(name.clone());
                        }
                    }
                });
            });
            if let Some(name) = open_anim {
                self.open_relation(&super::AttrLink::File(name));
            }
        }
        if changed {
            if let Some(entry) = self.adb.entries.get_mut(selected) {
                entry.recompute_dirty();
            }
            self.adb.refresh_dirty();
            self.adb.filter_cache = None;
        }
    }

    /// Load .adb files for the selector source: base game
    /// Data, or the selected mod's folder (loose + its paks).
    pub fn load_adb_source(&mut self, source: &super::AdbSource) {
        self.adb.pending_source = Some(source.clone());
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        match super::page_source_path(forge, source) {
            Some((path, label)) => self.load_adb_from(path, label),
            None if forge.user_config.game_dir.trim().is_empty() => {
                self.warn("No game directory configured (Settings).".to_owned());
            }
            None => {}
        }
    }

    pub fn load_adb_from(&mut self, path: PathBuf, label: String) {
        if let Some(source) = self.adb.pending_source.take() {
            if self.adb.dirty && !self.discard_confirmed {
                self.adb.pending_source = Some(source);
            } else {
                self.adb.source = source;
            }
        }
        if (self.adb.dirty || self.files.dirty()) && !self.discard_confirmed {
            self.confirm_discard(crate::app::PendingDiscard::LoadAdb(path, label));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = self.adb.source.clone();
        let discard_fingerprint = if self.discard_confirmed {
            self.adb.dirty_fingerprint(&self.files)
        } else {
            None
        };
        self.spawn_job("ui_loading", move |tx| {
            let (entries, skipped) = modforge_core::adb::collect_adbs(&path);
            let entries = entries.into_iter().map(super::AdbEntryState::new).collect();
            let _ = tx.send(JobMsg::AdbLoaded(
                source,
                label,
                entries,
                skipped,
                discard_fingerprint,
            ));
        });
    }

    /// Ctrl+S / Save button: write the selected loose .adb.
    pub fn save_adb(&mut self) {
        let Some(selected) = self.adb.selected else {
            return;
        };
        let Some(entry) = self.adb.entries.get_mut(selected) else {
            return;
        };
        let Some(path) = entry.collected.loose.clone() else {
            self.warn("This .adb is inside a pak — use Save as… or Clone into mod.".to_owned());
            return;
        };
        if !entry.cached_dirty {
            return;
        }
        let text = entry.collected.db.serialize();
        match modforge_core::util::write_xml(&text, &path) {
            Ok(()) => {
                entry.saved_text = Some(text);
                entry.cached_dirty = false;
                self.adb.refresh_dirty();
                self.invalidate_previews();
                self.success(format!("Saved {}", path.display()));
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }

    fn save_adb_as(&mut self) {
        let Some(selected) = self.adb.selected else {
            return;
        };
        let Some(entry) = self.adb.entries.get_mut(selected) else {
            return;
        };
        let file_name = entry
            .collected
            .inner
            .rsplit('/')
            .next()
            .unwrap_or("database.adb")
            .to_owned();
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Animation database", &["adb"])
            .set_file_name(&file_name)
            .save_file()
        else {
            return;
        };
        // Unedited: raw bytes verbatim, no reserialize.
        let raw = if entry.cached_dirty {
            None
        } else {
            match modforge_core::adb::read_collected_adb(&entry.collected) {
                Ok(bytes) => Some(bytes),
                Err(e) => {
                    self.error(e.to_string());
                    return;
                }
            }
        };
        let text = entry.collected.db.serialize();
        let written = match &raw {
            Some(bytes) => modforge_core::util::write_atomic(&path, bytes),
            None => modforge_core::util::write_xml(&text, &path),
        };
        match written {
            Ok(()) => {
                entry.collected.loose = Some(path.clone());
                entry.collected.pak = None;
                entry.saved_text = Some(text);
                entry.cached_dirty = false;
                self.adb.refresh_dirty();
                self.invalidate_previews();
                self.success(format!("Saved {}", path.display()));
            }
            Err(e) => self.error(format!("Cannot save {}: {e}", path.display())),
        }
    }

    fn clone_selected_adb(&mut self) {
        let Some(mod_index) = self.adb.clone_mod else {
            return;
        };
        let Some(entry) = self.adb.selected.and_then(|i| self.adb.entries.get(i)) else {
            return;
        };
        // Loose files collected from a mod folder carry a
        // Data/ prefix; pak entries and game-Data loose files
        // do not. Clone target is always <mod>/Data/<inner>.
        let inner = entry
            .collected
            .inner
            .strip_prefix("Data/")
            .unwrap_or(&entry.collected.inner)
            .to_owned();
        // Unedited: clone the raw bytes, not a reserialize.
        let bytes = if entry.cached_dirty {
            entry.collected.db.serialize().into_bytes()
        } else {
            match modforge_core::adb::read_collected_adb(&entry.collected) {
                Ok(bytes) => bytes,
                Err(e) => {
                    self.error(e.to_string());
                    return;
                }
            }
        };
        let Some(forge) = self.forge.as_ref() else {
            return;
        };
        let Some(m) = forge.mods.get(mod_index) else {
            return;
        };
        let base = modforge_core::paths::existing_child_ci(
            &mod_folder(&forge.user_config.game_dir, &m.id),
            "Data",
        );
        let done = format!("Cloned {inner} into mod {}", m.id);
        match modforge_core::files::write_preserving(&base, &inner, &bytes, false) {
            Ok(true) => self.success(done),
            Ok(false) => {
                let target = base.join(&inner);
                self.adb.pending_write = Some(PendingFileWrite::single(base, inner, bytes, done));
                self.confirm(
                    "Overwrite existing file?".to_owned(),
                    format!("{} already exists. Overwrite it?", target.display()),
                    crate::app::ConfirmAction::OverwriteFile,
                );
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    pub fn run_pending_adb_write(&mut self) {
        let Some(pending) = self.adb.pending_write.take() else {
            return;
        };
        match pending.write_all(true) {
            Ok(()) => self.success(pending.done_message),
            Err(e) => self.error(e.to_string()),
        }
    }
}
