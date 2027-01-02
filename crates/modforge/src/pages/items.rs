//! items page.

use super::{
    combo_value, danger_button, detail_column_ui, icon_rgba_by_id, kind_controls, kind_count,
    kind_status_line, list_column_ui, list_selectable, list_width, loading_placeholder, mod_folder,
    muted_label, muted_small, related_row, related_section, search_field, section_label,
    small_hover_button, starting_inventory_read, starting_inventory_write, truncate_ellipsis,
    vscroll_rows, App, AttrLink, BrowserKind, BundleIds, BundleScope, ConfirmAction,
    ItemDetailCache, ItemEntry, JobMsg, ListKey, ModItem, Modal, RelationCache, RowRawRequest,
    RowResolve, ACCENT, MUTED, WARNING,
};

/// Classify an item attribute value as a clickable Browser
/// relation. Order matters: an icon id is a texture even
/// though no item row carries it, a `ui_*` value is a
/// localization key, a model path is a generic file; only
/// then does the loaded pool decide item vs unresolved.
pub(super) fn classify_attr_link(name: &str, value: &str, in_pool: bool) -> Option<AttrLink> {
    use modforge_core::util::{contains_ignore_case, ends_with_ignore_case, eq_ignore_case};
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    // Allocation-free case checks: this runs per attribute on
    // every item click (detail-cache build); it used to
    // lowercase both name and value first.
    // UiSound is an ItemUiSound table id (ui_inv_item_weapon_shield),
    // not a localization key despite the ui_ prefix and not an
    // audio file: the actual sound is an FMOD event in a bank.
    if eq_ignore_case(name, "UiSound") {
        return Some(if in_pool {
            AttrLink::Item(v.to_owned())
        } else {
            AttrLink::Unresolved
        });
    }
    // One home for the texture-reference rule, shared with
    // the reverse index (Textures "Used by").
    if modforge_core::texture_refs::is_texture_ref_attr(name, v) {
        return Some(AttrLink::Texture(v.to_owned()));
    }
    // Localization keys: UIName-style attrs, ui_* values on
    // ui-named attrs, and *_ui_name/_ui_desc/_ui_lore_desc
    // attrs (perk_ui_name = perk_onslaught_name — the value
    // carries no ui_ prefix, the attribute name is the tell).
    if matches!(name, "UIName" | "UIDesc" | "UIInfo")
        || (v.starts_with("ui_") && contains_ignore_case(name, "ui"))
        || (contains_ignore_case(name, "_ui_")
            && (ends_with_ignore_case(name, "_name")
                || ends_with_ignore_case(name, "_desc")
                || ends_with_ignore_case(name, "_info")))
    {
        return Some(AttrLink::Localization(v.to_owned()));
    }
    if ends_with_ignore_case(v, ".mtl") {
        return Some(AttrLink::Material(v.to_owned()));
    }
    if ends_with_ignore_case(v, ".adb") {
        return Some(AttrLink::Adb(v.to_owned()));
    }
    if ends_with_ignore_case(v, ".lua") || contains_ignore_case(name, "script") {
        return Some(AttrLink::Script(v.to_owned()));
    }
    if [".cgf", ".skin", ".chr", ".cga", ".cdf"]
        .iter()
        .any(|ext| ends_with_ignore_case(v, ext))
        || eq_ignore_case(name, "model")
    {
        return Some(AttrLink::File(v.to_owned()));
    }
    if in_pool {
        return Some(AttrLink::Item(v.to_owned()));
    }
    if modforge_core::audio::is_playable_audio(v)
        || contains_ignore_case(name, "sound")
        || contains_ignore_case(name, "audio")
    {
        return Some(AttrLink::Audio(v.to_owned()));
    }
    if v.starts_with("ui_") {
        return Some(AttrLink::Localization(v.to_owned()));
    }
    let known_ref = matches!(
        name,
        "perk_id"
            | "first_perk_id"
            | "second_perk_id"
            | "forward_perk_id"
            | "buff_id"
            | "item_id"
            | "parent_id"
            | "owner_id"
            | "BlacksmithRecipeId"
    ) || name.ends_with("Id")
        || name.ends_with("_id")
        || contains_ignore_case(name, "preset");
    if known_ref {
        return Some(AttrLink::Unresolved);
    }
    None
}

impl App {
    pub(super) fn items_page(&mut self, ui: &mut egui::Ui) {
        let key = self.list_keyboard(ui, self.item_kind());
        kind_controls(ui, |ui| {
            let kind = self.item_kind();
            let mut source = self.item_source();
            self.mod_selector(ui, "items_mod", &mut source, true, None);
            if source != self.item_source() {
                self.set_item_source(source);
                self.set_selected_item(None);
            }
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
            combo_value(
                ui,
                "items_type",
                &self.t("ui_type"),
                match self.item_type_filter() {
                    Some(entry) => std::borrow::Cow::Owned(entry.display_name()),
                    None => std::borrow::Cow::Borrowed("All Types"),
                },
                self.item_type_filter_mut(),
                std::iter::once((None, std::borrow::Cow::Borrowed("All Types"))).chain(
                    entries
                        .iter()
                        .map(|&entry| (Some(entry), std::borrow::Cow::Owned(entry.display_name()))),
                ),
            );
            let hint = self.t("ui_search_all");
            search_field(
                ui,
                &mut self.browser.kinds[kind].list.search,
                &hint,
                260.0,
                Some("item_search"),
            );
        });
        // Arc-clone the cached indices for the frame: the list
        // and detail closures need &mut self, so a plain
        // &[usize] borrow of the cache cannot span them. (Was
        // take + restore-if-key-still-matches; the Load-button
        // early return below dropped the cache entirely.)
        self.ensure_filtered_item_indices();
        let Some(items) = self
            .filter_cache
            .as_ref()
            .map(|(_, indices)| indices.clone())
        else {
            return;
        };
        // The mod scan is metadata-only: a mod's items load
        // on demand; base-game items need the game-data
        // load. Selector changes load nothing — the
        // empty-state Load button below is the deliberate
        // trigger, same as Materials/Files.
        let source_loaded = match self.item_source() {
            Some(i) => self.forge().mods.get(i).is_some_and(|m| !m.is_metadata()),
            None => self.forge().game_data_loaded,
        };
        let noun = if self.item_kind() == BrowserKind::Storm {
            "storm items"
        } else {
            "items"
        };
        let total = self.source_items(self.item_source()).len();
        let pointed = super::PageSource::from_mod_index(self.item_source());
        let status = if source_loaded {
            format!(
                "{} — {}",
                self.source_label_for(&pointed),
                kind_count(items.len(), total, noun)
            )
        } else {
            self.not_loaded_status(&pointed, None)
        };
        kind_status_line(ui, Some((status.as_str(), MUTED)));
        // Keyboard: Up/Down move in the filtered rows
        // (selection only, no history step per row);
        // Enter opens the item/STORM editor.
        // Identity scan only on an arrow key, never per frame.
        let pos = if source_loaded && matches!(key, Some(ListKey::Up | ListKey::Down)) {
            items.iter().position(|&idx| {
                let item = &self.source_items(self.item_source())[idx];
                self.selected_item().is_some_and(|sel| {
                    sel.entry.class == item.entry.class
                        && sel.id == item.id
                        && sel.path == item.path
                })
            })
        } else {
            None
        };
        let (keyboard_idx, enter) = if source_loaded {
            self.list_key_step_pos(
                key,
                &items,
                pos,
                "items_list",
                24.0,
                self.browser_list_height(),
            )
        } else {
            (None, false)
        };
        let mut load_clicked = false;
        let scroll = self.take_list_scroll("items_list");
        let mut visible = 0..0;
        ui.horizontal_top(|ui| {
            let list_width = list_width(ui);
            list_column_ui(ui, list_width, |ui| {
                {
                    if self.list_load_prompt(
                        ui,
                        source_loaded,
                        &match self.item_source() {
                            Some(index) => self
                                .mod_content_load(index)
                                .unwrap_or(crate::app::QueuedLoad::Mods),
                            None => crate::app::QueuedLoad::GameData,
                        },
                        &self.t("ui_load_items"),
                        &self.t("ui_items_not_loaded"),
                        items.is_empty(),
                        total,
                        noun,
                    ) {
                        load_clicked = true;
                    }
                    let row_count = if source_loaded { items.len() } else { 0 };
                    let mut clicked: Option<usize> = None;
                    vscroll_rows(
                        ui,
                        "items_list",
                        self.browser_list_height(),
                        scroll,
                        24.0,
                        row_count,
                        &mut visible,
                        |ui, range| {
                            for &idx in &items[range] {
                                // Lightweight row data only. Cloning the
                                // whole ModItem (attributes, nested XML)
                                // for every visible row on every frame
                                // was the scroll lag.
                                let (selected, label, hover, icon_id) = {
                                    let item = &self.source_items(self.item_source())[idx];
                                    // Identity compare, not deep
                                    // ModItem equality over every
                                    // attribute of every visible row.
                                    let selected = self.selected_item().is_some_and(|s| {
                                        s.entry.class == item.entry.class
                                            && s.id == item.id
                                            && s.path == item.path
                                    });
                                    let text = format!(
                                        "{} · {}",
                                        item.entry.class,
                                        item.display_label_ref()
                                    );
                                    let label = text;
                                    // STORM rows label by path; the
                                    // generated id stays secondary
                                    // on hover (identity surfaces
                                    // like copy-id keep it verbatim).
                                    let hover = if item.is_storm() {
                                        format!("{} · id {}", item.path, item.id)
                                    } else {
                                        label.clone()
                                    };
                                    (
                                        selected,
                                        label,
                                        hover,
                                        item.icon_id_ref().map(str::to_owned),
                                    )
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
                                    if list_selectable(ui, selected, &label, list_width - 28.0)
                                        .on_hover_text(hover)
                                        .clicked()
                                    {
                                        clicked = Some(idx);
                                    }
                                });
                            }
                        },
                    );
                    if let Some(idx) = clicked {
                        let item = self.source_items(self.item_source())[idx].clone();
                        self.select_item(item);
                    }
                }
            });
            ui.separator();
            detail_column_ui(ui, "items_detail_scroll", |ui| {
                self.item_detail(ui);
            });
        });
        self.note_list_visible("items_list", visible);
        if let Some(idx) = keyboard_idx {
            let item = self.source_items(self.item_source())[idx].clone();
            self.set_selected_item(Some(item));
        }
        if enter && let Some(item) = self.selected_item().cloned() {
            self.open_item_editor(item, self.item_source());
        }
        if load_clicked {
            match self.item_source() {
                Some(index) => {
                    if let Some(load) = self.mod_content_load(index) {
                        self.enqueue_load(load);
                    }
                }
                None => {
                    if self.game_dir_or_warn().is_some() {
                        self.enqueue_load(crate::app::QueuedLoad::GameData);
                    }
                }
            }
        }
    }

    pub(super) fn filter_key_matches(&self, key: &crate::app::FilterKey) -> bool {
        key.generation == self.items_generation
            && key.source == self.item_source()
            && key.search == self.browser.kinds[self.item_kind()].list.search
            && match (key.entry, self.item_type_filter()) {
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
            source: self.item_source(),
            entry: self.item_type_filter(),
            search: self.browser.kinds[self.item_kind()].list.search.clone(),
        };
        let source = self.source_items(self.item_source());
        let needle_owned = self.browser.kinds[self.item_kind()].list.search.clone();
        let needle = needle_owned.trim();
        let mut indices: Vec<usize> = source
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                self.item_type_filter()
                    .is_none_or(|entry| std::ptr::eq(entry, i.entry))
                    && (needle.is_empty()
                        || modforge_core::util::contains_ignore_case(&i.id, needle)
                        || modforge_core::util::contains_ignore_case(i.display_label_ref(), needle))
            })
            .map(|(idx, _)| idx)
            .collect();
        // STORM ids are generated hex: sorting by them is
        // arbitrary, so storm rows sort by their path label;
        // table rows keep id order.
        fn sort_key(item: &ModItem) -> &str {
            if item.is_storm() {
                item.display_label_ref()
            } else {
                item.id.as_str()
            }
        }
        indices.sort_by(|&a, &b| {
            sort_key(&source[a])
                .cmp(sort_key(&source[b]))
                .then_with(|| source[a].id.cmp(&source[b].id))
        });
        self.filter_cache = Some((key, indices.into()));
    }

    pub(super) fn relation_cache_fresh(&self) -> bool {
        self.relation_cache.as_ref().is_some_and(|cache| {
            cache.generation == self.items_generation && cache.source == self.item_source()
        })
    }

    /// Start building the relation index if stale. Small pools
    /// build inline (no placeholder flicker); base-game scale
    /// extracts rows in parallel here, then builds the index
    /// on a worker — the detail pane shows "(Loading)" for
    /// Related meanwhile and stale results are dropped.
    pub(super) fn ensure_relation_cache(&mut self) {
        if self.relation_cache_fresh() {
            return;
        }
        let key = (self.items_generation, self.item_source());
        if self.relation_pending == Some(key) {
            return;
        }
        let Some(forge) = &self.forge else { return };
        let mut pool: Vec<(Option<usize>, usize)> = Vec::new();
        let mut refs: Vec<&ModItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let sources: Vec<(Option<usize>, &Vec<ModItem>)> = match self.item_source() {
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
        if refs.len() < 4096 {
            let index = modforge_core::relations::RelationIndex::build_parallel(&refs);
            self.relation_cache = Some(RelationCache {
                generation: key.0,
                source: key.1,
                pool,
                index,
            });
            return;
        }
        // Parallel row extraction (owned), index build on worker.
        let threads = std::thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get)
            .min(refs.len());
        let chunk = refs.len().div_ceil(threads.max(1));
        let rows: Vec<(&'static str, String, Vec<String>)> = std::thread::scope(|scope| {
            #[allow(clippy::needless_collect, reason = "spawn all chunks before joining")]
            let handles: Vec<_> = refs
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|item| {
                                (
                                    item.entry.class,
                                    item.id.clone(),
                                    modforge_core::relations::referenced_ids_owned(item),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(modforge_core::util::join_worker)
                .collect()
        });
        self.relation_pending = Some(key);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let index = modforge_core::relations::RelationIndex::build_from_rows(rows);
            let _ = tx.send(JobMsg::RelationCacheLoaded(key.0, key.1, pool, index));
        });
    }

    pub(super) fn pool_item(&self, pos: usize) -> Option<ModItem> {
        self.pool_item_ref(pos).cloned()
    }

    /// Pool row with its source, for jumps: selection must
    /// carry the source or Edit/Delete target the wrong mod.
    pub(super) fn pool_item_with_source(&self, pos: usize) -> Option<(Option<usize>, ModItem)> {
        let source = self.relation_cache.as_ref()?.pool.get(pos)?.0;
        Some((source, self.pool_item(pos)?))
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

    /// Take the (direct or whole) bundle's pool positions out of
    /// its cache for the frame; the caller puts them back. Rows are
    /// cloned only when a copy/duplicate/jump action fires —
    /// deep-cloning up to 50 items on every selection, while
    /// Related sits collapsed, was pure click latency.
    pub(super) fn take_related_bundle(
        &mut self,
        item: &ModItem,
        scope: BundleScope,
    ) -> (
        crate::app::BundleKey,
        modforge_core::relations::BundlePositions,
    ) {
        let generation = self.items_generation;
        let source = self.item_source();
        let cache_slot = if scope == BundleScope::Direct {
            &mut self.direct_bundle_cache
        } else {
            &mut self.bundle_cache
        };
        if cache_slot.as_ref().is_some_and(|(key, _)| {
            key.generation == generation
                && key.source == source
                && key.class == item.entry.class
                && key.id == item.id
        }) && let Some(hit) = cache_slot.take()
        {
            return hit;
        }
        let key = crate::app::BundleKey {
            generation: self.items_generation,
            source: self.item_source(),
            class: item.entry.class,
            id: item.id.clone(),
        };
        self.ensure_relation_cache();
        let positions = match self.relation_cache.as_ref() {
            Some(cache) => match cache.index.position_of(item.entry.class, &item.id) {
                Some(start) if scope == BundleScope::Direct => cache.index.direct_positions(start),
                Some(start) => cache.index.bundle_positions(start),
                None => modforge_core::relations::BundlePositions::default(),
            },
            None => modforge_core::relations::BundlePositions::default(),
        };
        (key, positions)
    }

    pub(super) fn item_detail(&mut self, ui: &mut egui::Ui) {
        // Take the selection snapshot out for the frame (detail
        // actions need &mut self); restored below unless a jump
        // replaced it.
        let Some(item) = self.take_selected_item() else {
            ui.strong(self.t("ui_select_item"));
            muted_label(ui, self.t("ui_details_appear_here"));
            return;
        };
        // Related items (Perk <-> PerkBuff <-> Buff etc.), excluding the
        // item itself — it is already on screen, listing it again under
        // Related was a duplicate. The full bundle (with self) is still
        // what the copy-bundle actions operate on.
        // Pool positions only; rows clone on copy/duplicate/jump.
        // Empty positions = item not in pool = bundle of just itself.
        let (bundle_key, bundle) = self.take_related_bundle(&item, BundleScope::Whole);
        let (direct_key, direct_bundle) = self.take_related_bundle(&item, BundleScope::Direct);
        let bundle_len = bundle.positions.len().max(1);
        let direct_len = direct_bundle.positions.len().max(1);
        let bundle_truncated = bundle.truncated;
        // (scope, copy-to-mod target) or (scope, duplicate-here mod)
        let mut pending_bundle_modal: Option<(BundleScope, usize)> = None;
        let mut pending_duplicate: Option<(BundleScope, usize)> = None;
        // Pre-rendered detail rows, rebuilt only when the selection
        // or item data changes — not on every frame while scrolling.
        let detail_fresh = self.detail_cache.as_ref().is_some_and(|cache| {
            cache.key.generation == self.items_generation
                && cache.key.source == self.item_source()
                && cache.key.class == item.entry.class
                && cache.key.id == item.id
        });
        if !detail_fresh {
            let detail_key = crate::app::BundleKey {
                generation: self.items_generation,
                source: self.item_source(),
                class: item.entry.class,
                id: item.id.clone(),
            };
            self.detail_cache = Some(ItemDetailCache {
                key: detail_key,
                related: bundle
                    .positions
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
                            let shown = truncate_ellipsis(value.into(), 300, 300).into_owned();
                            let copy_xml = matches!(
                                &attr.value,
                                modforge_core::model::AttrValue::XmlNode(node)
                                    if node.descendant_count_capped(3) > 3
                            );
                            let link = match &attr.value {
                                modforge_core::model::AttrValue::Str(v)
                                | modforge_core::model::AttrValue::Uuid(v)
                                    if v != &item.id
                                        && !item.entry.id_keys().any(|k| k == attr.name) =>
                                {
                                    classify_attr_link(attr.name, v, link_ids.contains(v.as_str()))
                                }
                                _ => None,
                            };
                            (index, attr.name, shown, copy_xml, link)
                        })
                        .collect()
                },
                storm_xml: item.storm().map(modforge_core::storm::Storm::serialize),
                label: item.display_label(),
                console_command: item.console_command(),
                has_lang_keys: item.has_lang_keys(),
                has_icon: item.icon_id_ref().is_some(),
            });
        }
        let Some(detail) = self.detail_cache.take() else {
            // Cache was just built above; if it vanished anyway,
            // restore the selection and render nothing this frame.
            self.set_selected_item(Some(item));
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(detail.label.as_str())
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
        muted_small(ui, format!("{} {}", self.tr("ui_path"), item.path));
        if item.is_storm() {
            // Heading is the path; the generated id is
            // secondary, shown where identity matters.
            muted_small(ui, format!("ID: {}", item.id));
        }
        // Raw-edit guard in the typed section itself: while
        // unsaved raw edits exist for this row's containing
        // file, the fields below are the saved version (or
        // the row is gone from the raw edits entirely).
        let row_key = crate::app::RowRawKey::item(self.item_kind(), self.item_source(), &item);
        if let Some(warning) = self.row_raw_typed_warning(&row_key) {
            ui.label(egui::RichText::new(warning).color(WARNING).size(12.0));
        }
        let related = &detail.related;
        let mut jump_pos: Option<usize> = None;
        let mut jump_link: Option<AttrLink> = None;
        let mut show_in_files = false;
        // Actions + related + attributes flow in the detail
        // pane's own scroll (detail_column_ui); no nested
        // whole-detail scroll here.
        {
            ui.group(|ui| {
                section_label(ui, "Actions");
                ui.horizontal_wrapped(|ui| {
                    if ui.button(self.tr("ui_copy_id")).clicked() {
                        ui.ctx().copy_text(item.id.clone());
                        self.success_key("ui_copied_id", &[&item.id]);
                    }
                    if ui.button(self.tr("ui_copy_all_details")).clicked() {
                        ui.ctx().copy_text(item.details());
                        self.success_key("ui_copied_all_details", &[]);
                    }
                    if let Some(command) = &detail.console_command
                        && ui
                            .button(self.tr("ui_copy_console_command"))
                            .on_hover_text(command)
                            .clicked()
                    {
                        ui.ctx().copy_text(command.clone());
                        self.success_key("ui_copied_console_command", &[command]);
                    }
                    if ui.button(self.tr("ui_edit_item")).clicked() {
                        self.open_item_editor(item.clone(), self.item_source());
                    }
                    // Scoped raw: this one row with its
                    // wrapper context, no siblings (the
                    // whole-file Raw section below stays).
                    // STORM/file-handler rows are whole
                    // documents already — no scoped form.
                    if !item.is_storm()
                        && !item.entry.is_file_handler()
                        && ui.button(self.tr("ui_open_item_raw")).clicked()
                    {
                        let occurrence = crate::editors::single_raw_occurrence(
                            self.source_items(self.item_source()),
                            &item,
                        );
                        self.open_single_raw_item(item.clone(), self.item_source(), occurrence);
                    }
                    if ui
                        .button("Show in Files")
                        .on_hover_text("Open the containing file in the Files kind, same source")
                        .clicked()
                    {
                        show_in_files = true;
                    }
                    if ui.button(self.tr("ui_add_to_mod")).clicked() {
                        self.modal = Some(Modal::AddToMod {
                            item: item.clone(),
                            selected: 0,
                        });
                    }
                    // Only rows that actually reference
                    // localization keys (STORM documents don't).
                    if detail.has_lang_keys && ui.button(self.tr("ui_edit_lang")).clicked() {
                        self.open_lang_editor_item(&item);
                    }
                    if ui.button(self.tr("ui_starting_inventory_toggle")).clicked() {
                        self.toggle_starting_inventory(&item);
                    }
                    if self.item_source().is_some()
                        && detail.has_icon
                        && ui.button(self.tr("ui_replace_icon")).clicked()
                    {
                        self.replace_icon(&item);
                    }
                    if let Some(mod_index) = self.item_source()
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
            if self.relation_pending.is_some() && related.is_empty() {
                ui.add_space(8.0);
                section_label(ui, "Related");
                loading_placeholder(ui, 72.0);
            }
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
                        if bundle_truncated {
                            ui.label(
                                egui::RichText::new(format!(
                                    "⚠ Bundle capped at {} rows: more connected rows exist and are not copied with the whole bundle.",
                                    modforge_core::relations::BUNDLE_CAP
                                ))
                                .color(WARNING)
                                .size(12.0),
                            );
                        }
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
                                        Some((*scope, self.item_source().unwrap_or(0)));
                                }
                            }
                            if let Some(mod_index) = self.item_source() {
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
                    if matches!(link, Some(AttrLink::Unresolved)) {
                        // Known reference, target not in the
                        // loaded pool: muted, reason on hover,
                        // never a dead click.
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(shown).size(13.0).color(MUTED),
                            )
                            .selectable(true),
                        )
                        .on_hover_text(
                            "Referenced item not found in the loaded pool (load its source to resolve)",
                        );
                    } else if let Some(target) = link {
                        // The referenced value itself is the link.
                        let hover = match target {
                            AttrLink::Item(_) => "Open the referenced item",
                            AttrLink::Localization(_) => "Open in Browser Localization",
                            AttrLink::Texture(_) => "Open in Browser Textures",
                            AttrLink::File(_) => "Open in Browser Files",
                            AttrLink::Audio(_) => "Open in Browser Audio",
                            AttrLink::Script(_) => "Open in Browser Scripts",
                            AttrLink::Material(_) => "Open in Browser Materials",
                            AttrLink::Adb(_) => "Open in Browser ADB",
                            AttrLink::Unresolved => "",
                        };
                        if ui
                            .link(egui::RichText::new(shown).size(13.0).monospace())
                            .on_hover_text(hover)
                            .clicked()
                        {
                            jump_link = Some(target.clone());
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
        }
        // Raw section below the typed section, same detail
        // scroll.
        // Raw section: this row's containing file
        // opened at the row (highlighted), editable
        // under the shared dirty rules. The
        // list/search/selection stay put — no jump to
        // a Files list. Resolution runs on a worker
        // when expanded; collapsed loads nothing.
        if let Some((root, root_is_mod, stale_note)) = self.row_raw_root(self.item_source(), false)
        {
            let key = crate::app::RowRawKey::item(self.item_kind(), self.item_source(), &item);
            let typed_dirty = self.row_typed_dirty(&key);
            self.row_raw_section_ui(
                ui,
                RowRawRequest {
                    anchor: modforge_core::row_anchor::RowAnchor::for_item(&item),
                    containing: item.path.to_string(),
                    typed_dirty,
                    stale_note,
                    resolve: RowResolve::Item {
                        root,
                        root_is_mod,
                        item: &item,
                    },
                    key,
                },
            );
        } else {
            muted_small(
                ui,
                "Raw file unavailable: no game directory configured (Settings).",
            );
        }
        self.detail_cache = Some(detail);
        if let Some((scope, selected)) = pending_bundle_modal {
            let positions = if scope == BundleScope::Direct {
                &direct_bundle.positions
            } else {
                &bundle.positions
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
                &direct_bundle.positions
            } else {
                &bundle.positions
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
        // Restore this row first so history snapshots the
        // place the jump leaves from, then funnel the jump
        // through goto (relation / related row alike).
        if self.selected_item().is_none() {
            self.set_selected_item(Some(item));
        }
        if show_in_files {
            let inner = self
                .selected_item()
                .map(|item| item.path.inner().to_owned())
                .unwrap_or_default();
            let source = super::PageSource::from_mod_index(self.item_source());
            self.show_in_files(&inner, source);
        } else if let Some(link) = jump_link {
            self.goto_relation(&link);
        } else if let Some(pos) = jump_pos
            && let Some((source, target)) = self.pool_item_with_source(pos)
        {
            self.goto(
                BrowserKind::Items,
                crate::app::GotoIdentity::ItemRow {
                    class: target.entry.class.to_owned(),
                    id: target.id.clone(),
                    path: Some(target.path.to_string()),
                },
                super::PageSource::from_mod_index(source),
                crate::app::LoadPolicy::Never,
            );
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
        if !self.preview_icons() {
            return None;
        }
        // same icon id in different mods can be different art;
        // nested maps so a hit needs no key allocation
        if let Some(cached) = self
            .icon_cache
            .get(&self.item_source())
            .and_then(|by_id| by_id.get(icon_id))
        {
            // hits and misses alike: a missing icon must not rescan
            // every icon in the game on every frame
            return cached.clone();
        }
        let key = (self.item_source(), icon_id.to_owned());
        let texture = (|| {
            let forge = self.forge.as_ref()?;
            let mod_data = match self.item_source() {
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
        let Some(mod_index) = self.item_source() else {
            return;
        };
        let Some(mod_id) = self
            .forge
            .as_ref()
            .and_then(|f| f.mods.get(mod_index))
            .map(|m| m.id.clone())
        else {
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
                mod_id,
                icon_id,
                result,
            });
        });
    }

    pub(super) fn toggle_starting_inventory(&mut self, item: &ModItem) {
        let Some(mod_index) = self.item_source() else {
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
        match starting_inventory_write(&folder, &names) {
            Ok(()) => self.success(message),
            Err(e) => self.error(format!("Starting inventory not saved: {e}")),
        }
    }
}

#[cfg(test)]
mod classify_tests;
