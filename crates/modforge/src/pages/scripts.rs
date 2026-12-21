//! scripts page.

use super::{
    combo_value, detail_column_ui, ensure_filtered, entity_form, kind_controls, kind_count,
    kind_status_line, kind_warning_line, list_column, list_column_ui, list_selectable, list_width,
    load_prompt, loading_prompt, mod_folder, muted_label, muted_small, primary_button,
    search_field, truncate_ellipsis, vscroll_min, warning_line, App, BrowserKind, JobMsg, ListKey,
    PageSource, PathBuf, ScriptsAfterLoad, ScriptsTab, ACCENT, DANGER, MUTED, SUCCESS, TEXT,
    WARNING,
};
use crate::app::ScriptsPayload;

/// Collect scripts (+ entry index, missing refs, known set,
/// optionally entities) — worker-thread work, formerly done
/// synchronously in `scripts_reload` freezing the UI.
pub(super) fn collect_scripts_payload(
    folder: &std::path::Path,
    token: super::LoadToken<PageSource>,
    mod_id: &str,
    include_entities: bool,
) -> ScriptsPayload {
    let scripts = modforge_core::lua::collect_scripts(folder);
    let entry_index = scripts.iter().position(|s| s.is_entry_point(mod_id));
    let known: std::collections::HashSet<String> =
        scripts.iter().map(|s| s.inner.to_lowercase()).collect();
    // Bulk parallel pak read in core (was one pak reopen +
    // central-directory scan per script: 26k opens for base).
    let missing_refs = modforge_core::lua::missing_load_script_refs(&scripts, &known);
    ScriptsPayload {
        token,
        scripts,
        entry_index: if mod_id.is_empty() { None } else { entry_index },
        missing_refs,
        known_scripts: known,
        entities: include_entities.then(|| modforge_core::entities::collect_entities(folder)),
    }
}

impl App {
    pub(super) fn scripts_page(&mut self, ui: &mut egui::Ui) {
        let key = self.list_keyboard(ui, BrowserKind::Scripts);
        if !self.scripts_source_chosen() {
            self.set_scripts_pointed(PageSource::from_mod_index(self.edit_mod));
        }
        let mut selector = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .mod_index();
        kind_controls(ui, |ui| {
            self.mod_selector(ui, "scripts_mod", &mut selector, true, None);
            combo_value(
                ui,
                "scripts_type",
                &self.t("ui_type"),
                match self.scripts_tab() {
                    ScriptsTab::Scripts => "Lua (.lua)",
                    ScriptsTab::Entities => "Entities (.ent)",
                },
                self.scripts_tab_mut(),
                [
                    (ScriptsTab::Scripts, "Lua (.lua)"),
                    (ScriptsTab::Entities, "Entities (.ent)"),
                ],
            );
            let hint = match self.scripts_tab() {
                ScriptsTab::Scripts => "filter scripts",
                ScriptsTab::Entities => "filter entities",
            };
            search_field(
                ui,
                &mut self.browser.kinds[BrowserKind::Scripts].list.search,
                hint,
                260.0,
                Some("scripts_search"),
            );
            ui.separator();
            // Always allocated (disabled when not applicable)
            // so the controls row never changes shape.
            if ui
                .add_enabled(
                    self.scripts_tab() == ScriptsTab::Scripts && selector.is_some(),
                    egui::Button::new("New entry point"),
                )
                .clicked()
            {
                self.scripts_new_entry();
            }
        });
        if selector
            != self.browser.kinds[BrowserKind::Scripts]
                .list
                .pointed
                .mod_index()
        {
            self.set_scripts_pointed(PageSource::from_mod_index(selector));
        }
        let is_base = self.browser.kinds[BrowserKind::Scripts].list.pointed == PageSource::BaseGame;
        {
            let Some(forge) = self.forge.as_ref() else {
                return;
            };
            match self.browser.kinds[BrowserKind::Scripts]
                .list
                .pointed
                .mod_index()
                .and_then(|i| forge.mods.get(i))
            {
                Some(m) => {
                    if self.scripts.mod_id != m.id {
                        self.scripts.mod_id.clone_from(&m.id);
                    }
                }
                None if is_base => self.scripts.mod_id.clear(),
                None => return,
            }
        }
        let mod_id = std::mem::take(&mut self.scripts.mod_id);
        if self.scripts_tab() == ScriptsTab::Entities {
            self.entities_section(ui, &mod_id, key);
            self.scripts.mod_id = mod_id;
            return;
        }
        // Warnings share the one status line (truncated,
        // full text on hover) instead of wrapping labels
        // that pushed this kind's list down.
        let mut warnings: Vec<String> = Vec::new();
        if self.scripts_loaded() && !is_base && self.scripts.entry_index.is_none() {
            warnings.push(format!(
                "No entry point Scripts/Mods/{mod_id}.lua — Lua code will not run"
            ));
        }
        if !self.scripts.missing_refs.is_empty() {
            warnings.push(format!(
                "LoadScript targets not in this {}: {}",
                if is_base { "game data" } else { "mod" },
                self.scripts.missing_refs_joined
            ));
        }
        // Virtualized list over cached filtered indices: base game
        // is 26k scripts, laying out every row per frame (the old
        // code) made this tab slower than Localization.
        self.ensure_scripts_filtered();
        // Arc clone, like Lang: taking the cache out for the
        // frame and restoring it afterwards cloned the search
        // text every frame and could resurrect pre-reload rows
        // under the same key if a reload landed mid-frame.
        let filtered: super::IndexRows = self
            .scripts
            .filtered_cache
            .as_ref()
            .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
        let pointed = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .clone();
        let base_status = if self.scripts_loaded() {
            kind_count(filtered.len(), self.scripts.scripts.len(), "scripts")
        } else {
            self.not_loaded_status(&pointed, self.scripts.loaded_source.as_ref())
        };
        if warnings.is_empty() {
            kind_status_line(ui, Some((base_status.as_str(), MUTED)));
        } else {
            kind_warning_line(
                ui,
                Some(&format!("{base_status} · {}", warnings.join(" · "))),
            );
        }
        let (mut open, enter) = if self.scripts_loaded() {
            let selected = self.selected_index(BrowserKind::Scripts);
            self.list_key_step(
                key,
                &filtered,
                selected,
                "scripts_list",
                22.0,
                self.browser_list_height(),
            )
        } else {
            (None, false)
        };
        let keyboard_open = open.is_some();
        if enter {
            open = self.selected_index(BrowserKind::Scripts);
        }
        let mut load_clicked = false;
        let scroll = self.take_list_scroll("scripts_list");
        let mut visible = 0..0;
        ui.horizontal_top(|ui| {
            // Left picker column with a bounded width, like the items
            // page: long .pak paths used to expand the scroll area
            // and push the editor off-screen (horizontal page scroll).
            let (list_width, _) = list_column(ui, 0.0, 24, 80);
            list_column_ui(ui, list_width, |ui| {
                // Load button in the list area, like
                // Materials/Files/ADB/Audio — not spanning
                // both columns.
                if !self.scripts_loaded() {
                    let note =
                        "Nothing loads by itself — Load, or Load LUA at startup / Load now in Settings.";
                    if self.scripts.load_gate.is_loading() || self.busy.is_some() {
                        loading_prompt(ui, &self.t("ui_loading"), note);
                    } else if load_prompt(ui, "Load scripts", note) {
                        load_clicked = true;
                    }
                } else if filtered.is_empty() {
                    self.empty_list_label(ui, self.scripts.scripts.len(), "scripts");
                }
                let row_count = if self.scripts_loaded() {
                    filtered.len()
                } else {
                    0
                };
                let mut area = vscroll_min("scripts_list", 320.0, self.browser_list_height());
                if let Some(offset) = scroll {
                    area = area.vertical_scroll_offset(offset);
                }
                area.show_rows(ui, 22.0, row_count, |ui, range| {
                    visible = range.clone();
                        for &i in &filtered[range] {
                            let Some(script) = self.scripts.scripts.get(i) else {
                                continue;
                            };
                            let tag = if self.scripts.entry_index == Some(i) {
                                " ★"
                            } else if script.loose.is_none() {
                                " (pak)"
                            } else {
                                ""
                            };
                            let selected = self.selected_index(BrowserKind::Scripts) == Some(i);
                            let full = format!("{}{tag}", script.inner);
                            if list_selectable(ui, selected, &full, list_width)
                                .on_hover_text(full.clone())
                                .clicked()
                            {
                                open = Some(i);
                            }
                        }
                });
            });
            ui.separator();
            detail_column_ui(ui, "scripts_detail_scroll", |ui| {
                if let Some(selected) = self.selected_index(BrowserKind::Scripts)
                    && let Some(script) = self.scripts.scripts.get(selected)
                {
                    let full = format!(
                        "{}{}",
                        script.inner,
                        if self.scripts.dirty {
                            "  (unsaved)"
                        } else {
                            ""
                        }
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&*truncate_ellipsis(
                                full.as_str().into(),
                                110,
                                109,
                            ))
                                .monospace()
                                .color(MUTED),
                        )
                        .truncate(),
                    )
                    .on_hover_text(full);
                }
                // Clickable LoadScript relations: present
                // targets open that script; missing ones are
                // muted with the reason (also listed above).
                if let Some(selected) = self.selected_index(BrowserKind::Scripts) {
                    use std::hash::{Hash as _, Hasher as _};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    self.scripts.text.hash(&mut hasher);
                    let hash = hasher.finish();
                    if !self
                        .scripts
                        .refs_cache
                        .as_ref()
                        .is_some_and(|(sel, h, _)| *sel == selected && *h == hash)
                    {
                        let refs =
                            modforge_core::lua::load_script_refs(&self.scripts.text);
                        self.scripts.refs_cache = Some((selected, hash, refs));
                    }
                    let refs = self
                        .scripts
                        .refs_cache
                        .as_ref()
                        .map(|(_, _, refs)| refs.clone())
                        .unwrap_or_default();
                    if !refs.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            muted_label(ui, "LoadScript:");
                            for target in &refs {
                                let found = self.scripts.scripts.iter().position(|sc| {
                                    sc.inner.eq_ignore_ascii_case(target)
                                });
                                match found {
                                    Some(idx) => {
                                        if ui
                                            .link(target)
                                            .on_hover_text("Open this script")
                                            .clicked()
                                        {
                                            open = Some(idx);
                                        }
                                    }
                                    None => {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(target).color(MUTED),
                                            )
                                            .selectable(true),
                                        )
                                        .on_hover_text(
                                            "Not in this source (see missing LoadScript targets above)",
                                        );
                                    }
                                }
                            }
                        });
                    }
                }
                self.scripts_editor(ui);
                for problem in self.scripts_syntax_problems() {
                    // Clickable: jump to + select the span.
                    let label = format!(
                        "{} at line {}, column {}",
                        problem.message, problem.line, problem.column
                    );
                    if ui
                        .link(egui::RichText::new(label).color(DANGER))
                        .on_hover_text("Go to this position")
                        .clicked()
                    {
                        self.scripts.editor_jump = Some((problem.byte, problem.end));
                        ui.ctx().request_repaint();
                    }
                }
                if self.scripts.saved_text.contains("\r\n")
                    || self.scripts.saved_text.starts_with('\u{feff}')
                {
                    muted_small(
                        ui,
                        "BOM/CRLF preserved byte-exact while unedited; \
                         editing normalizes line endings to LF.",
                    );
                }
                ui.horizontal(|ui| {
                    if is_base {
                        muted_label(
                            ui,
                            "Base game scripts are read-only — copy one into a mod to change it",
                        );
                    } else if primary_button(ui, "Save").clicked() {
                        self.scripts_save(&mod_id);
                    }
                });
                // Raw section: hex only — the editor
                // above is the text view, a second copy
                // of the buffer would only diverge.
                // Clone/extract/copy path live here.
                if let Some(script) = self
                    .selected_index(BrowserKind::Scripts)
                    .and_then(|i| self.scripts.scripts.get(i))
                {
                    let size = script
                        .loose
                        .as_ref()
                        .and_then(|path| std::fs::metadata(path).ok())
                        .map_or(self.scripts.text.len() as u64, |m| m.len());
                    let source = script
                        .pak
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    let file = modforge_core::files::IndexedFile::from_parts(
                        script.pak.clone(),
                        source,
                        script.inner.clone(),
                        size,
                        script.loose.clone(),
                    );
                    let height = self.browser_list_height();
                    let typed_dirty = self.scripts.dirty;
                    self.raw_section_ui(
 ui,
 super::RawSection {
 kind: BrowserKind::Scripts,
 height,
 hex_only: true,
 actions: super::RawActions::Full,
 typed_dirty,
 },
 &file,
 );
                }
            });
        });
        if load_clicked {
            if self.scripts.dirty {
                self.confirm_discard(crate::app::PendingDiscard::ReloadScripts);
            } else {
                self.scripts_reload();
            }
        }
        self.scripts.mod_id = mod_id;
        self.note_list_visible("scripts_list", visible);
        if let Some(i) = open {
            self.scripts_open(i);
            if !keyboard_open {
                self.record_nav();
            }
        }
    }

    /// Current autocomplete candidates, honouring Esc dismissal and
    /// resetting the selection when the typed prefix changes.
    pub(super) fn scripts_completions(&mut self) -> Option<modforge_core::lua::Completions> {
        let cursor = self.scripts.editor_cursor?;
        let comp = modforge_core::lua::completions(&self.scripts.text, cursor)?;
        if self
            .scripts
            .completion_dismissed
            .as_ref()
            .is_some_and(|(c, p)| *c == cursor && *p == comp.prefix)
        {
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
    pub(super) fn scripts_editor(&mut self, ui: &mut egui::Ui) {
        let mut accept: Option<usize> = None;
        // Completions computed once per frame and reused for the
        // key handling, the popup and accepting (this ran up to
        // three times per frame, each rescanning the buffer and
        // rebuilding the candidate list). Recomputed below only
        // when the editor actually changed text/cursor this frame.
        let mut comp = if self.scripts.editor_focused {
            self.scripts_completions()
        } else {
            None
        };
        let pre_cursor = self.scripts.editor_cursor;
        if let Some(comp_ref) = &comp {
            let count = comp_ref.items.len();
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
                self.scripts.completion_selected = (self.scripts.completion_selected + 1) % count;
            }
            if up {
                self.scripts.completion_selected =
                    (self.scripts.completion_selected + count - 1) % count;
            }
            if esc && let Some(cursor) = self.scripts.editor_cursor {
                self.scripts.completion_dismissed = Some((cursor, comp_ref.prefix.clone()));
                comp = None;
            }
            if tab || enter {
                accept = Some(self.scripts.completion_selected);
            }
        }

        // Highlight once per text version, not per layout call:
        // egui relayouts on scroll/resize/cursor blink, and
        // re-tokenizing a long script each time was the open lag.
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.scripts.text.hash(&mut hasher);
        let highlight_key = (hasher.finish(), self.scripts.text.len());
        let mut highlight_cache = self.scripts.highlight_cache.take();
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
            let fresh = highlight_cache
                .as_ref()
                .is_some_and(|(hash, len, _)| (*hash, *len) == highlight_key);
            if !fresh {
                highlight_cache = Some((
                    highlight_key.0,
                    highlight_key.1,
                    lua_highlight(text.as_str()),
                ));
            }
            let mut job = highlight_cache
                .as_ref()
                .map(|(_, _, job)| job.clone())
                .unwrap_or_default();
            job.wrap.max_width = wrap_width;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        // Per-file id: egui's undoer lives in TextEditState keyed
        // by widget id, so a shared auto-id would let Ctrl+Z in
        // one script resurrect the previous script's text (and
        // Save would write it to this script's path).
        let editor_id = (
            "script_editor",
            self.scripts.mod_id.clone(),
            self.selected_index(BrowserKind::Scripts)
                .and_then(|i| self.scripts.scripts.get(i))
                .map(|s| s.inner.clone())
                .unwrap_or_default(),
        );
        // The editor scrolls internally: without its own
        // ScrollArea a long script grew the whole page (the
        // page-level scroll area) instead of the editor.
        let editor_height = self.page_list_height(300.0);
        // Syntax-error jump: select the span, focus, and scroll
        // its line into view (offset applied this frame only).
        let jump = self.scripts.editor_jump.take();
        let jump_scroll = jump.map(|(byte, _)| {
            let line = self.scripts.text[..byte.min(self.scripts.text.len())]
                .matches('\n')
                .count();
            let row = ui.fonts_mut(|f| f.row_height(&egui::FontId::monospace(13.0)));
            (line as f32 * row - editor_height / 3.0).max(0.0)
        });
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("script_editor_scroll")
            .auto_shrink([false, false])
            .max_height(editor_height)
            .min_scrolled_height(editor_height);
        if let Some(offset) = jump_scroll {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let mut output = scroll
            .show(ui, |ui| {
                egui::TextEdit::multiline(&mut self.scripts.text)
                    .id_salt(editor_id)
                    .hint_text("Lua script")
                    .code_editor()
                    .desired_width(ui.available_width())
                    .desired_rows(28)
                    .layouter(&mut layouter)
                    .show(ui)
            })
            .inner;
        self.scripts.highlight_cache = highlight_cache;
        if let Some((byte, end)) = jump {
            let start = byte_to_char(&self.scripts.text, byte);
            let stop = byte_to_char(&self.scripts.text, end.max(byte + 1));
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(stop),
                )));
            output.state.clone().store(ui.ctx(), output.response.id);
            output.response.request_focus();
            self.scripts.editor_cursor = Some(byte);
        }
        if output.response.changed() {
            // Normalize line endings (and BOM) on first edit:
            // unedited text stays byte-exact, edited text is
            // consistently LF so cursor/syntax/save agree.
            let normalized = modforge_core::lua::normalize_line_endings(&self.scripts.text);
            if normalized.as_ref() != self.scripts.text {
                let old_cursor = output.cursor_range.map(|r| r.primary.index.0).unwrap_or(0);
                let removed = self.scripts.text[..char_to_byte(&self.scripts.text, old_cursor)]
                    .matches("\r\n")
                    .count()
                    + usize::from(self.scripts.text.starts_with('\u{feff}'));
                self.scripts.text = normalized.into_owned();
                let new_cursor = old_cursor.saturating_sub(removed);
                output
                    .state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(new_cursor),
                    )));
                output.state.clone().store(ui.ctx(), output.response.id);
            }
            // Derived, not sticky: undo back to the saved text
            // is clean again.
            self.scripts.dirty = self.scripts.text != self.scripts.saved_text;
        }
        self.scripts.editor_focused = output.response.has_focus();
        let cursor_char = output.cursor_range.map(|r| r.primary.index.0);
        self.scripts.editor_cursor = cursor_char.map(|c| char_to_byte(&self.scripts.text, c));

        if (output.response.changed() || self.scripts.editor_cursor != pre_cursor)
            && self.scripts.editor_focused
        {
            comp = self.scripts_completions();
        }
        if accept.is_none()
            && self.scripts.editor_focused
            && let (Some(comp_ref), Some(cursor_char)) = (&comp, cursor_char)
        {
            accept = self.scripts_completion_popup(ui, &output, comp_ref, cursor_char);
        }

        if let Some(index) = accept
            && let (Some(cursor), Some(comp)) = (self.scripts.editor_cursor, &comp)
            && let Some(item) = comp.items.get(index)
        {
            let new_cursor =
                modforge_core::lua::apply_completion(&mut self.scripts.text, cursor, comp, item);
            self.scripts.dirty = self.scripts.text != self.scripts.saved_text;
            self.scripts.editor_cursor = Some(new_cursor);
            self.scripts.completion_dismissed = None;
            let char_index = byte_to_char(&self.scripts.text, new_cursor);
            let range = egui::text::CCursorRange::one(egui::text::CCursor::new(char_index));
            output.state.cursor.set_char_range(Some(range));
            output.state.store(ui.ctx(), output.response.id);
            ui.ctx().request_repaint();
        }
        ui.label(
            egui::RichText::new(
                "Autocomplete: type a name or System. — ↑↓ select, Tab/Enter accept, Esc dismiss · Ctrl+Z undo, Ctrl+Shift+Z redo",
            )
            .color(MUTED)
            .size(11.0),
        );
    }

    /// Draw the completion popup under the cursor; returns the clicked
    /// item index, if any.
    pub(super) fn scripts_completion_popup(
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
                        let label = truncate_ellipsis(
                            format!("{}  {}", item.insert, item.detail).into(),
                            64,
                            63,
                        );
                        let resp = ui.selectable_label(
                            i == selected,
                            egui::RichText::new(&*label).monospace().size(12.5),
                        );
                        if resp.hovered() {
                            hovered = Some(i);
                        }
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                    if let Some(item) = comp.items.get(selected)
                        && !item.summary.is_empty()
                    {
                        ui.separator();
                        muted_small(ui, &item.summary);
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
    pub(super) fn entities_section(
        &mut self,
        ui: &mut egui::Ui,
        mod_id: &str,
        key: Option<ListKey>,
    ) {
        use modforge_core::entities::{default_script_path, normalize_script_path};
        // Entities belong to loaded_source: after a selector
        // switch the previous mod's entities must not render
        // (or save) under the new source.
        if !self.scripts.entities_loaded || !self.scripts_loaded() {
            let pointed = self.browser.kinds[BrowserKind::Scripts]
                .list
                .pointed
                .clone();
            let status = self.not_loaded_status(&pointed, self.scripts.loaded_source.as_ref());
            kind_status_line(ui, Some((status.as_str(), MUTED)));
            // Tab switch does not load either: explicit click.
            // Load button in the left list area, like the
            // Scripts tab and Materials/Files/ADB/Audio.
            let list_width = list_width(ui);
            let mut load_clicked = false;
            list_column_ui(ui, list_width, |ui| {
                let note = "Nothing loads by itself — Load entities when ready.";
                if self.scripts.entities_gate.is_loading()
                    || self.scripts.load_gate.is_loading()
                    || self.busy.is_some()
                {
                    loading_prompt(ui, &self.t("ui_loading"), note);
                } else if load_prompt(ui, "Load entities", note) {
                    load_clicked = true;
                }
            });
            if load_clicked {
                if self.scripts_loaded() {
                    self.ensure_entities_loaded();
                } else if self.scripts.dirty {
                    self.confirm_discard(crate::app::PendingDiscard::ReloadScripts);
                } else {
                    // One job collects scripts + entities.
                    self.scripts_reload_with(None, true);
                }
            }
            return;
        }
        let read_only = mod_id.is_empty();
        // Raw section data for the selected entity,
        // captured before the list is taken out below
        // (the detail closure borrows disjoint fields, so
        // the raw section renders after the columns,
        // aligned to the detail column).
        let raw_entity = self.entity_index().and_then(|i| {
            self.scripts.entities.get(i).map(|ent| {
                let size = ent
                    .loose
                    .as_ref()
                    .and_then(|path| std::fs::metadata(path).ok())
                    .map_or_else(
                        || {
                            ent.original
                                .as_ref()
                                .map_or(0, |original| original.text.len() as u64)
                        },
                        |m| m.len(),
                    );
                let source = ent
                    .pak
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                let form_dirty = self.scripts.entity_name.trim() != ent.name
                    || normalize_script_path(&self.scripts.entity_script) != ent.script
                    || self.scripts.entity_invisible != ent.invisible;
                (
                    modforge_core::files::IndexedFile::from_parts(
                        ent.pak.clone(),
                        source,
                        ent.inner.clone(),
                        size,
                        ent.loose.clone(),
                    ),
                    form_dirty,
                )
            })
        });
        // Entity note + count is the status line (same
        // position as every kind).
        // Take the list instead of cloning every entity per frame;
        // restored at the end. Known-script set is reload-cached and
        // borrowed plainly via disjoint field borrows below.
        // Cached filtered indices (Arc clone), like scripts:
        // refiltering every entity per frame was the Entities
        // tab's version of the old scripts list lag.
        self.ensure_entities_filtered();
        let filtered: super::IndexRows = self
            .scripts
            .entities_filtered_cache
            .as_ref()
            .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
        let entities = std::mem::take(&mut self.scripts.entities);
        let list_height = self.browser_list_height();
        let entity_selected = self.entity_index();
        let status = format!(
            "{} · Entity classes: Data/Entities/<Name>.ent points at a Lua class script. Names and script paths can be made up.",
            kind_count(filtered.len(), entities.len(), "entities")
        );
        kind_status_line(ui, Some((status.as_str(), MUTED)));
        let (keyboard_idx, enter) = self.list_key_step(
            key,
            &filtered,
            entity_selected,
            "entities_list",
            22.0,
            list_height,
        );
        let keyboard_select = keyboard_idx.is_some();
        let scroll = self.take_list_scroll("entities_list");
        let empty_text = self.tf(
            if entities.is_empty() {
                "ui_no_entries_in_source"
            } else {
                "ui_no_entries_match"
            },
            &["entities"],
        );
        // Drafts + known set taken out so the detail pane
        // (its own scroll) can also render the raw section
        // with &mut self; restored after the columns.
        let known = std::mem::take(&mut self.scripts.known_scripts);
        let mut entity_name = std::mem::take(&mut self.scripts.entity_name);
        let mut entity_script = std::mem::take(&mut self.scripts.entity_script);
        let mut entity_invisible = self.scripts.entity_invisible;
        let mut new_entity_name = std::mem::take(&mut self.scripts.new_entity_name);
        let mut new_entity_script = std::mem::take(&mut self.scripts.new_entity_script);
        let mut visible = 0..0;
        let mut select: Option<usize> = None;
        let mut save = false;
        let mut create = false;
        let mut open_script = false;
        let mut create_script = false;
        let mut pick_for_edit = false;
        let mut pick_for_new = false;
        ui.horizontal_top(|ui| {
            // Bounded left picker column, same as scripts/items:
            // long names must not push the detail column off-screen.
            let (list_width, _) = list_column(ui, 0.0, 24, 80);
            list_column_ui(ui, list_width, |ui| {
                if filtered.is_empty() {
                    muted_label(ui, &empty_text);
                }
                let mut area = vscroll_min("entities_list", 320.0, list_height);
                if let Some(offset) = scroll {
                    area = area.vertical_scroll_offset(offset);
                }
                area.show_rows(ui, 22.0, filtered.len(), |ui, range| {
                    visible = range.clone();
                    for &i in &filtered[range] {
                        let ent = &entities[i];
                        let tag = match &ent.script {
                            None => " (no script)",
                            Some(script)
                                if !known.contains(
                                    modforge_core::util::lowercase_cow(script).as_ref(),
                                ) =>
                            {
                                " (script missing)"
                            }
                            Some(_) if ent.loose.is_none() => " (pak)",
                            Some(_) => "",
                        };
                        let selected = entity_selected == Some(i);
                        let full = format!("{}{tag}", ent.name);
                        if list_selectable(ui, selected, &full, list_width)
                            .on_hover_text(format!("{}\n{}", ent.inner, full))
                            .clicked()
                        {
                            select = Some(i);
                        }
                    }
                });
            });
            ui.separator();
            detail_column_ui(ui, "entities_detail_scroll", |ui| {
                if let Some(ent) = entity_selected.and_then(|i| entities.get(i)) {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&*truncate_ellipsis(
                                ent.inner.as_str().into(),
                                110,
                                109,
                            ))
                            .monospace()
                            .color(MUTED),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&ent.inner);
                    pick_for_edit = entity_form(
                        ui,
                        &mut entity_name,
                        "",
                        &mut entity_script,
                        "Scripts/Entities/MyThing.lua (made-up is fine)",
                        !read_only,
                    );
                    ui.checkbox(&mut entity_invisible, "Invisible (editor helper)");
                    for (attr, value) in &ent.extra_attrs {
                        muted_small(ui, format!("{attr}=\"{value}\" (preserved)"));
                    }
                    warning_line(ui, "Edited save will drop/move", ent.lossy_warnings());
                    let script = normalize_script_path(&entity_script);
                    match &script {
                        None => {
                            muted_label(ui, "No script — valid for area/volume-style entities.");
                        }
                        Some(script)
                            if known
                                .contains(modforge_core::util::lowercase_cow(script).as_ref()) =>
                        {
                            ui.colored_label(SUCCESS, "Script is in this mod.");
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
                        if read_only {
                            muted_label(ui, "Base game entities are read-only");
                        } else if primary_button(ui, "Save .ent").clicked() {
                            save = true;
                        }
                        if let Some(script) = &script {
                            if known.contains(modforge_core::util::lowercase_cow(script).as_ref()) {
                                if ui.button("Open script").clicked() {
                                    open_script = true;
                                }
                            } else if !read_only && ui.button("Create script").clicked() {
                                create_script = true;
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.separator();
                }
                if !read_only {
                    ui.label(egui::RichText::new("New entity").strong().color(TEXT));
                    let hint: std::borrow::Cow<'_, str> = if new_entity_name.trim().is_empty() {
                        "Scripts/Entities/MyThing.lua".into()
                    } else {
                        default_script_path(new_entity_name.trim()).into()
                    };
                    pick_for_new = entity_form(
                        ui,
                        &mut new_entity_name,
                        "MyThing",
                        &mut new_entity_script,
                        &hint,
                        true,
                    );
                    muted_small(
                        ui,
                        "Leave Script empty for the default path. The file does not \
                         need to exist yet.",
                    );
                    if primary_button(ui, "Create .ent").clicked() {
                        create = true;
                    }
                }
                // Raw section inside the detail scroll (it
                // used to sit below the columns, forcing
                // the whole page to scroll to reach it).
                if let Some((file, form_dirty)) = &raw_entity {
                    let height = self.browser_list_height();
                    self.raw_section_ui(
                        ui,
                        super::RawSection {
                            kind: BrowserKind::Scripts,
                            height,
                            hex_only: false,
                            actions: super::RawActions::Full,
                            typed_dirty: *form_dirty,
                        },
                        file,
                    );
                }
            });
        });
        self.scripts.entities = entities;
        self.scripts.known_scripts = known;
        self.scripts.entity_name = entity_name;
        self.scripts.entity_script = entity_script;
        self.scripts.entity_invisible = entity_invisible;
        self.scripts.new_entity_name = new_entity_name;
        self.scripts.new_entity_script = new_entity_script;
        self.note_list_visible("entities_list", visible);
        if select.is_none() {
            select = keyboard_idx;
        }
        if enter && entity_selected.is_some() {
            open_script = true;
        }
        if let Some(i) = select {
            self.set_entity_selection(Some(i));
            if !keyboard_select {
                self.record_nav();
            }
            if let Some(ent) = self.scripts.entities.get(i) {
                self.scripts.entity_name.clone_from(&ent.name);
                match &ent.script {
                    Some(script) => self.scripts.entity_script.clone_from(script),
                    None => self.scripts.entity_script.clear(),
                }
                self.scripts.entity_invisible = ent.invisible;
            }
        }
        if pick_for_edit && let Some(path) = self.pick_lua_script(mod_id) {
            self.scripts.entity_script = path;
        }
        if pick_for_new && let Some(path) = self.pick_lua_script(mod_id) {
            self.scripts.new_entity_script = path;
        }
        if save {
            self.entity_save(mod_id);
        }
        if create {
            self.entity_create(mod_id);
        }
        if open_script
            && let Some(script) = normalize_script_path(&self.scripts.entity_script)
            && !self.scripts_open_inner(&script)
        {
            self.warn(format!("{script} is not in this mod"));
        }
        if create_script {
            self.entity_create_script(mod_id);
        }
    }

    /// Optional file picker to connect an existing .lua: a file inside
    /// the mod's Data folder becomes its inner path; a file elsewhere
    /// becomes `Scripts/Entities/<file name>` (copy/create it there).
    pub(super) fn pick_lua_script(&mut self, mod_id: &str) -> Option<String> {
        let forge = self.forge();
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
        let file_name = picked.file_name()?.to_string_lossy();
        self.warn(format!(
            "Picked file is outside the mod's Data folder — using \
             Scripts/Entities/{file_name}; copy it there or use Create script"
        ));
        modforge_core::entities::normalize_script_path(&format!("Scripts/Entities/{file_name}"))
    }

    pub(super) fn entity_save(&mut self, mod_id: &str) {
        if !self.scripts_loaded() {
            self.warn("Load this source before saving".to_owned());
            return;
        }
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before entity changes reload it."
                    .to_owned(),
            );
            return;
        }
        use modforge_core::entities::{entity_name_valid, normalize_script_path};
        let Some(selected) = self.entity_index() else {
            return;
        };
        let Some(mut ent) = self.scripts.entities.get(selected).cloned() else {
            return;
        };
        {
            let source = ent
                .pak
                .as_ref()
                .and_then(|path| path.file_name())
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let file = modforge_core::files::IndexedFile::from_parts(
                ent.pak.clone(),
                source,
                ent.inner.clone(),
                0,
                ent.loose.clone(),
            );
            if self.raw_dirty_for(&file) {
                self.warn(
                    "Unsaved raw XML edits for this .ent — save or discard them first.".to_owned(),
                );
                return;
            }
        }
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
        let forge = self.forge();
        // loose .ent saves in place; pak .ent becomes a loose override
        let fallback;
        let dest: &std::path::Path = if let Some(p) = &ent.loose {
            p
        } else {
            fallback = mod_folder(&forge.user_config.game_dir, mod_id)
                .join("Data")
                .join(&ent.inner);
            &fallback
        };
        // Unedited render is the original byte-for-byte; an
        // edited one reports what it dropped/moved.
        let lossy = if ent.is_unedited() {
            Vec::new()
        } else {
            ent.lossy_warnings().to_vec()
        };
        let message = super::EntrySave::saved_message(dest, &lossy);
        if self.write_file_toast(dest, ent.render(), message) {
            let inner = ent.inner;
            self.scripts_reload_with(Some(ScriptsAfterLoad::ReselectEntity(inner)), true);
        }
    }

    pub(super) fn entity_create(&mut self, mod_id: &str) {
        if !self.scripts_loaded() {
            self.warn("Load this source before creating".to_owned());
            return;
        }
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before entity changes reload it."
                    .to_owned(),
            );
            return;
        }
        use modforge_core::entities::{
            default_script_path, entity_name_valid, normalize_script_path, EntityDef,
        };
        let name = self.scripts.new_entity_name.trim().to_owned();
        if !entity_name_valid(&name) {
            self.warn("Give the entity a name without path characters".to_owned());
            return;
        }
        let script_input: std::borrow::Cow<'_, str> =
            if self.scripts.new_entity_script.trim().is_empty() {
                default_script_path(&name).into()
            } else {
                self.scripts.new_entity_script.as_str().into()
            };
        let Some(script) = normalize_script_path(&script_input) else {
            self.warn("Script path escapes the mod (\"..\") — not created".to_owned());
            return;
        };
        let forge = self.forge();
        let dest = mod_folder(&forge.user_config.game_dir, mod_id)
            .join("Data/Entities")
            .join(format!("{name}.ent"));
        if dest.exists() {
            self.warn(format!("{} already exists", dest.display()));
            return;
        }
        let msg = format!(
            "Created {} — script does not need to exist yet",
            dest.display()
        );
        let ent = EntityDef {
            inner: format!("Entities/{name}.ent"),
            loose: Some(dest.clone()),
            pak: None,
            name,
            script: Some(script),
            invisible: false,
            extra_attrs: Vec::new(),
            original: None,
        };
        if self.write_file_toast(&dest, ent.render(), msg) {
            self.scripts.new_entity_name.clear();
            self.scripts.new_entity_script.clear();
            let inner = ent.inner;
            self.set_scripts_tab(ScriptsTab::Entities);
            self.scripts_reload_with(Some(ScriptsAfterLoad::ReselectEntity(inner)), true);
        }
    }

    /// Create the selected entity's Lua from the entity template and
    /// open it in the script editor immediately.
    pub(super) fn entity_create_script(&mut self, mod_id: &str) {
        if !self.scripts_loaded() {
            self.warn("Load this source before creating".to_owned());
            return;
        }
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before creating another.".to_owned(),
            );
            return;
        }
        use modforge_core::entities::{entity_script_template, normalize_script_path};
        let Some(script) = normalize_script_path(&self.scripts.entity_script) else {
            self.warn("No script path to create".to_owned());
            return;
        };
        let forge = self.forge();
        let dest = mod_folder(&forge.user_config.game_dir, mod_id)
            .join("Data")
            .join(&script);
        if dest.exists() {
            self.warn(format!("{} already exists", dest.display()));
            return;
        }
        let template = entity_script_template(self.scripts.entity_name.trim());
        if self.write_file_toast(&dest, template, format!("Created {}", dest.display())) {
            // reload scripts but stay able to open the new file;
            // scripts_reload clears selections, so reopen by path
            let entity_inner = self
                .entity_index()
                .and_then(|i| self.scripts.entities.get(i))
                .map(|e| e.inner.clone());
            self.scripts_reload_with(
                Some(ScriptsAfterLoad::ReselectEntityAndOpenScript {
                    entity: entity_inner,
                    script,
                }),
                true,
            );
        }
    }

    pub(super) fn entity_reselect(&mut self, inner: &str) {
        let found = self
            .scripts
            .entities
            .iter()
            .position(|e| e.inner.eq_ignore_ascii_case(inner));
        self.set_entity_selection(found);
        if let Some(ent) = self
            .entity_index()
            .and_then(|i| self.scripts.entities.get(i))
        {
            self.scripts.entity_name.clone_from(&ent.name);
            match &ent.script {
                Some(script) => self.scripts.entity_script.clone_from(script),
                None => self.scripts.entity_script.clear(),
            }
            self.scripts.entity_invisible = ent.invisible;
        }
    }

    /// Folder the current scripts source collects from (mod folder,
    /// or the game dir for base game — same shape, `Data/` inside).
    pub(super) fn scripts_folder(&self) -> Option<PathBuf> {
        let forge = self.forge.as_ref()?;
        match self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .mod_index()
        {
            Some(index) => {
                let m = forge.mods.get(index)?;
                Some(mod_folder(&forge.user_config.game_dir, &m.id))
            }
            None => Some(PathBuf::from(&forge.user_config.game_dir)),
        }
    }

    pub(crate) fn scripts_reload(&mut self) {
        self.scripts_reload_with(None, false);
    }

    /// Start an async scripts collect (worker job, sidebar
    /// spinner, UI stays usable — like Files). State only
    /// changes when the result lands in `apply_scripts_loaded`;
    /// a busy-refused spawn changes nothing and warns.
    pub(crate) fn scripts_reload_with(
        &mut self,
        after: Option<ScriptsAfterLoad>,
        include_entities: bool,
    ) -> bool {
        let Some(folder) = self.scripts_folder() else {
            return false;
        };
        let source = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .clone();
        let mod_id = self.scripts.mod_id.clone();
        let spawned =
            crate::jobs::spawn_gated!(self, self.scripts.load_gate, source, |token, tx| {
                let payload = collect_scripts_payload(&folder, token, &mod_id, include_entities);
                let _ = tx.send(JobMsg::ScriptsLoaded(Box::new(payload)));
            });
        if spawned {
            self.scripts.loading_discard_text =
                self.scripts.dirty.then(|| self.scripts.text.clone());
            self.scripts.pending_after_load = after;
        } else {
            self.warn("Another load is already running — try again in a moment".to_owned());
        }
        spawned
    }

    /// Apply a finished scripts collect. Edits made while it
    /// ran (dirty text differing from the spawn snapshot) win:
    /// the result is dropped instead of discarding them.
    pub(crate) fn apply_scripts_loaded(&mut self, payload: ScriptsPayload) {
        // Stale (unloaded / superseded): drop silently; the
        // newer load's discard snapshot/after-action stay.
        if !self.scripts.load_gate.accept(&payload.token) {
            return;
        }
        let source = payload.token.source;
        let discard_snapshot = self.scripts.loading_discard_text.take();
        let after = self.scripts.pending_after_load.take();
        if self.scripts.dirty && discard_snapshot.as_deref() != Some(self.scripts.text.as_str()) {
            self.warn(
                "Scripts load finished, but unsaved edits made meanwhile were kept — load again to discard them"
                    .to_owned(),
            );
            return;
        }
        self.scripts.loaded_source = Some(source);
        let prior_script = self.browser.kinds[BrowserKind::Scripts]
            .list
            .selection
            .clone();
        let prior_entity = match &self.browser.kinds[BrowserKind::Scripts].extra {
            crate::app::KindExtra::Scripts {
                entity_selection, ..
            } => entity_selection.clone(),
            _ => None,
        };
        self.scripts.scripts = payload.scripts;
        self.scripts.entry_index = payload.entry_index;
        self.scripts.missing_refs_joined = payload.missing_refs.join(", ");
        self.scripts.missing_refs = payload.missing_refs;
        self.scripts.known_scripts = payload.known_scripts;
        self.scripts.text.clear();
        self.scripts.saved_text.clear();
        self.scripts.dirty = false;
        self.scripts.editor_cursor = None;
        self.scripts.completion_dismissed = None;
        self.scripts.filtered_cache = None;
        self.scripts.syntax_cache = None;
        self.scripts.highlight_cache = None;
        // Entities ride along only when requested; otherwise
        // they stay lazy for the Entities tab Load button.
        if let Some(entities) = payload.entities {
            self.scripts.entities = entities;
            self.scripts.entities_loaded = true;
        } else {
            self.scripts.entities.clear();
            self.scripts.entities_loaded = false;
        }
        self.scripts.entities_filtered_cache = None;
        self.scripts.entities_gate.invalidate();
        // Selection identity survives reload; gone clears.
        {
            let scripts = &self.scripts.scripts;
            self.browser.kinds[BrowserKind::Scripts]
                .list
                .reresolve(scripts, |sel, script| {
                    matches!(sel, crate::app::SelectionId::Script { inner } if inner == &script.inner)
                })
        };
        if after.is_none()
            && prior_script.is_some()
            && let Some(index) = self.selected_index(BrowserKind::Scripts)
        {
            // Reopen so editor text matches preserved selection.
            self.scripts.dirty = false;
            self.scripts_open(index);
        }
        if self.scripts.entities_loaded {
            let entities = &self.scripts.entities;
            let found = prior_entity.as_ref().and_then(|sel| {
                entities.iter().position(|e| {
                    matches!(sel, crate::app::SelectionId::Entity { inner } if inner == &e.inner)
                })
            });
            self.set_entity_selection(found);
            if found.is_some()
                && let Some(ent) = self
                    .entity_index()
                    .and_then(|i| self.scripts.entities.get(i))
                    .cloned()
            {
                self.scripts.entity_name.clone_from(&ent.name);
                match &ent.script {
                    Some(script) => self.scripts.entity_script.clone_from(script),
                    None => self.scripts.entity_script.clear(),
                }
                self.scripts.entity_invisible = ent.invisible;
            }
        } else {
            self.set_entity_selection(None);
        }
        match after {
            Some(ScriptsAfterLoad::ReselectEntity(inner)) => self.entity_reselect(&inner),
            Some(ScriptsAfterLoad::ReselectEntityAndOpenScript { entity, script }) => {
                if let Some(inner) = &entity {
                    self.entity_reselect(inner);
                }
                if !self.scripts_open_inner(&script) {
                    self.warn(format!("Created {script} but could not open it"));
                }
            }
            None => {}
        }
    }

    /// Collect entities on the Entities tab Load button, on a
    /// worker (was a main-thread collect).
    pub(super) fn ensure_entities_loaded(&mut self) {
        if self.scripts.entities_loaded
            || self.scripts.entities_gate.is_loading()
            || !self.scripts_loaded()
        {
            return;
        }
        let Some(folder) = self.scripts_folder() else {
            return;
        };
        let source = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .clone();
        let spawned =
            crate::jobs::spawn_gated!(self, self.scripts.entities_gate, source, |token, tx| {
                let entities = modforge_core::entities::collect_entities(&folder);
                let _ = tx.send(JobMsg::EntitiesLoaded(token, entities));
            });
        if !spawned {
            self.warn("Another load is already running — try again in a moment".to_owned());
        }
    }

    /// Filtered script indices for the current search text, cached
    /// (filtering 26k paths per frame was the other half of the
    /// list lag; the rows themselves are virtualized).
    pub(crate) fn ensure_scripts_filtered(&mut self) {
        if !self.scripts_loaded() {
            // Stale indices into a cleared/unloaded list
            // panicked the row render; not-loaded = no rows.
            self.scripts.filtered_cache = None;
            return;
        }
        ensure_filtered(
            &mut self.scripts.filtered_cache,
            &self.browser.kinds[BrowserKind::Scripts].list.search,
            &self.scripts.scripts,
            |script, needle| {
                needle.is_empty()
                    || modforge_core::util::contains_ignore_case(&script.inner, needle)
            },
        );
    }

    /// Filtered entity indices for the current search text,
    /// cached like scripts; cleared wherever `entities` is
    /// replaced/cleared (reload, entities load, unload).
    pub(crate) fn ensure_entities_filtered(&mut self) {
        ensure_filtered(
            &mut self.scripts.entities_filtered_cache,
            &self.browser.kinds[BrowserKind::Scripts].list.search,
            &self.scripts.entities,
            |ent, needle| {
                needle.is_empty()
                    || modforge_core::util::contains_ignore_case(&ent.name, needle)
                    || modforge_core::util::contains_ignore_case(&ent.inner, needle)
            },
        );
    }

    /// Syntax problems for the editor text, cached by hash+len so
    /// an unchanged buffer is not rescanned every frame.
    pub(super) fn scripts_syntax_problems(&mut self) -> Vec<modforge_core::lua::SyntaxProblem> {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.scripts.text.hash(&mut hasher);
        let key = (hasher.finish(), self.scripts.text.len());
        if let Some((hash, len, problems)) = &self.scripts.syntax_cache
            && (*hash, *len) == key
        {
            return problems.clone();
        }
        let problems = modforge_core::lua::syntax_problem_details(&self.scripts.text);
        self.scripts.syntax_cache = Some((key.0, key.1, problems.clone()));
        problems
    }

    /// Open a script in the editor by index into `scripts.scripts`.
    pub(crate) fn scripts_open(&mut self, index: usize) {
        // No same-target exemption: re-opening the selected
        // script discards its edits just like switching.
        if self.scripts.dirty && !self.discard_confirmed {
            let expected = self
                .scripts
                .scripts
                .get(index)
                .map(|script| script.inner.clone())
                .unwrap_or_default();
            self.confirm_discard(crate::app::PendingDiscard::OpenScript(index, expected));
            return;
        }
        let Some(result) = self
            .scripts
            .scripts
            .get(index)
            .map(modforge_core::lua::LuaScript::read)
        else {
            return;
        };
        self.set_scripts_tab(ScriptsTab::Scripts);
        match result {
            Ok(text) => {
                self.select_kind_entry(BrowserKind::Scripts, index);
                self.scripts.saved_text.clone_from(&text);
                self.scripts.text = text;
                self.scripts.dirty = false;
                self.scripts.editor_cursor = None;
                self.scripts.completion_dismissed = None;
            }
            Err(e) => {
                // Keep no stale text under a new selection: Save
                // would write the previous script over this file.
                self.clear_kind_selection(BrowserKind::Scripts);
                self.scripts.text.clear();
                self.scripts.saved_text.clear();
                self.scripts.dirty = false;
                self.error(e.to_string());
            }
        }
    }

    /// Open the script at an inner path (e.g. from an .ent) in the
    /// editor. Returns false when the mod has no such script yet.
    pub(super) fn scripts_open_inner(&mut self, inner: &str) -> bool {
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

    pub(super) fn scripts_new_entry(&mut self) {
        if self.scripts.dirty {
            self.warn(
                "Unsaved script changes: save the script before creating the entry point."
                    .to_owned(),
            );
            return;
        }
        let Some(index) = self.browser.kinds[BrowserKind::Scripts]
            .list
            .pointed
            .mod_index()
        else {
            return;
        };
        let forge = self.forge();
        let Some(m) = forge.mods.get(index) else {
            return;
        };
        let path = modforge_core::paths::existing_child_ci(
            &mod_folder(&forge.user_config.game_dir, &m.id),
            "Data",
        )
        .join("Scripts/Mods")
        .join(format!("{}.lua", m.id));
        if path.exists() {
            self.warn("Entry point already exists".to_owned());
            return;
        }
        let template = modforge_core::lua::entry_point_template(&m.id, &m.name);
        if self.write_file_toast(&path, template, format!("Created {}", path.display())) {
            self.scripts_reload();
        }
    }

    pub(crate) fn scripts_save(&mut self, mod_id: &str) {
        // The list/editor belong to loaded_source; after a
        // selector switch they must not save into the new mod.
        if !self.scripts_loaded() {
            self.warn("Load this source before saving".to_owned());
            return;
        }
        let Some(selected) = self.selected_index(BrowserKind::Scripts) else {
            return;
        };
        let Some(script) = self.scripts.scripts.get(selected) else {
            return;
        };
        let was_pak = script.loose.is_none();
        let forge = self.forge();
        // loose scripts save in place; pak scripts become a loose override
        // under Data/ (export packs it into data.pak, which wins by path)
        let fallback;
        let dest: &std::path::Path = if let Some(p) = &script.loose {
            p
        } else {
            fallback = modforge_core::paths::existing_child_ci(
                &mod_folder(&forge.user_config.game_dir, mod_id),
                "Data",
            )
            .join(modforge_core::paths::canonical_inner_path(&script.inner));
            &fallback
        };
        // Atomic: fs::write truncates in place, so a crash
        // mid-save would lose the script being saved.
        // Edited text saves as LF; an unedited save keeps the
        // original BOM/CRLF bytes exactly.
        let normalized = if self.scripts.dirty {
            modforge_core::lua::normalize_line_endings(&self.scripts.text)
        } else {
            std::borrow::Cow::Borrowed(self.scripts.text.as_str())
        };
        if normalized.as_ref() != self.scripts.text {
            self.scripts.text = normalized.into_owned();
        }
        match modforge_core::util::write_atomic(dest, self.scripts.text.as_bytes()) {
            Ok(()) => {
                self.scripts.saved_text.clone_from(&self.scripts.text);
                self.scripts.dirty = false;
                let dest = dest.to_path_buf();
                self.invalidate_previews();
                self.success(format!("Saved {}", dest.display()));
                if was_pak {
                    self.scripts_reload();
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }
}

pub(super) fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

pub(super) fn byte_to_char(text: &str, byte_index: usize) -> usize {
    // Clamp to a char boundary: a mid-char byte index (stale
    // cursor after an edit) must not panic the frame.
    let mut end = byte_index.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].chars().count()
}

/// Minimal Lua syntax highlighting for the script editor.
pub(super) fn lua_highlight(source: &str) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    const KEYWORDS: &[&str] = &[
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if",
        "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
    ];
    let font = egui::FontId::monospace(13.0);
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
    job
}

#[cfg(test)]
mod pure_logic_tests {
    use super::{byte_to_char, char_to_byte, lua_highlight};
    use crate::app::{ACCENT, MUTED, SUCCESS, TEXT};

    #[test]
    fn char_byte_round_trip_multibyte() {
        // ő/ű are 2 bytes, 🐾 is 4: classic off-by-one territory.
        let text = "aőb🐾c";
        assert_eq!(char_to_byte(text, 0), 0);
        assert_eq!(char_to_byte(text, 1), 1);
        assert_eq!(char_to_byte(text, 2), 3);
        assert_eq!(char_to_byte(text, 3), 4);
        assert_eq!(char_to_byte(text, 4), 8);
        assert_eq!(char_to_byte(text, 5), text.len());
        assert_eq!(char_to_byte(text, 99), text.len()); // clamped
        assert_eq!(char_to_byte("", 3), 0);
        for i in 0..=5 {
            assert_eq!(byte_to_char(text, char_to_byte(text, i)), i);
        }
        assert_eq!(byte_to_char(text, 999), 5); // clamped
        assert_eq!(byte_to_char("", 0), 0);
        // CJK (3 bytes each) and a combining mark (2 bytes, its
        // own char): cursor math is per char, not per grapheme.
        let cjk = "中文e\u{301}한";
        assert_eq!(char_to_byte(cjk, 2), 6);
        assert_eq!(char_to_byte(cjk, 3), 7);
        assert_eq!(char_to_byte(cjk, 4), 9);
        assert_eq!(byte_to_char(cjk, 6), 2);
        // Mid-char byte index clamps back to the boundary.
        assert_eq!(byte_to_char(cjk, 7), 3);
        assert_eq!(byte_to_char(cjk, 8), 3);
        for i in 0..=cjk.chars().count() {
            assert_eq!(byte_to_char(cjk, char_to_byte(cjk, i)), i);
        }
    }

    fn sections(source: &str) -> Vec<(String, egui::Color32)> {
        lua_highlight(source)
            .sections
            .iter()
            .map(|s| {
                (
                    source[s.byte_range.start.0..s.byte_range.end.0].to_owned(),
                    s.format.color,
                )
            })
            .collect()
    }

    #[test]
    fn lua_highlight_keywords_strings_comments() {
        let src = "local x = \"héllo\" -- megjegyzés ő\nreturn x";
        let secs = sections(src);
        // Sections tile the whole source exactly.
        assert_eq!(
            secs.iter().map(|(t, _)| t.as_str()).collect::<String>(),
            src
        );
        assert!(secs.contains(&("local".into(), ACCENT)), "{secs:?}");
        assert!(secs.contains(&("return".into(), ACCENT)), "{secs:?}");
        assert!(secs.contains(&("\"héllo\"".into(), SUCCESS)), "{secs:?}");
        assert!(
            secs.contains(&("-- megjegyzés ő".into(), MUTED)),
            "{secs:?}"
        );
        // Identifiers containing keywords are not keywords.
        let secs = sections("locally = 1");
        assert!(secs.iter().all(|(_, c)| *c == TEXT), "{secs:?}");
        // Escaped quote does not end the string; unterminated
        // string at EOF does not panic or overrun.
        let secs = sections("s = \"a\\\"b\" t = 'x");
        assert!(secs.contains(&("\"a\\\"b\"".into(), SUCCESS)), "{secs:?}");
        assert_eq!(
            secs.iter().map(|(t, _)| t.as_str()).collect::<String>(),
            "s = \"a\\\"b\" t = 'x"
        );
        assert!(sections("").is_empty());
    }
}
