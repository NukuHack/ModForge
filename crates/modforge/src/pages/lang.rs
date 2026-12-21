//! lang page.

use super::{
    combo_value, kind_controls, kind_status_line, language_selector, list_column, list_column_ui,
    list_selectable_font, list_width, load_prompt, loading_prompt, muted_label, related_row,
    related_section, search_field, vscroll_min, App, BrowserKind, LangTypeFilter, ModItem, Page,
    RowRawRequest, RowResolve, LANG_ATTR_HINTS, MUTED, WARNING,
};

impl App {
    // ── Localization browser ──────────────────────────────────────────────

    pub(super) fn lang_page(&mut self, ui: &mut egui::Ui) {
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
        let status =
            language_loaded.then(|| format!("{} localization", self.lang_choice().display_name()));
        kind_status_line(ui, status.as_deref().map(|t| (t, MUTED)));
        if !language_loaded {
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
                        if self.busy.is_some() {
                            loading_prompt(ui, &self.t("ui_loading"), &note);
                        } else if load_prompt(
                            ui,
                            &format!("Load {}", self.lang_choice().display_name()),
                            &note,
                        ) {
                            self.load_language_async();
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
                ui.vertical(|ui| {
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
        ui.horizontal_top(|ui| {
            let (list_width, _) = list_column(ui, 24.0, 16, 120);
            list_column_ui(ui, list_width, |ui| {
                if filtered.is_empty() {
                    muted_label(
                        ui,
                        self.tf(
                            "ui_no_localization_data",
                            &[self.lang_choice().display_name()],
                        ),
                    );
                }
                // Virtualized rows: base-game localization is tens of
                // thousands of entries; laying out even 2000 labels per
                // frame made this page run at ~2fps. Only the visible
                // rows exist as widgets now.
                let mut clicked: Option<usize> = None;
                vscroll_min("lang_list", 320.0, self.browser_list_height()).show_rows(
                    ui,
                    22.0,
                    filtered.len(),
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
                }
            });
            ui.separator();
            ui.vertical(|ui| {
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
                    });
                    if !related.is_empty() {
                        ui.add_space(8.0);
                        // Same shape as item Related: collapsed by
                        // default, opens to every referencing row.
                        related_section(ui, related.len(), ("lang_related", key.as_str()), |ui| {
                            for (attr, class, label, id) in related {
                                if related_row(ui, class, label, &format!("{attr} · {id}"))
                                    && let Some((source, item)) = self.find_item(class, id)
                                {
                                    // Jump within Browser to the
                                    // Items kind (no navigate
                                    // toast / source change).
                                    self.page = Page::Browser;
                                    self.set_browser(BrowserKind::Items);
                                    self.select_item_from(source, item);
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
    pub(super) fn load_language_async(&mut self) {
        let Some(game_dir) = self.forge.as_ref().map(|f| f.user_config.game_dir.clone()) else {
            return;
        };
        if game_dir.trim().is_empty() {
            self.warn_key("ui_loadout_no_gamedir", &[]);
            return;
        }
        let lang = self.lang_choice();
        crate::jobs::spawn_gated!(self, self.lang_gate, lang, |token, tx| {
            let map = modforge_core::localization::load_one_language(&game_dir, lang);
            let _ = tx.send(super::JobMsg::LanguageLoaded(token, map));
        });
    }

    /// Referencing item with its source: the lang mod first,
    /// then base game — the jump must land on the source the
    /// row was actually found in, not assume the lang source.
    pub(super) fn find_item(&self, class: &str, id: &str) -> Option<(Option<usize>, ModItem)> {
        let forge = self.forge.as_ref()?;
        let sources: Vec<(Option<usize>, &Vec<ModItem>)> = match self.lang_source() {
            Some(i) => vec![
                (Some(i), &forge.mods.get(i).unwrap_or(&forge.game).items),
                (None, &forge.game.items),
            ],
            None => vec![(None, &forge.game.items)],
        };
        sources.into_iter().find_map(|(source, items)| {
            items
                .iter()
                .find(|item| item.entry.class == class && item.id == id)
                .map(|item| (source, item.clone()))
        })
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
