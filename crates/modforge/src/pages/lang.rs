//! lang page.

use super::{
    combo_value, detail_column_ui, kind_controls, kind_count, kind_status_line, language_selector,
    list_column_ui, list_selectable_font, list_width, load_prompt, muted_label, related_row,
    related_section, search_field, vscroll_rows, App, BrowserKind, LangTypeFilter, ListKey,
    RowRawRequest, RowResolve, LANG_ATTR_HINTS, MUTED, WARNING,
};

impl App {
    // ── Localization browser ──────────────────────────────────────────────

    pub(super) fn lang_page(&mut self, ui: &mut egui::Ui) {
        let key = self.list_keyboard(ui, BrowserKind::Localization);
        kind_controls(ui, |ui| {
            let mut source = self.lang_source();
            self.mod_selector(ui, "lang_mod", &mut source, true, None);
            self.set_lang_source(source);
            // Picker only picks; loading an unloaded language
            // is the Load button in the list area.
            language_selector(
                ui,
                "lang_choice",
                &self.t("ui_lang"),
                self.lang_choice_mut(),
            );
            combo_value(
                ui,
                "lang_type",
                &self.t("ui_type"),
                self.lang_type_filter().label(),
                self.lang_type_filter_mut(),
                [LangTypeFilter::All, LangTypeFilter::OnlyWithItem]
                    .into_iter()
                    .chain(LANG_ATTR_HINTS.iter().copied().map(LangTypeFilter::Attr))
                    .map(|filter| (filter, filter.label())),
            );
            let hint = self.t("ui_search_keys_or_values");
            search_field(
                ui,
                &mut self.browser.kinds[BrowserKind::Localization].list.search,
                &hint,
                240.0,
                Some("lang_search"),
            );
        });
        let language_loaded = self
            .source_data(self.lang_source())
            .localizations
            .contains_key(&self.lang_choice());
        if !language_loaded {
            let status = self.tf(
                "ui_source_not_loaded",
                &[format!("{} localization", self.lang_choice().display_name()).as_str()],
            );
            kind_status_line(ui, Some((status.as_str(), MUTED)));
            // Same layout as Items: Load button in the fixed
            // left list column (42%), detail side empty.
            ui.horizontal_top(|ui| {
                let list_width = list_width(ui);
                list_column_ui(ui, list_width, |ui| {
                    if self.lang_source().is_none() {
                        let note = self.tf(
                            "ui_no_localization_data",
                            &[self.lang_choice().display_name()],
                        );
                        let load = crate::app::QueuedLoad::Language(self.lang_choice());
                        let idle = format!("Load {}", self.lang_choice().display_name());
                        let label = self.queued_load_label(&load, &idle);
                        if load_prompt(ui, &label, &note) {
                            self.enqueue_load(load);
                        }
                    } else if self
                        .lang_source()
                        .and_then(|i| self.forge().mods.get(i))
                        .is_some_and(modforge_core::ModData::is_metadata)
                    {
                        // Metadata-only mod: its text pool
                        // loads on this deliberate click.
                        let note = self.tf(
                            "ui_no_localization_data",
                            &[self.lang_choice().display_name()],
                        );
                        if let Some(load) =
                            self.lang_source().and_then(|i| self.mod_content_load(i))
                        {
                            let idle = format!("Load {}", self.lang_choice().display_name());
                            let label = self.queued_load_label(&load, &idle);
                            if load_prompt(ui, &label, &note) {
                                self.enqueue_load(load);
                            }
                        }
                    } else {
                        muted_label(
                            ui,
                            self.tf(
                                "ui_no_localization_data",
                                &[self.lang_choice().display_name()],
                            ),
                        );
                    }
                });
                ui.separator();
                detail_column_ui(ui, "lang_detail_scroll", |ui| {
                    muted_label(ui, self.t("ui_select_entry"));
                });
            });
            return;
        }
        self.ensure_lang_entries();
        self.ensure_lang_filtered();
        let Some((lang_key, entries)) = self.lang_cache.take() else {
            return;
        };
        // Arc clone: copying tens of thousands of indices
        // per frame was pure memcpy.
        let filtered: super::IndexRows = self
            .lang_filtered
            .as_ref()
            .map_or_else(|| std::sync::Arc::from([]), |(_, indices)| indices.clone());
        let status = format!(
            "{} localization — {}",
            self.lang_choice().display_name(),
            kind_count(filtered.len(), entries.len(), "localization keys")
        );
        kind_status_line(ui, Some((status.as_str(), MUTED)));
        let pos = matches!(key, Some(ListKey::Up | ListKey::Down))
            .then(|| {
                filtered.iter().position(|&idx| {
                    self.lang_selected()
                        .is_some_and(|(k, _, _)| *k == entries[idx].0)
                })
            })
            .flatten();
        let (keyboard_idx, enter) = self.list_key_step_pos(
            key,
            &filtered,
            pos,
            "lang_list",
            22.0,
            self.browser_list_height(),
        );
        let scroll = self.take_list_scroll("lang_list");
        let mut visible = 0..0;
        ui.horizontal_top(|ui| {
            let list_width = list_width(ui);
            list_column_ui(ui, list_width, |ui| {
                if filtered.is_empty() {
                    self.empty_list_label(ui, entries.len(), "localization keys");
                }
                // Virtualized rows: base-game localization is tens of
                // thousands of entries; laying out even 2000 labels per
                // frame made this page run at ~2fps. Only the visible
                // rows exist as widgets now.
                let mut clicked: Option<usize> = None;
                vscroll_rows(
                    ui,
                    "lang_list",
                    self.browser_list_height(),
                    scroll,
                    22.0,
                    filtered.len(),
                    &mut visible,
                    |ui, range| {
                        for pos in range {
                            let idx = filtered[pos];
                            let (key, _value, _related) = &entries[idx];
                            let selected = self.lang_selected().is_some_and(|(k, _, _)| k == key);
                            if list_selectable_font(
                                ui,
                                selected,
                                key,
                                list_width - 24.0,
                                egui::FontId::monospace(12.0),
                                super::TEXT,
                            )
                            .on_hover_text(key.as_str())
                            .clicked()
                            {
                                clicked = Some(idx);
                            }
                        }
                    },
                );
                if let Some(idx) = clicked {
                    self.set_lang_selected(Some(entries[idx].clone()));
                    self.record_nav();
                }
            });
            ui.separator();
            detail_column_ui(ui, "lang_detail_scroll", |ui| {
                // take instead of cloning the row (related list and
                // all) every frame; restored below
                let selected = self.take_lang_selected();
                if let Some((key, value, related)) = &selected {
                    ui.label(egui::RichText::new(key.as_str()).strong().monospace());
                    let row_key = crate::app::RowRawKey::Lang {
                        source: self.lang_source(),
                        language: self.lang_choice(),
                        key: key.clone(),
                    };
                    if let Some(warning) = self.row_raw_typed_warning(&row_key) {
                        ui.label(egui::RichText::new(warning).color(WARNING).size(12.0));
                    }
                    ui.add_space(6.0);
                    ui.label(value.as_str());
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(self.t("ui_copy_key")).clicked() {
                            ui.ctx().copy_text(key.clone());
                            self.success_key("ui_copied_key", &[key.as_str()]);
                        }
                        if ui.button(self.t("ui_copy_value")).clicked() {
                            ui.ctx().copy_text(value.clone());
                            self.success_key("ui_copied_value", &[]);
                        }
                        if ui.button(self.t("ui_edit_lang")).clicked() {
                            self.open_lang_editor_standalone(key.clone(), value.clone());
                        }
                        // Scoped raw: this one entry with
                        // its <Table> wrapper, no siblings
                        // (whole-file Raw section below stays).
                        if ui.button(self.t("ui_open_entry_raw")).clicked() {
                            self.open_single_raw_lang(
                                key.clone(),
                                value.clone(),
                                self.lang_choice(),
                                self.lang_source(),
                            );
                        }
                    });
                    if !related.is_empty() {
                        ui.add_space(8.0);
                        // Same shape as item Related: collapsed by
                        // default, opens to every referencing row.
                        related_section(ui, related.len(), ("lang_related", key.as_str()), |ui| {
                            for (attr, class, label, id) in related {
                                if related_row(ui, class, label, &format!("{attr} · {id}")) {
                                    // Funnel jump to the Items
                                    // kind: lang mod pool first,
                                    // then base game; not-found
                                    // is reported by goto.
                                    self.goto(
                                        BrowserKind::Items,
                                        crate::app::GotoIdentity::ItemRow {
                                            class: (*class).to_owned(),
                                            id: id.clone(),
                                            path: None,
                                        },
                                        super::PageSource::from_mod_index(self.lang_source()),
                                        crate::app::LoadPolicy::Never,
                                    );
                                }
                            }
                        });
                    }
                    // Raw section: the containing
                    // localization XML opened at this key
                    // (highlighted), editable under the
                    // shared dirty rules. Which file in the
                    // pak holds the key resolves on a worker
                    // when expanded; collapsed loads nothing.
                    if let Some((root, _root_is_mod, stale_note)) =
                        self.row_raw_root(self.lang_source(), true)
                    {
                        let key_identity = crate::app::RowRawKey::Lang {
                            source: self.lang_source(),
                            language: self.lang_choice(),
                            key: key.clone(),
                        };
                        let typed_dirty = self.row_typed_dirty(&key_identity);
                        self.row_raw_section_ui(
                            ui,
                            RowRawRequest {
                                anchor: modforge_core::row_anchor::RowAnchor::for_lang_key(key),
                                containing: format!(
                                    "{} localization XML",
                                    self.lang_choice().display_name()
                                ),
                                typed_dirty,
                                stale_note,
                                resolve: RowResolve::Lang {
                                    root,
                                    language: self.lang_choice(),
                                    key,
                                },
                                key: key_identity,
                            },
                        );
                    } else {
                        muted_label(
                            ui,
                            "Raw file unavailable: no game directory configured (Settings).",
                        );
                    }
                } else {
                    muted_label(ui, self.t("ui_select_entry"));
                }
                if self.lang_selected().is_none() {
                    self.set_lang_selected(selected);
                }
            });
        });
        self.note_list_visible("lang_list", visible);
        if let Some(idx) = keyboard_idx {
            self.set_lang_selected(Some(entries[idx].clone()));
        }
        if enter && let Some((key, value, _)) = self.lang_selected().cloned() {
            self.open_lang_editor_standalone(key, value);
        }
        if self.lang_cache.is_none()
            && lang_key.0 == self.items_generation
            && lang_key.1 == self.lang_source()
            && lang_key.2 == self.lang_choice()
        {
            self.lang_cache = Some((lang_key, entries));
        }
    }

    /// Load the chosen game language on a worker (was a
    /// main-thread pak read freezing the UI); result inserts
    /// via `JobMsg::LanguageLoaded`.
    pub(crate) fn load_language_async_for(&mut self, lang: modforge_core::language::Language) {
        let Some(game_dir) = self.forge.as_ref().map(|f| f.user_config.game_dir.clone()) else {
            return;
        };
        if game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            return;
        }
        crate::jobs::spawn_gated!(self, self.lang_gate, lang, |token, tx| {
            let map = modforge_core::localization::load_one_language(&game_dir, lang);
            let _ = tx.send(super::JobMsg::LanguageLoaded(token, map));
        });
    }

    pub(super) fn ensure_lang_entries(&mut self) {
        if self.lang_cache.as_ref().is_some_and(|(key, _)| {
            key.0 == self.items_generation
                && key.1 == self.lang_source()
                && key.2 == self.lang_choice()
        }) {
            return;
        }
        let key = (
            self.items_generation,
            self.lang_source(),
            self.lang_choice(),
        );
        let entries = self.build_lang_entries();
        self.lang_cache = Some((key, entries));
        self.lang_filtered = None;
    }

    /// Filter base-row indices by the search text (alloc-free
    /// case-insensitive match; base rows stay sorted, so the
    /// filtered order is the display order).
    pub(super) fn ensure_lang_filtered(&mut self) {
        if self.lang_filtered.as_ref().is_some_and(|(key, _)| {
            key.0 == self.browser.kinds[BrowserKind::Localization].list.search
                && key.1 == self.lang_type_filter()
        }) {
            return;
        }
        let needle = self.browser.kinds[BrowserKind::Localization]
            .list
            .search
            .clone();
        let type_filter = self.lang_type_filter();
        let indices: Vec<usize> = self
            .lang_cache
            .as_ref()
            .map(|(_, entries)| {
                entries
                    .iter()
                    .enumerate()
                    .filter(|(_, (k, v, related))| {
                        (match type_filter {
                            LangTypeFilter::All => true,
                            LangTypeFilter::OnlyWithItem => !related.is_empty(),
                            LangTypeFilter::Attr(hint) => {
                                related.iter().any(|(attr, _, _, _)| attr == hint)
                            }
                        }) && (needle.is_empty()
                            || modforge_core::util::contains_ignore_case(k, &needle)
                            || modforge_core::util::contains_ignore_case(v, &needle))
                    })
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default();
        self.lang_filtered = Some(((needle, type_filter), indices.into()));
    }

    pub(super) fn build_lang_entries(&self) -> Vec<crate::app::LangRow> {
        let data = self.source_data(self.lang_source());
        let Some(map) = data.localizations.get(&self.lang_choice()) else {
            return Vec::new();
        };
        // every row referencing each key, for the Related section
        let mut by_key: std::collections::HashMap<
            String,
            Vec<(String, &'static str, String, String)>,
        > = std::collections::HashMap::new();
        for item in &data.items {
            for (attr, key) in item.lang_keys() {
                by_key.entry(key).or_default().push((
                    attr.to_owned(),
                    item.entry.class,
                    item.display_label(),
                    item.id.clone(),
                ));
            }
        }
        // All rows, unfiltered: type filter applies to the
        // index cache, so changing it never rebuilds this.
        let mut out: Vec<crate::app::LangRow> = map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone(), by_key.remove(k).unwrap_or_default()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}
