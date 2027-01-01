//! The shared frame for typed-entry Browser kinds (Materials,
//! ADB): toolbar + Save/Save as/Copy, filter cache, status line,
//! keyboard step, list column with Load prompt, detail column,
//! and the post-frame select/nav/Enter epilogue. The two pages
//! were ~87% identical; what actually differs per kind is the
//! row badge, the detail pane, the save/load calls and a few
//! strings — those are the [`EntryKind`] hooks. Kinds whose row
//! or Enter semantics differ (Audio: play button, Enter plays)
//! keep their own page and reuse the same helper pieces.

use super::{
    detail_column_ui, ensure_filtered, form_text_toggle, kind_count, kind_status_line,
    list_column_ui, list_selectable, list_width, muted_label, muted_small, text_buffer_ui,
    vscroll_rows, warning_line, App, BrowserKind, EntryDoc, EntryPane, EntrySave, EntryState,
    JobMsg, KindToolbar, PageSource, PathBuf, TextBuffer, ACCENT, LOAD_NOTE, MUTED, WARNING,
};
use modforge_core::pak::Collected as _;

pub(super) trait EntryKind {
    type Doc: EntryDoc;
    const KIND: BrowserKind;
    const TOOLBAR: KindToolbar<'static>;
    /// List scroll-area id (also the keyboard-step id).
    const LIST_ID: &'static str;
    const DETAIL_ID: &'static str;
    /// Count/empty-list noun: "materials", ".adb files".
    const NOUN: &'static str;
    const LOAD_LABEL: &'static str;
    const EMPTY_DETAIL: &'static str;
    const COPY_DONE: &'static str;
    const RAW_DIRTY_WARN: &'static str;
    const PAK_WARN: &'static str;
    /// Save-as dialog filter (label, extensions) and the
    /// fallback file name when the inner path has none.
    const SAVE_AS_FILTER: (&'static str, &'static [&'static str]);
    const SAVE_AS_DEFAULT_NAME: &'static str;
    /// Dirty-fingerprint prefix ("material" / "adb").
    const FINGERPRINT_PREFIX: &'static str;
    const RAW_ACTIONS: super::RawActions;

    fn pane(app: &App) -> &EntryPane<Self::Doc>;
    fn pane_mut(app: &mut App) -> &mut EntryPane<Self::Doc>;
    /// Trailing row badge (shader name, fragment count).
    fn badge(entry: &EntryState<Self::Doc>) -> Option<String>;
    /// Collect entries from a folder/pak/file (runs on the
    /// load job thread; search haystacks built there too).
    fn collect(
        path: &std::path::Path,
        held: Option<&modforge_core::held_kinds::HeldSnapshot>,
    ) -> (Vec<EntryState<Self::Doc>>, usize);
    fn loaded_msg(
        token: super::LoadToken<PageSource>,
        label: String,
        entries: Vec<EntryState<Self::Doc>>,
        skipped: usize,
        discard_fingerprint: Option<String>,
    ) -> JobMsg;
    fn pending_discard(path: PathBuf, label: String) -> crate::app::PendingDiscard;
    fn detail(app: &mut App, ui: &mut egui::Ui, height: f32);

    /// Raw file section under the typed form (XML tree /
    /// text / hex), same list, selection and search.
    fn raw_section(app: &mut App, ui: &mut egui::Ui, height: f32, selected: usize) {
        if let Some(entry) = Self::pane(app).entries.get(selected) {
            let file = entry.collected.indexed_file();
            let typed_dirty = entry.dirty();
            app.raw_section_ui(
                ui,
                super::RawSection {
                    kind: Self::KIND,
                    height,
                    hex_only: false,
                    actions: Self::RAW_ACTIONS,
                    typed_dirty,
                },
                &file,
            );
        }
    }

    /// Load for the mod-selector source: base game Data, or
    /// the selected mod's folder (loose + its paks).
    fn load_source(app: &mut App, source: &PageSource) {
        app.browser.kinds[Self::KIND].list.pending_source = Some(source.clone());
        if let Some((path, label)) = app.resolve_load_source(source) {
            Self::load_from(app, path, label);
        }
    }

    fn load_from(app: &mut App, path: PathBuf, label: String) {
        let dirty = Self::pane(app).dirty;
        let list = &mut app.browser.kinds[Self::KIND].list;
        super::take_pending_source(
            &mut list.pending_source,
            &mut list.pointed,
            dirty,
            app.discard_confirmed,
        );
        if (dirty || app.files.dirty()) && !app.discard_confirmed {
            app.confirm_discard(Self::pending_discard(path, label));
            return;
        }
        // loaded_source is set when the result lands (payload
        // carries the source): marking it here stranded the
        // page loaded-but-empty when spawn was busy-refused.
        let source = app.browser.kinds[Self::KIND].list.pointed.clone();
        let held = app.held_snapshot(&source);
        let discard_fingerprint = if app.discard_confirmed {
            Self::pane(app).dirty_fingerprint(Self::FINGERPRINT_PREFIX, &app.files)
        } else {
            None
        };
        crate::jobs::spawn_gated!(app, Self::pane_mut(app).load_gate, source, |token, tx| {
            let (entries, skipped) = Self::collect(&path, held.as_ref());
            let _ = tx.send(Self::loaded_msg(
                token,
                label,
                entries,
                skipped,
                discard_fingerprint,
            ));
        });
    }

    /// Ctrl+S / Save button: write the selected loose entry.
    fn save(app: &mut App) {
        let Some(selected) = app.selected_index(Self::KIND) else {
            return;
        };
        if let Some(error) = Self::pane(app)
            .entries
            .get(selected)
            .and_then(|e| e.text_error().map(str::to_owned))
        {
            app.error(error);
            return;
        }
        if let Some(entry) = Self::pane(app).entries.get(selected) {
            let file = entry.collected.indexed_file();
            if app.raw_dirty_for(&file) {
                app.warn(Self::RAW_DIRTY_WARN.to_owned());
                return;
            }
        }
        let Some(entry) = Self::pane_mut(app).entries.get_mut(selected) else {
            return;
        };
        match entry.save_loose() {
            EntrySave::Idle => {}
            EntrySave::PakOnly => app.warn(Self::PAK_WARN.to_owned()),
            EntrySave::Saved { path, lossy } => {
                Self::pane_mut(app).refresh_dirty();
                app.invalidate_previews();
                app.success(EntrySave::saved_message(&path, &lossy));
            }
            EntrySave::Failed(path, e) => {
                app.error(format!("Cannot save {}: {e}", path.display()));
            }
        }
    }

    fn save_as(app: &mut App) {
        let Some(selected) = app.selected_index(Self::KIND) else {
            return;
        };
        if let Some(error) = Self::pane(app)
            .entries
            .get(selected)
            .and_then(|e| e.text_error().map(str::to_owned))
        {
            app.error(error);
            return;
        }
        let Some(entry) = Self::pane_mut(app).entries.get_mut(selected) else {
            return;
        };
        let file_name = entry
            .collected
            .inner_path()
            .rsplit('/')
            .next()
            .unwrap_or(Self::SAVE_AS_DEFAULT_NAME)
            .to_owned();
        let Some(path) = rfd::FileDialog::new()
            .add_filter(Self::SAVE_AS_FILTER.0, Self::SAVE_AS_FILTER.1)
            .set_file_name(&file_name)
            .save_file()
        else {
            return;
        };
        // Unedited: raw bytes verbatim (EntryState::save_as).
        match entry.save_as(path) {
            EntrySave::Saved { path, lossy } => {
                Self::pane_mut(app).refresh_dirty();
                app.invalidate_previews();
                app.success(EntrySave::saved_message(&path, &lossy));
            }
            EntrySave::Failed(path, e) => {
                app.error(format!("Cannot save {}: {e}", path.display()));
            }
            EntrySave::Idle | EntrySave::PakOnly => {}
        }
    }
    /// Extra reset when the selection moves (Materials resets
    /// the sub-material index).
    fn on_select(_app: &mut App) {}

    /// Form | Text toggle + text body at the top of the
    /// detail pane. Returns true when text mode owns the
    /// detail (caller skips the typed form and raw
    /// section — one text owner, no parallel buffers).
    /// Entering text is blocked while raw-section edits
    /// for the same file are unsaved (the typed document
    /// would be stale); leaving is blocked while the
    /// text does not parse, error inline + toast.
    fn text_mode_ui(app: &mut App, ui: &mut egui::Ui, selected: usize) -> bool {
        let (form_label, text_label) = (app.t("ui_edit_form"), app.t("ui_edit_text"));
        let text_mode = Self::pane(app)
            .entries
            .get(selected)
            .is_some_and(|e| e.text.is_some());
        if let Some(to_text) = form_text_toggle(ui, text_mode, &form_label, &text_label) {
            if to_text {
                let raw_dirty = Self::pane(app).entries.get(selected).is_some_and(|e| {
                    let file = e.collected.indexed_file();
                    app.raw_dirty_for(&file)
                });
                if raw_dirty {
                    app.warn(Self::RAW_DIRTY_WARN.to_owned());
                } else if let Some(entry) = Self::pane_mut(app).entries.get_mut(selected) {
                    entry.ensure_saved_text();
                    let text = entry.collected.serialize_doc();
                    entry.text = Some(TextBuffer::new(text));
                }
            } else if let Some(error) = Self::pane(app)
                .entries
                .get(selected)
                .and_then(|e| e.text_error().map(str::to_owned))
            {
                app.error(error);
            } else if let Some(entry) = Self::pane_mut(app).entries.get_mut(selected) {
                entry.text = None;
            }
        }
        let Some(entry) = Self::pane_mut(app).entries.get_mut(selected) else {
            return false;
        };
        if entry.text.is_none() {
            return false;
        }
        entry.ensure_saved_text();
        ui.label(
            egui::RichText::new(entry.collected.location())
                .strong()
                .color(ACCENT),
        );
        muted_small(
            ui,
            if entry.collected.loose().is_some() {
                "loose file — Save writes in place"
            } else {
                "inside a pak — Save as… writes a loose copy"
            },
        );
        warning_line(ui, "Novel shapes", entry.novel_shapes());
        let text_changed = entry
            .text
            .as_mut()
            .is_some_and(|buffer| text_buffer_ui(ui, buffer, (Self::DETAIL_ID, selected), 36));
        if text_changed {
            let entry = &mut Self::pane_mut(app).entries[selected];
            let text = entry
                .text
                .as_ref()
                .map(|b| b.text.clone())
                .unwrap_or_default();
            match entry.collected.replace_from_text(&text) {
                Ok(warnings) => {
                    if let Some(buffer) = &mut entry.text {
                        buffer.error = None;
                        buffer.warnings = warnings;
                    }
                    entry.novel = None;
                }
                Err(e) => {
                    if let Some(buffer) = &mut entry.text {
                        buffer.error = Some(e);
                        buffer.warnings.clear();
                    }
                }
            }
            Self::pane_mut(app).mark_changed(selected);
        }
        true
    }
}

pub(super) fn entry_page<K: EntryKind>(app: &mut App, ui: &mut egui::Ui) {
    let key = app.list_keyboard(ui, K::KIND);
    let open = app.kind_toolbar_row(ui, K::KIND, &K::TOOLBAR, |app, ui| {
        let selected = app.selected_index(K::KIND);
        let can_save = selected
            .and_then(|i| K::pane(app).entries.get(i))
            .is_some_and(|e| e.collected.loose().is_some() && e.dirty());
        if ui
            .add_enabled(can_save, egui::Button::new("Save"))
            .clicked()
        {
            K::save(app);
        }
        if ui
            .add_enabled(selected.is_some(), egui::Button::new("Save as…"))
            .clicked()
        {
            K::save_as(app);
        }
        if ui
            .add_enabled(selected.is_some(), egui::Button::new("Copy XML"))
            .clicked()
            && let Some(entry) = selected.and_then(|i| K::pane(app).entries.get(i))
        {
            if let Some(error) = entry.text_error().map(str::to_owned) {
                app.error(error);
            } else {
                ui.ctx().copy_text(entry.collected.serialize_doc());
                app.success(K::COPY_DONE.to_owned());
            }
        }
    });
    if let Some(path) = open {
        let label = path.display().to_string();
        K::load_from(app, path, label);
    }
    let search = app.browser.kinds[K::KIND].list.search.clone();
    let pane = K::pane_mut(app);
    ensure_filtered(
        &mut pane.filter_cache,
        &search,
        &pane.entries,
        EntryState::matches_search,
    );

    let list_height = app.browser_list_height();
    let indices: super::IndexRows = K::pane(app)
        .filter_cache
        .as_ref()
        .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
    let loaded = app.kind_load_state(K::KIND).is_loaded();
    let pointed = app.browser.kinds[K::KIND].list.pointed.clone();
    let status = app.kind_status_text(
        loaded,
        &pointed,
        &K::pane(app).source_label,
        K::pane(app).loaded_source.as_ref(),
        &kind_count(indices.len(), K::pane(app).entries.len(), K::NOUN),
        K::pane(app).dirty,
    );
    kind_status_line(ui, Some((status.as_str(), MUTED)));
    let (mut select, enter) = if loaded {
        let selected = app.selected_index(K::KIND);
        app.list_key_step(key, &indices, selected, K::LIST_ID, 24.0, list_height)
    } else {
        (None, false)
    };
    let keyboard_select = select.is_some();
    let mut load_clicked = false;
    let scroll = app.take_list_scroll(K::LIST_ID);
    let mut visible = 0..0;
    ui.horizontal_top(|ui| {
        // Same two-column layout as Items: list ~42% of the
        // page, detail fills the rest. A fixed-width list +
        // shrink-wrapped detail jumped around with label
        // lengths and squeezed fields to a few chars.
        let list_width = list_width(ui);
        list_column_ui(ui, list_width, |ui| {
            let entries = &K::pane(app).entries;
            let selected = app.selected_index(K::KIND);
            let indices: &[usize] = &indices;
            if app.list_load_prompt(
                ui,
                app.kind_load_state(K::KIND).is_loaded(),
                &crate::app::QueuedLoad::kind(
                    K::KIND,
                    app.browser.kinds[K::KIND].list.pointed.clone(),
                ),
                K::LOAD_LABEL,
                LOAD_NOTE,
                indices.is_empty(),
                K::pane(app).entries.len(),
                K::NOUN,
            ) {
                load_clicked = true;
            }
            let row_count = if app.kind_load_state(K::KIND).is_loaded() {
                indices.len()
            } else {
                0
            };
            vscroll_rows(
                ui,
                K::LIST_ID,
                list_height,
                scroll,
                24.0,
                row_count,
                &mut visible,
                |ui, range| {
                    for &idx in &indices[range] {
                        let entry = &entries[idx];
                        ui.horizontal(|ui| {
                            let full = entry.collected.inner();
                            if list_selectable(ui, selected == Some(idx), full, list_width - 90.0)
                                .on_hover_text(full)
                                .clicked()
                            {
                                select = Some(idx);
                            }
                            if let Some(badge) = K::badge(entry) {
                                ui.label(egui::RichText::new(badge).color(MUTED).size(11.0));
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
        detail_column_ui(ui, K::DETAIL_ID, |ui| {
            if app.kind_load_state(K::KIND).is_loaded() {
                K::detail(app, ui, list_height);
            } else {
                muted_label(ui, K::EMPTY_DETAIL);
            }
        });
    });
    app.note_list_visible(K::LIST_ID, visible);
    if load_clicked {
        let source = app.browser.kinds[K::KIND].list.pointed.clone();
        app.enqueue_load(crate::app::QueuedLoad::kind(K::KIND, source));
    }
    if let Some(idx) = select {
        app.select_kind_entry(K::KIND, idx);
        K::on_select(app);
        if !keyboard_select {
            app.record_nav();
        }
    }
    if enter && app.selected_index(K::KIND).is_some() {
        // Enter toggles the raw section (the typed
        // editor is already the detail pane).
        let expanded = app.browser.kinds[K::KIND].raw_expanded;
        app.browser.kinds[K::KIND].raw_expanded = !expanded;
    }
}
