//! items page.

use super::{
    danger_button, header, icon_rgba_by_id, load_button, mod_folder, muted_label, muted_small,
    related_row, related_section, search_field, section_label, small_hover_button,
    starting_inventory_read, starting_inventory_write, truncate_ellipsis, vscroll_min, App,
    BundleIds, BundleScope, ConfirmAction, ItemDetailCache, ItemEntry, JobMsg, ModItem, Modal,
    RelationCache, ACCENT, MUTED,
};

impl App {
    pub(super) fn items_page(&mut self, ui: &mut egui::Ui) {
        header(ui, &self.t("ui_items"));
        muted_small(ui, self.t("ui_items_tbl_note"));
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
            let mut source = self.item_source;
            self.mod_selector(ui, "items_mod", &mut source, true);
            if source != self.item_source {
                self.item_source = source;
                self.selected_item = None;
            }
            let type_label = ui.label(self.t("ui_type"));
            egui::ComboBox::from_id_salt("items_type")
                .selected_text(match self.item_type_filter {
                    Some(entry) => std::borrow::Cow::Owned(entry.display_name()),
                    None => std::borrow::Cow::Borrowed("All Types"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.item_type_filter, None, "All Types");
                    static ENTRIES: std::sync::OnceLock<Vec<&'static ItemEntry>> =
                        std::sync::OnceLock::new();
                    let entries = ENTRIES.get_or_init(|| {
                        let mut entries: Vec<&'static ItemEntry> = ItemEntry::all()
                            .iter()
                            .filter(|e| e.show_in_display)
                            .collect();
                        entries.sort_by_key(|e| e.display_name());
                        entries.dedup_by_key(|e| e.class);
                        entries
                    });
                    for &entry in entries {
                        ui.selectable_value(
                            &mut self.item_type_filter,
                            Some(entry),
                            entry.display_name(),
                        );
                    }
                })
                .response
                .labelled_by(type_label.id);
            let hint = self.t("ui_search_all");
            search_field(ui, &mut self.item_search, &hint, 260.0, Some("item_search"));
        });
        ui.add_space(8.0);
        // Take the cached indices out for the frame: the list and
        // detail closures need &mut self, so a plain &[usize] borrow
        // of the cache cannot span them. Restored below if the key
        // still matches (detail actions may bump the generation).
        self.ensure_filtered_item_indices();
        let Some((filter_key, items)) = self.filter_cache.take() else {
            return;
        };
        // A mod's items arrive with the mod scan (a selectable mod
        // is by construction loaded); base-game items need the
        // game-data load. Selector changes load nothing — the
        // empty-state Load button below is the deliberate trigger,
        // same as Materials/Files.
        let source_loaded = self.item_source.is_some() || self.forge().game_data_loaded;
        let mut load_clicked = false;
        ui.horizontal_top(|ui| {
            let list_width = (ui.available_width() * 0.42).max(280.0);
            ui.vertical(|ui| {
                ui.set_width(list_width);
                ui.set_max_width(list_width);
                {
                    if !source_loaded {
                        muted_label(ui, self.t("ui_items_not_loaded"));
                        if load_button(ui, &self.t("ui_load_items")) {
                            load_clicked = true;
                        }
                    } else if items.is_empty() {
                        muted_label(ui, self.t("ui_no_items_to_display"));
                    }
                    let row_count = if source_loaded { items.len() } else { 0 };
                    let mut clicked: Option<usize> = None;
                    vscroll_min("items_list", 320.0, self.page_list_height(150.0)).show_rows(
                        ui,
                        24.0,
                        row_count,
                        |ui, range| {
                            for &idx in &items[range] {
                                // Lightweight row data only. Cloning the
                                // whole ModItem (attributes, nested XML)
                                // for every visible row on every frame
                                // was the scroll lag.
                                let (selected, label, icon_id) = {
                                    let item = &self.source_items(self.item_source)[idx];
                                    // Identity compare, not deep
                                    // ModItem equality over every
                                    // attribute of every visible row.
                                    let selected = self.selected_item.as_ref().is_some_and(|s| {
                                        s.entry.class == item.entry.class
                                            && s.id == item.id
                                            && s.path == item.path
                                    });
                                    let text = format!(
                                        "{} · {}",
                                        item.entry.class,
                                        item.display_label_ref()
                                    );
                                    let label = truncate_ellipsis(text, 52, 52);
                                    (selected, label, item.icon_id_ref().map(str::to_owned))
                                };
                                ui.horizontal(|ui| {
                                    let tex = icon_id
                                        .as_deref()
                                        .and_then(|id| self.icon_texture_for_id(ui.ctx(), id));
                                    if let Some(tex) = tex {
                                        ui.image((tex.id(), egui::vec2(20.0, 20.0)));
                                    } else {
                                        ui.add_space(24.0);
                                    }
                                    if ui.selectable_label(selected, label).clicked() {
                                        clicked = Some(idx);
                                    }
                                });
                            }
                        },
                    );
                    if let Some(idx) = clicked {
                        let item = self.source_items(self.item_source)[idx].clone();
                        self.select_item(item);
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                self.item_detail(ui);
            });
        });
        if load_clicked {
            self.load_base_items();
            return;
        }
        if self.filter_cache.is_none() && self.filter_key_matches(&filter_key) {
            self.filter_cache = Some((filter_key, items));
        }
    }

    /// Items page Load button (base game selected, game data not
    /// loaded yet): load game data only — mods keep whatever
    /// state they had — on a worker, splash meanwhile, same
    /// take-forge pattern as Settings reload.
    pub(super) fn load_base_items(&mut self) {
        if self.busy.is_some() || self.game_dir_or_warn().is_none() {
            return;
        }
        if let Some(mut forge) = self.forge.take() {
            self.spawn_job_with_recovery(
                "ui_loading",
                crate::app::JobRecovery::RestoreForge,
                move |tx| {
                    forge.load_game_data();
                    let _ = tx.send(JobMsg::Reloaded(Box::new(forge)));
                },
            );
        }
    }

    pub(super) fn filter_key_matches(&self, key: &crate::app::FilterKey) -> bool {
        key.generation == self.items_generation
            && key.source == self.item_source
            && key.search == self.item_search
            && match (key.entry, self.item_type_filter) {
                (Some(a), Some(b)) => std::ptr::eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    pub(super) fn ensure_filtered_item_indices(&mut self) {
        // egui is immediate-mode: this ran a full scan + sort over every
        // base-game row on every frame. Cache keyed by generation (item
        // mutations bump it), source, type filter and search text.
        if self
            .filter_cache
            .as_ref()
            .is_some_and(|(key, _)| self.filter_key_matches(key))
        {
            return;
        }
        let key = crate::app::FilterKey {
            generation: self.items_generation,
            source: self.item_source,
            entry: self.item_type_filter,
            search: self.item_search.clone(),
        };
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
        self.filter_cache = Some((key, indices));
    }

    pub(super) fn ensure_relation_cache(&mut self) {
        let fresh = self.relation_cache.as_ref().is_some_and(|cache| {
            cache.generation == self.items_generation && cache.source == self.item_source
        });
        if fresh {
            return;
        }
        let Some(forge) = &self.forge else { return };
        let mut pool: Vec<(Option<usize>, usize)> = Vec::new();
        let mut refs: Vec<&ModItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let sources: Vec<(Option<usize>, &Vec<ModItem>)> = match self.item_source {
            Some(i) => vec![
                (Some(i), &forge.mods.get(i).unwrap_or(&forge.game).items),
                (None, &forge.game.items),
            ],
            None => vec![(None, &forge.game.items)],
        };
        for (source, items) in sources {
            for (idx, item) in items.iter().enumerate() {
                if seen.insert((item.entry.class, item.id.as_str())) {
                    pool.push((source, idx));
                    refs.push(item);
                }
            }
        }
        let index = modforge_core::relations::RelationIndex::build_parallel(&refs);
        self.relation_cache = Some(RelationCache {
            generation: self.items_generation,
            source: self.item_source,
            pool,
            index,
        });
    }

    pub(super) fn pool_item(&self, pos: usize) -> Option<ModItem> {
        self.pool_item_ref(pos).cloned()
    }

    pub(super) fn pool_item_ref(&self, pos: usize) -> Option<&ModItem> {
        let cache = self.relation_cache.as_ref()?;
        let (source, idx) = cache.pool.get(pos)?;
        self.forge.as_ref()?;
        self.source_items(*source).get(*idx)
    }

    /// Clone bundle rows out of the pool — only when a copy /
    /// duplicate action actually fires, never per selection.
    /// Empty positions (item not in the pool) mean just itself.
    pub(super) fn materialize_bundle(
        &self,
        positions: &[usize],
        fallback: &ModItem,
    ) -> Vec<ModItem> {
        let items: Vec<ModItem> = positions
            .iter()
            .filter_map(|&pos| self.pool_item(pos))
            .collect();
        if items.is_empty() {
            vec![fallback.clone()]
        } else {
            items
        }
    }

    /// Item whose id is exactly `id`, for clickable attribute values.
    pub(super) fn item_by_id(&mut self, id: &str) -> Option<ModItem> {
        self.ensure_relation_cache();
        let pos = *self
            .relation_cache
            .as_ref()?
            .index
            .positions_with_id(id)
            .first()?;
        self.pool_item(pos)
    }

    /// Take the (direct or whole) bundle's pool positions out of
    /// its cache for the frame; the caller puts them back. Rows are
    /// cloned only when a copy/duplicate/jump action fires —
    /// deep-cloning up to 50 items on every selection, while
    /// Related sits collapsed, was pure click latency.
    pub(super) fn take_related_bundle(
        &mut self,
        item: &ModItem,
        scope: BundleScope,
    ) -> (crate::app::BundleKey, Vec<usize>) {
        let cache_slot = if scope == BundleScope::Direct {
            &mut self.direct_bundle_cache
        } else {
            &mut self.bundle_cache
        };
        if cache_slot.as_ref().is_some_and(|(key, _)| {
            key.generation == self.items_generation
                && key.source == self.item_source
                && key.class == item.entry.class
                && key.id == item.id
        }) && let Some(hit) = cache_slot.take()
        {
            return hit;
        }
        let key = crate::app::BundleKey {
            generation: self.items_generation,
            source: self.item_source,
            class: item.entry.class,
            id: item.id.clone(),
        };
        self.ensure_relation_cache();
        let positions: Vec<usize> = match self.relation_cache.as_ref() {
            Some(cache) => match cache.index.position_of(item.entry.class, &item.id) {
                Some(start) if scope == BundleScope::Direct => cache.index.direct_positions(start),
                Some(start) => cache.index.bundle_positions(start),
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        (key, positions)
    }

    pub(super) fn item_detail(&mut self, ui: &mut egui::Ui) {
        // Take the selection snapshot out for the frame (detail
        // actions need &mut self); restored below unless a jump
        // replaced it.
        let Some(item) = self.selected_item.take() else {
            ui.strong(self.t("ui_select_item"));
            muted_label(ui, self.t("ui_details_appear_here"));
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
        muted_small(ui, format!("{} {}", self.t("ui_path"), item.path));
        // Related items (Perk <-> PerkBuff <-> Buff etc.), excluding the
        // item itself — it is already on screen, listing it again under
        // Related was a duplicate. The full bundle (with self) is still
        // what the copy-bundle actions operate on.
        // Pool positions only; rows clone on copy/duplicate/jump.
        // Empty positions = item not in pool = bundle of just itself.
        let (bundle_key, bundle) = self.take_related_bundle(&item, BundleScope::Whole);
        let (direct_key, direct_bundle) = self.take_related_bundle(&item, BundleScope::Direct);
        let bundle_len = bundle.len().max(1);
        let direct_len = direct_bundle.len().max(1);
        // (scope, copy-to-mod target) or (scope, duplicate-here mod)
        let mut pending_bundle_modal: Option<(BundleScope, usize)> = None;
        let mut pending_duplicate: Option<(BundleScope, usize)> = None;
        // Pre-rendered detail rows, rebuilt only when the selection
        // or item data changes — not on every frame while scrolling.
        let detail_fresh = self.detail_cache.as_ref().is_some_and(|cache| {
            cache.key.generation == self.items_generation
                && cache.key.source == self.item_source
                && cache.key.class == item.entry.class
                && cache.key.id == item.id
        });
        if !detail_fresh {
            let detail_key = crate::app::BundleKey {
                generation: self.items_generation,
                source: self.item_source,
                class: item.entry.class,
                id: item.id.clone(),
            };
            self.detail_cache = Some(ItemDetailCache {
                key: detail_key,
                related: bundle
                    .iter()
                    .filter_map(|&pos| self.pool_item_ref(pos).map(|rel| (pos, rel)))
                    .filter(|(_, rel)| !(rel.entry.class == item.entry.class && rel.id == item.id))
                    .map(|(pos, rel)| (pos, rel.entry.class, rel.display_label(), rel.id.clone()))
                    .collect(),
                attrs: {
                    let link_ids: std::collections::HashSet<&str> = item
                        .attributes()
                        .iter()
                        .filter_map(|attr| match &attr.value {
                            modforge_core::model::AttrValue::Str(v)
                            | modforge_core::model::AttrValue::Uuid(v)
                                if v != &item.id
                                    && !item.entry.id_keys().any(|k| k == attr.name) =>
                            {
                                Some(v.as_str())
                            }
                            _ => None,
                        })
                        .filter(|v| {
                            self.relation_cache
                                .as_ref()
                                .is_some_and(|cache| !cache.index.positions_with_id(v).is_empty())
                        })
                        .collect();
                    item.attributes()
                        .iter()
                        .enumerate()
                        .map(|(index, attr)| {
                            let value = attr.display_value();
                            let shown = truncate_ellipsis(value, 300, 300);
                            let copy_xml = matches!(
                                &attr.value,
                                modforge_core::model::AttrValue::XmlNode(node)
                                    if node.descendant_count_capped(3) > 3
                            );
                            let link = match &attr.value {
                                modforge_core::model::AttrValue::Str(v)
                                | modforge_core::model::AttrValue::Uuid(v)
                                    if link_ids.contains(v.as_str()) =>
                                {
                                    Some(v.clone())
                                }
                                _ => None,
                            };
                            (index, attr.name, shown, copy_xml, link)
                        })
                        .collect()
                },
                storm_xml: item.storm().map(modforge_core::storm::Storm::serialize),
            });
        }
        let Some(detail) = self.detail_cache.take() else {
            // Cache was just built above; if it vanished anyway,
            // restore the selection and render nothing this frame.
            self.selected_item = Some(item);
            return;
        };
        let related = &detail.related;
        let mut jump: Option<ModItem> = None;
        let mut jump_pos: Option<usize> = None;
        let mut jump_id: Option<&str> = None;
        // One scroll area for actions + related + attributes, with its
        // own id so it never shares scroll state with the items list,
        // and auto_shrink off so the scrollbar stays at the right edge
        // instead of jumping with the widest visible row.
        vscroll_min("item_detail", 320.0, self.page_list_height(210.0)).show(ui, |ui| {
            ui.group(|ui| {
                section_label(ui, "Actions");
                ui.horizontal_wrapped(|ui| {
                    if ui.button(self.t("ui_copy_id")).clicked() {
                        ui.ctx().copy_text(item.id.clone());
                        self.success_key("ui_copied_id", &[&item.id]);
                    }
                    if ui.button(self.t("ui_copy_all_details")).clicked() {
                        ui.ctx().copy_text(item.details());
                        self.success_key("ui_copied_all_details", &[]);
                    }
                    if let Some(command) = item.console_command()
                        && ui
                            .button(self.t("ui_copy_console_command"))
                            .on_hover_text(&command)
                            .clicked()
                    {
                        ui.ctx().copy_text(command.clone());
                        self.success_key("ui_copied_console_command", &[&command]);
                    }
                    if ui.button(self.t("ui_edit_item")).clicked() {
                        self.open_item_editor(item.clone(), self.item_source);
                    }
                    if ui.button(self.t("ui_add_to_mod")).clicked() {
                        self.modal = Some(Modal::AddToMod {
                            item: item.clone(),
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
                        && item.icon_id_ref().is_some()
                        && ui.button(self.t("ui_replace_icon")).clicked()
                    {
                        self.replace_icon(&item);
                    }
                    if let Some(mod_index) = self.item_source
                        && danger_button(ui, "✕").clicked()
                    {
                        let title = self.t("ui_delete_item_title");
                        let body = self.tf("ui_delete_item_confirm", &[&item.id]);
                        self.confirm(
                            title,
                            body,
                            ConfirmAction::DeleteItem {
                                mod_index,
                                item: Box::new(item.clone()),
                            },
                        );
                    }
                });
            });
            if !related.is_empty() {
                ui.add_space(8.0);
                // Collapsed by default: relations run both ways, so
                // this list is often dozens of rows the user did
                // not ask for. Direct references are clickable in
                // the attribute list below instead.
                related_section(
                    ui,
                    related.len(),
                    ("related", item.entry.class, &item.id),
                    |ui| {
                        for (pos, class, label, id) in related {
                            if related_row(ui, class, label, id) {
                                jump_pos = Some(*pos);
                            }
                        }
                        // Direct is a subset of the whole bundle, so
                        // equal lengths mean identical sets: one
                        // button instead of two doing the same thing.
                        let same = direct_len == bundle_len;
                        ui.horizontal_wrapped(|ui| {
                            let copies: [(String, &str, BundleScope); 2] = if same {
                                [
                                    (
                                        format!("Copy bundle ({bundle_len}) to mod…"),
                                        "",
                                        BundleScope::Whole,
                                    ),
                                    (String::new(), "", BundleScope::Whole),
                                ]
                            } else {
                                [
                                    (
                                        format!("Copy direct ({direct_len}) to mod…"),
                                        "This item plus rows directly connected to it (one layer)",
                                        BundleScope::Direct,
                                    ),
                                    (
                                        format!("Copy whole bundle ({bundle_len}) to mod…"),
                                        "Everything connected, transitively",
                                        BundleScope::Whole,
                                    ),
                                ]
                            };
                            for (label, hover, scope) in
                                copies.iter().take(if same { 1 } else { 2 })
                            {
                                let mut button = ui.button(label);
                                if !hover.is_empty() {
                                    button = button.on_hover_text(*hover);
                                }
                                if button.clicked() {
                                    // Deferred: rows materialize
                                    // into the modal after the scroll
                                    // closure, only on this click.
                                    pending_bundle_modal =
                                        Some((*scope, self.item_source.unwrap_or(0)));
                                }
                            }
                            if let Some(mod_index) = self.item_source {
                                let duplicates: [(&str, BundleScope); 2] = if same {
                                    [
                                        ("Duplicate bundle here (new ids)", BundleScope::Whole),
                                        ("", BundleScope::Whole),
                                    ]
                                } else {
                                    [
                                        ("Duplicate direct here (new ids)", BundleScope::Direct),
                                        (
                                            "Duplicate whole bundle here (new ids)",
                                            BundleScope::Whole,
                                        ),
                                    ]
                                };
                                for (label, scope) in
                                    duplicates.iter().take(if same { 1 } else { 2 })
                                {
                                    if ui.button(*label).clicked() {
                                        pending_duplicate = Some((*scope, mod_index));
                                    }
                                }
                            }
                        });
                    },
                );
            }
            // STORM items have no attribute rows; show the document
            // XML where an ordinary item's data would be.
            if let Some(storm_xml) = &detail.storm_xml {
                ui.add_space(8.0);
                section_label(ui, "XML preview");
                ui.add(
                    egui::Label::new(egui::RichText::new(storm_xml).monospace().size(12.0))
                        .selectable(true),
                );
            }
            ui.add_space(8.0);
            for (index, name, shown, copy_xml, link) in &detail.attrs {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{name}:"))
                            .color(ACCENT)
                            .size(13.0),
                    );
                    if let Some(target_id) = link {
                        // The referenced id itself is the link.
                        if ui
                            .link(egui::RichText::new(shown).size(13.0).monospace())
                            .on_hover_text("Open the referenced item")
                            .clicked()
                        {
                            jump_id = Some(target_id);
                        }
                    } else {
                        ui.add(
                            egui::Label::new(egui::RichText::new(shown).size(13.0))
                                .selectable(true),
                        );
                    }
                    if *copy_xml
                        && small_hover_button(
                            ui,
                            "Copy XML",
                            "Copy the full nested XML tree (the preview is bounded)",
                        )
                        && let Some(modforge_core::model::AttrValue::XmlNode(node)) =
                            item.attributes().get(*index).map(|attr| &attr.value)
                    {
                        ui.ctx().copy_text(node.render(0));
                    }
                });
            }
        });
        if let Some(id) = jump_id {
            jump = self.item_by_id(id);
        } else if let Some(pos) = jump_pos {
            jump = self.pool_item(pos);
        }
        self.detail_cache = Some(detail);
        if let Some((scope, selected)) = pending_bundle_modal {
            let positions = if scope == BundleScope::Direct {
                &direct_bundle
            } else {
                &bundle
            };
            let items = self.materialize_bundle(positions, &item);
            self.modal = Some(Modal::AddBundleToMod {
                items,
                selected,
                ids: BundleIds::AssignNew,
            });
        }
        if let Some((scope, mod_index)) = pending_duplicate {
            let positions = if scope == BundleScope::Direct {
                &direct_bundle
            } else {
                &bundle
            };
            let items = self.materialize_bundle(positions, &item);
            self.add_bundle_to_mod(&items, mod_index, BundleIds::AssignNew);
        }
        if self.bundle_cache.is_none() {
            self.bundle_cache = Some((bundle_key, bundle));
        }
        if self.direct_bundle_cache.is_none() {
            self.direct_bundle_cache = Some((direct_key, direct_bundle));
        }
        if let Some(target) = jump {
            self.select_item(target);
        } else if self.selected_item.is_none() {
            self.selected_item = Some(item);
        }
    }

    pub(super) fn icon_texture(
        &mut self,
        ctx: &egui::Context,
        item: &ModItem,
    ) -> Option<egui::TextureHandle> {
        self.icon_texture_for_id(ctx, item.icon_id_ref()?)
    }

    pub(super) fn icon_texture_for_id(
        &mut self,
        ctx: &egui::Context,
        icon_id: &str,
    ) -> Option<egui::TextureHandle> {
        // same icon id in different mods can be different art;
        // nested maps so a hit needs no key allocation
        if let Some(cached) = self
            .icon_cache
            .get(&self.item_source)
            .and_then(|by_id| by_id.get(icon_id))
        {
            // hits and misses alike: a missing icon must not rescan
            // every icon in the game on every frame
            return cached.clone();
        }
        let key = (self.item_source, icon_id.to_owned());
        let texture = (|| {
            let forge = self.forge.as_ref()?;
            let mod_data = match self.item_source {
                Some(i) => forge.mods.get(i).unwrap_or(&forge.game),
                None => &forge.game,
            };
            let rgba = icon_rgba_by_id(icon_id, mod_data, &forge.game)?;
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width as usize, rgba.height as usize],
                &rgba.pixels,
            );
            Some(ctx.load_texture(
                format!("icon-{:?}-{}", key.0, key.1),
                image,
                egui::TextureOptions::LINEAR,
            ))
        })();
        self.icon_cache
            .entry(key.0)
            .or_default()
            .insert(key.1, texture.clone());
        texture
    }

    pub(super) fn replace_icon(&mut self, item: &ModItem) {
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
        // Reading + BC7-converting a user-picked image can take
        // a while on a large file: worker, IconReplaced result.
        self.spawn_job("ui_loading", move |tx| {
            let result = (|| -> Result<Vec<u8>, modforge_core::error::Error> {
                let bytes = std::fs::read(&file)?;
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
                match result.converted_dds() {
                    Some(dds) => Ok(dds.to_vec()),
                    None => Err(modforge_core::error::Error::msg(result.summary())),
                }
            })();
            let _ = tx.send(JobMsg::IconReplaced {
                mod_index,
                icon_id,
                result,
            });
        });
    }

    pub(super) fn toggle_starting_inventory(&mut self, item: &ModItem) {
        let Some(mod_index) = self.item_source else {
            self.warn_key("ui_starting_inventory_not_in_mod", &[]);
            return;
        };
        let forge = self.forge();
        if forge.user_config.game_dir.trim().is_empty() {
            self.warn_key("ui_starting_inventory_not_in_mod", &[]);
            return;
        }
        let Some(name) = item.attr_string("Name") else {
            self.warn_key("ui_starting_inventory_not_in_mod", &[]);
            return;
        };
        let folder = mod_folder(&forge.user_config.game_dir, &forge.mods[mod_index].id);
        let mut names = starting_inventory_read(&folder);
        let added = !names.contains(&name);
        let key = if added {
            "ui_starting_inventory_added"
        } else {
            "ui_starting_inventory_removed"
        };
        let message = self.tf(key, &[&name]);
        if added {
            names.push(name);
        } else {
            names.retain(|n| n != &name);
        }
        let _ = starting_inventory_write(&folder, &names);
        self.success(message);
    }
}
