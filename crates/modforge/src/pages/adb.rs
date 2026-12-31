//! ADB page: browse/edit `.adb` Mannequin animation databases
//! from the game Data paks, a folder, or a single pak/file.
//! Pak entries are read-only in place (Save as… / Clone into
//! mod writes a loose copy); loose files save in place (Ctrl+S).
//! Same layout and loading rules as Materials/Files: picking a
//! source loads nothing, the Load button (or Settings) does.

use super::{
    attr_rows, mod_folder, muted_label, muted_small, warning_line, App, BrowserKind, EntryDoc as _,
    JobMsg, PathBuf, PendingFileWrite, ACCENT, WARNING,
};
use modforge_core::adb::{
    AnimDb, AnimEntry, Animation, BlendTiming, BlendVariant, Fragment, FragmentBlend,
    FragmentGroupChild, Layer, ProcEntry, Procedural, ProceduralParam,
};
use modforge_core::pak::Collected as _;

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
    if !attr_rows(ui, &mut attrs) {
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
    if attr_rows(ui, &mut attrs) {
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
    if !attr_rows(ui, &mut attrs) {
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
    if !attr_rows(ui, &mut attrs) {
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
    if attr_rows(ui, &mut attrs) {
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
    if attr_rows(ui, &mut attrs) {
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
    if attr_rows(ui, &mut attrs) {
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

struct AdbKind;

impl super::entry_page::EntryKind for AdbKind {
    type Doc = modforge_core::adb::CollectedAdb;
    const KIND: BrowserKind = BrowserKind::Adb;
    const TOOLBAR: super::KindToolbar<'static> = super::KindToolbar {
        selector_id: "adb_mod",
        search_hint: "filter path/group/animation",
        search_width: 260.0,
        search_id: "adb_search",
        file_filter: ("Animation databases", &["pak", "adb", "zip"]),
    };
    const LIST_ID: &'static str = "adb_list";
    const DETAIL_ID: &'static str = "adb_detail_scroll";
    const NOUN: &'static str = ".adb files";
    const LOAD_LABEL: &'static str = "Load adb";
    const EMPTY_DETAIL: &'static str = "Select an .adb file to inspect it.";
    const COPY_DONE: &'static str = "ADB XML copied.";
    const RAW_DIRTY_WARN: &'static str =
        "Unsaved raw XML edits for this .adb — save or discard them first.";
    const PAK_WARN: &'static str = "This .adb is inside a pak — use Save as… or Clone into mod.";
    const SAVE_AS_FILTER: (&'static str, &'static [&'static str]) =
        ("Animation database", &["adb"]);
    const SAVE_AS_DEFAULT_NAME: &'static str = "database.adb";
    const FINGERPRINT_PREFIX: &'static str = "adb";
    const RAW_ACTIONS: super::RawActions = super::RawActions::ExtractCopyOnly;

    fn pane(app: &App) -> &super::EntryPane<Self::Doc> {
        &app.adb.pane
    }
    fn pane_mut(app: &mut App) -> &mut super::EntryPane<Self::Doc> {
        &mut app.adb.pane
    }
    fn badge(entry: &super::EntryState<Self::Doc>) -> Option<String> {
        Some(format!("{} frag", entry.collected.db.fragment_count()))
    }
    fn collect(
        path: &std::path::Path,
        held: Option<&modforge_core::held_kinds::HeldSnapshot>,
    ) -> (Vec<super::EntryState<Self::Doc>>, usize) {
        let (entries, mut skipped) = modforge_core::adb::collect_adbs(path);
        let entries = match held {
            Some(snap) => {
                if !path.exists() {
                    skipped = 0;
                }
                let (entries, held_skipped) =
                    modforge_core::held_kinds::merge_held_adbs(entries, snap);
                skipped += held_skipped;
                entries
            }
            None => entries,
        };
        (
            entries.into_iter().map(super::AdbEntryState::new).collect(),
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
        JobMsg::AdbLoaded(token, label, entries, skipped, discard_fingerprint)
    }
    fn pending_discard(path: PathBuf, label: String) -> crate::app::PendingDiscard {
        crate::app::PendingDiscard::LoadAdb(path, label)
    }
    fn detail(app: &mut App, ui: &mut egui::Ui, height: f32) {
        app.adb_detail(ui, height);
    }
}

impl App {
    pub(super) fn adb_page(&mut self, ui: &mut egui::Ui) {
        super::entry_page::entry_page::<AdbKind>(self, ui);
    }

    pub fn load_adb_source(&mut self, source: &super::PageSource) {
        <AdbKind as super::entry_page::EntryKind>::load_source(self, source);
    }
    pub fn load_adb_from(&mut self, path: PathBuf, label: String) {
        <AdbKind as super::entry_page::EntryKind>::load_from(self, path, label);
    }
    /// Ctrl+S / Save button: write the selected loose .adb.
    pub fn save_adb(&mut self) {
        <AdbKind as super::entry_page::EntryKind>::save(self);
    }

    fn adb_detail(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.selected_index(BrowserKind::Adb) else {
            muted_label(ui, "Select an .adb file to inspect it.");
            return;
        };
        if selected >= self.adb.entries.len() {
            return;
        }
        if <AdbKind as super::entry_page::EntryKind>::text_mode_ui(self, ui, selected) {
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

        let raw_dirty = {
            let c = &self.adb.entries[selected].collected;
            let file = c.indexed_file();
            self.raw_dirty_for(&file)
        };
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
                db.animation_names().count(),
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
        warning_line(ui, "Novel shapes", entry.novel_shapes());
        warning_line(
            ui,
            "Edited save will drop/move",
            entry.collected.lossy_warnings(),
        );
        if raw_dirty {
            ui.label(
                egui::RichText::new(
                    "Unsaved raw XML edits for this .adb — save or discard them                      before saving the typed form.",
                )
                .color(WARNING)
                .size(12.0),
            );
        }

        // Typed form flows in the detail pane scroll.
        {
            ui.set_width(ui.available_width());
            let db = &mut entry.collected.db;
            ui.label(egui::RichText::new("AnimDB attributes").strong());
            let mut attrs = root_attrs(db);
            if attr_rows(ui, &mut attrs) {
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
                            egui::RichText::new(format!("Fragment groups ({})", list.groups.len()))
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
                                if attr_rows(ui, &mut attrs) {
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
                            egui::RichText::new(format!("Fragment blends ({})", list.blends.len()))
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
                                changed |= blend_ui(ui, blend, &mut draft_name, &mut draft_value);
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
        }

        self.adb.new_attr_name = draft_name;
        self.adb.new_attr_value = draft_value;
        // Animation names are clickable relations to Browser
        // Files: the .caf/.anim file behind the name.
        let anim_names: Vec<String> = self
            .adb
            .entries
            .get(selected)
            .map(|e| {
                e.collected
                    .db
                    .animation_names()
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
                            .on_hover_text("Open in Browser Files")
                            .clicked()
                        {
                            open_anim = Some(name.clone());
                        }
                    }
                });
            });
            if let Some(name) = open_anim {
                self.goto_relation(&super::AttrLink::File(name));
            }
        }
        if changed {
            self.adb.mark_changed(selected);
        }
        // Raw section under the typed form.
        <AdbKind as super::entry_page::EntryKind>::raw_section(self, ui, height, selected);
    }

    fn clone_selected_adb(&mut self) {
        let Some(mod_index) = self.adb.clone_mod else {
            return;
        };
        let Some(entry) = self
            .selected_index(BrowserKind::Adb)
            .and_then(|i| self.adb.entries.get(i))
        else {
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
            entry.collected.db.serialize_bytes()
        } else {
            match modforge_core::pak::Collected::read_raw(&entry.collected) {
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
        self.write_or_confirm(PendingFileWrite::single(base, inner, bytes, done));
    }
}
