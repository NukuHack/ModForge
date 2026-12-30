//! loadouts page.

use super::{
    card, combo_value, invalid_mod_ids, list_column_ui, list_selectable, mods_dir, muted_label,
    page_header, primary_button, section_label, stepped_pos, vscroll, write_mod_order, App,
    LoadoutSlot, Loadouts, ModData,
};

/// Keyboard actions on the loadouts page (Ctrl+S is the
/// global save shortcut, routed via `save_current_page`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadoutKey {
    /// Right arrow: add highlighted available mod.
    Add,
    /// Left arrow: remove highlighted active mod.
    Remove,
    Up,
    Down,
    ShiftUp,
    ShiftDown,
}

/// What a key press asks the page to do to the loadout
/// itself; selection/focus changes are applied in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LoadoutKeyOp {
    None,
    Add(String),
    Remove(String),
    Move(String, isize),
}

/// Selection + focused-list state the keys act on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LoadoutSelection {
    pub available_sel: Option<String>,
    pub active_sel: Option<String>,
    /// false = available (left), true = active (right).
    pub focus_active: bool,
}

/// Neighbour to highlight after the row at `pos` leaves a
/// list of `len` rows: the next row, else the previous.
fn neighbour(ids: &[&str], pos: usize) -> Option<String> {
    ids.get(pos + 1)
        .or_else(|| pos.checked_sub(1).and_then(|p| ids.get(p)))
        .map(|id| (*id).to_owned())
}

/// Pure key transition: given both lists' ids (available
/// already excludes active, so add can never duplicate)
/// and the selection state, apply `key` to the selection
/// and return the loadout mutation to perform. Add/remove
/// focus the destination list with the moved mod
/// highlighted; the source list highlights its neighbour.
/// Up/Down clamp at the ends; Shift+Up/Down reorders in
/// the active list and acts as plain select in the
/// available list (single-select model). Everything
/// no-ops cleanly on empty lists / no highlight / wrong
/// list for add/remove.
pub(super) fn loadout_key_transition(
    available: &[&str],
    active: &[&str],
    sel: &mut LoadoutSelection,
    key: LoadoutKey,
) -> LoadoutKeyOp {
    match key {
        LoadoutKey::Add => {
            if sel.focus_active {
                return LoadoutKeyOp::None;
            }
            let Some(id) = sel.available_sel.clone() else {
                return LoadoutKeyOp::None;
            };
            let Some(pos) = available.iter().position(|x| *x == id) else {
                return LoadoutKeyOp::None;
            };
            sel.available_sel = neighbour(available, pos);
            sel.active_sel = Some(id.clone());
            sel.focus_active = true;
            LoadoutKeyOp::Add(id)
        }
        LoadoutKey::Remove => {
            if !sel.focus_active {
                return LoadoutKeyOp::None;
            }
            let Some(id) = sel.active_sel.clone() else {
                return LoadoutKeyOp::None;
            };
            let Some(pos) = active.iter().position(|x| *x == id) else {
                return LoadoutKeyOp::None;
            };
            sel.active_sel = neighbour(active, pos);
            sel.available_sel = Some(id.clone());
            sel.focus_active = false;
            LoadoutKeyOp::Remove(id)
        }
        LoadoutKey::Up | LoadoutKey::Down | LoadoutKey::ShiftUp | LoadoutKey::ShiftDown => {
            let down = matches!(key, LoadoutKey::Down | LoadoutKey::ShiftDown);
            let shift = matches!(key, LoadoutKey::ShiftUp | LoadoutKey::ShiftDown);
            if shift && sel.focus_active {
                // Move the highlighted mod in loadout order;
                // highlight follows it (selection unchanged).
                let Some(id) = sel.active_sel.clone() else {
                    return LoadoutKeyOp::None;
                };
                let Some(pos) = active.iter().position(|x| *x == id) else {
                    return LoadoutKeyOp::None;
                };
                let at_end = if down {
                    pos + 1 >= active.len()
                } else {
                    pos == 0
                };
                if at_end {
                    return LoadoutKeyOp::None;
                }
                return LoadoutKeyOp::Move(id, if down { 1 } else { -1 });
            }
            // Plain Up/Down, and Shift+Up/Down on the left,
            // move the highlight in the focused list.
            let (ids, slot) = if sel.focus_active {
                (active, &mut sel.active_sel)
            } else {
                (available, &mut sel.available_sel)
            };
            let pos = slot
                .as_deref()
                .and_then(|id| ids.iter().position(|x| *x == id));
            if let Some(next) = stepped_pos(pos, ids.len(), down) {
                *slot = Some(ids[next].to_owned());
            }
            LoadoutKeyOp::None
        }
    }
}

type LoadoutRows<'a> = (Vec<(&'a str, &'a str)>, Vec<(&'a str, &'a str)>);

/// (available, active) display rows: available excludes
/// active ids, active keeps loadout order.
fn loadout_rows<'a>(forge_mods: &'a [ModData], active: &'a [String]) -> LoadoutRows<'a> {
    let available = forge_mods
        .iter()
        .filter(|m| !active.contains(&m.id))
        .map(|m| (m.id.as_str(), m.name.as_str()))
        .collect();
    let active_rows = active
        .iter()
        .map(|id| {
            let name = forge_mods
                .iter()
                .find(|m| &m.id == id)
                .map_or(id.as_str(), |m| m.name.as_str());
            (id.as_str(), name)
        })
        .collect();
    (available, active_rows)
}

/// Loadout dirty, derived: slots differ from the saved
/// snapshot, or a slot's active list differs from its
/// pre-change baseline (changed since last applied/loaded
/// but not yet written to `mod_order.txt`). Reverting to
/// the saved/baseline state clears it; Save clears only
/// the first half, Apply only the second.
pub(super) fn loadouts_dirty(
    current: &Loadouts,
    saved: &Loadouts,
    baselines: &[(LoadoutSlot, Vec<String>)],
) -> bool {
    current != saved
        || baselines
            .iter()
            .any(|(slot, list)| current.get(*slot) != list.as_slice())
}

impl App {
    // ── Loadouts ──────────────────────────────────────────────────────────

    pub fn loadouts_dirty(&self) -> bool {
        loadouts_dirty(
            &self.loadouts,
            &self.loadouts_saved,
            &self.loadout_order_baselines,
        )
    }

    /// Capture a slot's active list before its first change
    /// since load/apply, so the change stays dirty until
    /// Apply writes it (or it is reverted exactly).
    pub(super) fn note_loadout_order_change(&mut self, slot: LoadoutSlot) {
        if !self.loadout_order_baselines.iter().any(|(s, _)| *s == slot) {
            let list = self.loadouts.get(slot).to_vec();
            self.loadout_order_baselines.push((slot, list));
        }
    }

    /// One loadout column (available/active): heading + selectable
    /// rows; returns the double-clicked mod id, if any.
    #[allow(
        clippy::too_many_arguments,
        reason = "one list column's render inputs; bundling hides the borrow split"
    )]
    pub(super) fn loadout_list(
        ui: &mut egui::Ui,
        title: String,
        width: f32,
        height: f32,
        id_salt: &'static str,
        rows: &[(&str, &str)],
        selected: &mut Option<String>,
        focus_active: &mut bool,
        is_active_list: bool,
        scroll_to_selected: bool,
    ) -> Option<String> {
        let mut double_clicked = None;
        list_column_ui(ui, width, |ui| {
            section_label(ui, title);
            vscroll(id_salt, height).show(ui, |ui| {
                for (id, name) in rows {
                    let is_selected = selected.as_deref() == Some(*id);
                    let resp =
                        list_selectable(ui, is_selected, &format!("{name} ({id})"), width - 16.0);
                    if is_selected && scroll_to_selected {
                        resp.scroll_to_me(Some(egui::Align::Center));
                    }
                    if resp.clicked() {
                        *selected = Some((*id).to_owned());
                        *focus_active = is_active_list;
                    }
                    if resp.double_clicked() {
                        double_clicked = Some((*id).to_owned());
                    }
                }
            });
        });
        double_clicked
    }

    /// Save all loadout slots (Save button and Ctrl+S).
    pub(crate) fn save_loadouts(&mut self) {
        let path = self.forge().config_dir.join("loadouts.properties");
        match self.loadouts.save(&path) {
            Ok(()) => {
                self.loadouts_saved = self.loadouts.clone();
                self.success_key("ui_loadout_saved", &[]);
            }
            Err(e) => {
                self.error_key("ui_loadout_save_failed", &[&e.to_string()]);
            }
        }
    }

    /// Arrow keys for the loadouts page. Guarded like the
    /// Browser list keyboard: no modal, and focus nowhere
    /// (a focused combo/button keeps its arrow meaning;
    /// the page has no text field to type in). Alt/Ctrl/
    /// Cmd combos are left alone (Alt+Left/Right is
    /// history navigation).
    pub(super) fn loadout_key(&self, ui: &egui::Ui) -> Option<LoadoutKey> {
        if self.modal.is_some() || ui.ctx().memory(egui::Memory::focused).is_some() {
            return None;
        }
        ui.ctx().input_mut(|i| {
            if i.modifiers.alt || i.modifiers.command || i.modifiers.ctrl {
                return None;
            }
            if i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowDown) {
                Some(LoadoutKey::ShiftDown)
            } else if i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowUp) {
                Some(LoadoutKey::ShiftUp)
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                Some(LoadoutKey::Down)
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                Some(LoadoutKey::Up)
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                Some(LoadoutKey::Add)
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                Some(LoadoutKey::Remove)
            } else {
                None
            }
        })
    }

    pub(super) fn loadouts_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            &self.t("ui_loadouts"),
            "Save and switch sets of enabled mods.",
        );
        ui.horizontal(|ui| {
            combo_value(
                ui,
                "loadout_slot",
                &self.t("ui_loadouts"),
                self.loadout_slot.name(),
                &mut self.loadout_slot,
                LoadoutSlot::ALL.map(|slot| (slot, slot.name())),
            );
            if ui
                .button(self.t("ui_loadout_save"))
                .on_hover_text("Ctrl+S")
                .clicked()
            {
                self.save_loadouts();
            }
            if primary_button(ui, &self.t("ui_loadout_apply")).clicked() {
                self.apply_loadout();
            }
            if ui.button(self.t("ui_loadout_clear")).clicked() {
                let slot = self.loadout_slot;
                self.note_loadout_order_change(slot);
                self.loadouts.clear(slot);
            }
        });
        muted_label(
            ui,
            "Keys: ↑/↓ select · → add · ← remove · Shift+↑/↓ move in loadout (left list: select) · Ctrl+S save",
        );
        // Enabled count + soft cap warning: the active
        // list is the enabled set Apply writes. Evidence
        // for a cap is weak (core enabled_mod_warning
        // names it); nothing blocks at any count, and
        // select-for-merge is the way down.
        let enabled = self.loadouts.get(self.loadout_slot).len();
        let mut select_for_merge = false;
        ui.horizontal(|ui| {
            muted_label(
                ui,
                self.tf("ui_loadout_enabled_count", &[&enabled.to_string()]),
            );
            if ui
                .add_enabled(
                    enabled > 0,
                    egui::Button::new(self.t("ui_loadout_select_merge")),
                )
                .clicked()
            {
                select_for_merge = true;
            }
        });
        if let Some(warning) = modforge_core::mods::enabled_mod_warning(enabled) {
            ui.label(
                egui::RichText::new(format!("⚠ {warning}"))
                    .color(super::WARNING)
                    .size(12.0),
            );
        }
        if select_for_merge {
            let ids = self.loadouts.get(self.loadout_slot).to_vec();
            self.merge.folder_mode = false;
            self.merge.mod_sel = ids;
            self.navigate(super::Page::Merge);
            return;
        }
        ui.add_space(10.0);
        let slot = self.loadout_slot;
        let mut active: Vec<String> = self.loadouts.get(slot).to_vec();
        // Field borrow (not forge()) so the closure below can still
        // mutably borrow the loadout selection fields.
        let forge_mods: &[ModData] = match &self.forge {
            Some(forge) => &forge.mods,
            None => &[],
        };
        let (mut available, mut active_rows) = loadout_rows(forge_mods, &active);
        // Keyboard: arrows act on the focused list (see
        // loadout_key_transition); scroll the highlight
        // into view in that list this frame.
        let mut scroll_focused = false;
        if let Some(key) = self.loadout_key(ui) {
            let avail_ids: Vec<&str> = available.iter().map(|(id, _)| *id).collect();
            let active_ids: Vec<&str> = active_rows.iter().map(|(id, _)| *id).collect();
            let mut sel = LoadoutSelection {
                available_sel: self.loadout_available_sel.clone(),
                active_sel: self.loadout_active_sel.clone(),
                focus_active: self.loadout_focus_active,
            };
            let op = loadout_key_transition(&avail_ids, &active_ids, &mut sel, key);
            self.loadout_available_sel = sel.available_sel;
            self.loadout_active_sel = sel.active_sel;
            self.loadout_focus_active = sel.focus_active;
            scroll_focused = true;
            if op != LoadoutKeyOp::None
                && !self.loadout_order_baselines.iter().any(|(s, _)| *s == slot)
            {
                // Inline note_loadout_order_change: forge_mods
                // immutably borrows self.forge here, so touch
                // only the disjoint baseline/loadouts fields.
                let list = self.loadouts.get(slot).to_vec();
                self.loadout_order_baselines.push((slot, list));
            }
            match op {
                LoadoutKeyOp::None => {}
                LoadoutKeyOp::Add(id) => {
                    self.loadouts.add(slot, &id);
                }
                LoadoutKeyOp::Remove(id) => {
                    self.loadouts.remove(slot, &id);
                }
                LoadoutKeyOp::Move(id, delta) => {
                    self.loadouts.move_by(slot, &id, delta);
                }
            }
            active = self.loadouts.get(slot).to_vec();
            (available, active_rows) = loadout_rows(forge_mods, &active);
        }
        let lang = self.ui_language();
        let (avail_title, active_title) = (
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_loadout_available").into_owned(),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_loadout_active").into_owned(),
        );
        let button_labels = [
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_loadout_add"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_loadout_remove"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_loadout_up"),
            crate::app::tr_of(self.ui.as_ref(), lang, "ui_loadout_down"),
        ];
        let list_width = (self.page_width * 0.34).clamp(300.0, 560.0);
        let list_height = self.page_list_height(260.0);
        // Actions applied after the closure: rows borrow the mod
        // list, so the closure itself must not mutate `self`.
        let mut add_id: Option<String> = None;
        let mut remove_id: Option<String> = None;
        let mut move_delta = 0isize;
        let scroll_avail = scroll_focused && !self.loadout_focus_active;
        let scroll_active = scroll_focused && self.loadout_focus_active;
        ui.horizontal_top(|ui| {
            if let Some(id) = Self::loadout_list(
                ui,
                avail_title,
                list_width,
                list_height,
                "loadout_avail",
                &available,
                &mut self.loadout_available_sel,
                &mut self.loadout_focus_active,
                false,
                scroll_avail,
            ) {
                add_id = Some(id);
            }
            ui.vertical(|ui| {
                ui.add_space(40.0);
                if ui.button(button_labels[0].as_ref()).clicked() {
                    add_id.clone_from(&self.loadout_available_sel);
                }
                if ui.button(button_labels[1].as_ref()).clicked() {
                    remove_id.clone_from(&self.loadout_active_sel);
                }
                if ui.button(button_labels[2].as_ref()).clicked() {
                    move_delta = -1;
                }
                if ui.button(button_labels[3].as_ref()).clicked() {
                    move_delta = 1;
                }
            });
            if let Some(id) = Self::loadout_list(
                ui,
                active_title,
                list_width,
                list_height,
                "loadout_active",
                &active_rows,
                &mut self.loadout_active_sel,
                &mut self.loadout_focus_active,
                true,
                scroll_active,
            ) {
                remove_id = Some(id);
            }
        });
        // Same focus/highlight landing as Right/Left arrow.
        if add_id.is_some() || remove_id.is_some() || move_delta != 0 {
            self.note_loadout_order_change(slot);
        }
        if let Some(id) = add_id
            && self.loadouts.add(slot, &id)
        {
            self.loadout_active_sel = Some(id);
            self.loadout_focus_active = true;
        }
        if let Some(id) = remove_id
            && self.loadouts.remove(slot, &id)
        {
            self.loadout_available_sel = Some(id);
            self.loadout_focus_active = false;
        }
        if move_delta != 0
            && let Some(id) = &self.loadout_active_sel
        {
            self.loadouts.move_by(slot, id, move_delta);
        }
        ui.add_space(10.0);
        self.ensure_loadout_buff_sums(&active);
        let buffs_title = self.t("ui_loadout_buffs");
        // Plain borrow of the cache: the card closure only reads it.
        let sums: &[modforge_core::mods::BuffParamSum] = self
            .loadout_sums_cache
            .as_ref()
            .map_or(&[], |(_, _, sums)| sums.as_slice());
        // Metadata-only active mods contribute nothing yet:
        // say so instead of silently summing as zero. The
        // cache key bumps when a mod full-loads, so the
        // sums catch up on their own.
        let unloaded = active
            .iter()
            .filter(|id| {
                self.forge()
                    .mods
                    .iter()
                    .find(|m| &m.id == *id)
                    .is_some_and(ModData::is_metadata)
            })
            .count();
        card(ui, &buffs_title, |ui| {
            if unloaded > 0 {
                muted_label(
                    ui,
                    format!(
                        "{unloaded} active mod(s) not loaded yet — sums cover loaded mods only (open a mod or merge-analyze to load it)"
                    ),
                );
            }
            if sums.is_empty() {
                muted_label(ui, "—");
            }
            for sum in sums {
                ui.label(
                    egui::RichText::new(format!(
                        "{}{}{}",
                        sum.key,
                        sum.operation.as_char(),
                        modforge_core::util::format_double(sum.value)
                    ))
                    .monospace(),
                );
            }
        });
    }

    pub(super) fn ensure_loadout_buff_sums(&mut self, active: &[String]) {
        if let Some((generation, ids, _)) = &self.loadout_sums_cache
            && *generation == self.items_generation
            && ids.as_slice() == active
        {
            return;
        }
        let sums = self.compute_loadout_buff_sums(active);
        self.loadout_sums_cache = Some((self.items_generation, active.to_vec(), sums));
    }

    pub(super) fn compute_loadout_buff_sums(
        &self,
        active: &[String],
    ) -> Vec<modforge_core::mods::BuffParamSum> {
        let forge = self.forge();
        let mut params = Vec::new();
        for id in active {
            if let Some(m) = forge.mods.iter().find(|m| &m.id == id) {
                for item in &m.items {
                    for attr in item.attributes() {
                        if let modforge_core::model::AttrValue::BuffParams(list) = &attr.value {
                            for p in list {
                                if let modforge_core::model::BuffParam::Op { key, op, value } = p {
                                    params.push((key.clone(), *op, *value));
                                }
                            }
                        }
                    }
                }
            }
        }
        modforge_core::mods::aggregate_buff_params(params)
    }

    pub(super) fn apply_loadout(&mut self) {
        let Some(game_dir) = self.game_dir_or_warn() else {
            return;
        };
        let slot = self.loadout_slot;
        let ids: Vec<String> = self.loadouts.get(slot).to_vec();
        // Apply writes exactly this list: mod_order.txt is a
        // whitelist, so anything not in the loadout is removed
        // (named in a warning) and an empty loadout enables none.
        let invalid = invalid_mod_ids(ids.iter().map(String::as_str));
        if !invalid.is_empty() {
            self.error_key("ui_loadout_invalid_ids", &[&invalid.join(", ")]);
            return;
        }
        // roadmap: conflict-check the active loadout when writing mod_order.txt
        {
            let only: std::collections::BTreeSet<String> = ids.iter().cloned().collect();
            let roots = vec![(mods_dir(&game_dir), modforge_core::conflicts::Source::Local)];
            let scan = modforge_core::conflicts::scan_only(&roots, &only, None);
            if !scan.conflicts.is_empty() {
                let n = scan.conflicts.len();
                self.warn_key("ui_loadout_conflicts", &[&n.to_string()]);
            }
        }
        match write_mod_order(&mods_dir(&game_dir), &ids) {
            Ok(write) => {
                if !write.removed.is_empty() {
                    self.warn_key("ui_loadout_removed_entries", &[&write.removed.join(", ")]);
                }
                // Written to the game: this slot's order is
                // no longer an unapplied change. Unsaved
                // slot edits (vs loadouts.properties) stay
                // dirty until Save.
                self.loadout_order_baselines.retain(|(s, _)| *s != slot);
                self.success_key("ui_loadout_applied", &[slot.name()]);
            }
            Err(e) => {
                self.error_key("ui_loadout_apply_failed", &[&e.to_string()]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        loadout_key_transition, loadouts_dirty, LoadoutKey, LoadoutKeyOp, LoadoutSelection,
        LoadoutSlot, Loadouts,
    };

    #[test]
    fn loadout_dirty_until_saved_and_applied() {
        let slot = LoadoutSlot::Save1;
        let mut saved = Loadouts::new();
        saved.add(slot, "a");
        saved.add(slot, "b");
        let mut current = saved.clone();
        assert!(!loadouts_dirty(&current, &saved, &[]), "clean at load");
        // Reorder: baseline is the pre-change list.
        let baselines = vec![(slot, current.get(slot).to_vec())];
        current.move_by(slot, "b", -1);
        assert!(loadouts_dirty(&current, &saved, &baselines));
        // Save clears the unsaved half, not the unapplied half.
        saved = current.clone();
        assert!(
            loadouts_dirty(&current, &saved, &baselines),
            "saved but not written to mod_order.txt"
        );
        // Apply drops the baseline: clean.
        assert!(!loadouts_dirty(&current, &saved, &[]));
        // Apply without Save: still dirty vs saved snapshot.
        let mut applied_only = saved.clone();
        applied_only.add(slot, "c");
        assert!(loadouts_dirty(&applied_only, &saved, &[]));
        // Exact revert clears both halves.
        let mut reverted = saved.clone();
        let baselines = vec![(slot, reverted.get(slot).to_vec())];
        reverted.remove(slot, "a");
        assert!(loadouts_dirty(&reverted, &saved, &baselines));
        reverted.remove(slot, "b");
        reverted.add(slot, "b");
        reverted.add(slot, "a");
        assert!(!loadouts_dirty(&reverted, &saved, &baselines));
        // Another slot's baseline does not leak.
        let other = vec![(LoadoutSlot::Save2, vec!["x".to_owned()])];
        assert!(loadouts_dirty(&saved, &saved, &other));
    }

    fn sel(avail: Option<&str>, active: Option<&str>, focus_active: bool) -> LoadoutSelection {
        LoadoutSelection {
            available_sel: avail.map(str::to_owned),
            active_sel: active.map(str::to_owned),
            focus_active,
        }
    }

    #[test]
    fn right_adds_and_focuses_active_left_removes_back() {
        let avail = ["a", "b", "c"];
        let active = ["x"];
        let mut s = sel(Some("b"), None, false);
        let op = loadout_key_transition(&avail, &active, &mut s, LoadoutKey::Add);
        assert_eq!(op, LoadoutKeyOp::Add("b".into()));
        // Moved mod highlighted on the right, neighbour on the left.
        assert_eq!(s, sel(Some("c"), Some("b"), true));
        // Right again in the active list is a no-op (no duplicates).
        let op = loadout_key_transition(&["a", "c"], &["x", "b"], &mut s, LoadoutKey::Add);
        assert_eq!(op, LoadoutKeyOp::None);
        let op = loadout_key_transition(&["a", "c"], &["x", "b"], &mut s, LoadoutKey::Remove);
        assert_eq!(op, LoadoutKeyOp::Remove("b".into()));
        assert_eq!(s, sel(Some("b"), Some("x"), false));
        // Left in the available list is a no-op.
        let op = loadout_key_transition(&avail, &active, &mut s, LoadoutKey::Remove);
        assert_eq!(op, LoadoutKeyOp::None);
    }

    #[test]
    fn add_last_available_highlights_previous_neighbour() {
        let mut s = sel(Some("c"), None, false);
        let op = loadout_key_transition(&["a", "b", "c"], &[], &mut s, LoadoutKey::Add);
        assert_eq!(op, LoadoutKeyOp::Add("c".into()));
        assert_eq!(s, sel(Some("b"), Some("c"), true));
    }

    #[test]
    fn up_down_clamp_and_start_from_ends() {
        let avail = ["a", "b", "c"];
        let mut s = sel(None, None, false);
        loadout_key_transition(&avail, &[], &mut s, LoadoutKey::Down);
        assert_eq!(s.available_sel.as_deref(), Some("a"));
        loadout_key_transition(&avail, &[], &mut s, LoadoutKey::Up);
        assert_eq!(s.available_sel.as_deref(), Some("a"));
        let mut s = sel(None, None, false);
        loadout_key_transition(&avail, &[], &mut s, LoadoutKey::Up);
        assert_eq!(s.available_sel.as_deref(), Some("c"));
        loadout_key_transition(&avail, &[], &mut s, LoadoutKey::Down);
        assert_eq!(s.available_sel.as_deref(), Some("c"));
        // Focused active list moves its own highlight only.
        let mut s = sel(Some("a"), Some("x"), true);
        loadout_key_transition(&avail, &["x", "y"], &mut s, LoadoutKey::Down);
        assert_eq!(s, sel(Some("a"), Some("y"), true));
    }

    #[test]
    fn shift_moves_in_active_selects_in_available() {
        let active = ["x", "y", "z"];
        let mut s = sel(None, Some("y"), true);
        let op = loadout_key_transition(&[], &active, &mut s, LoadoutKey::ShiftDown);
        assert_eq!(op, LoadoutKeyOp::Move("y".into(), 1));
        assert_eq!(s.active_sel.as_deref(), Some("y"));
        let op = loadout_key_transition(&[], &["x", "z", "y"], &mut s, LoadoutKey::ShiftDown);
        assert_eq!(op, LoadoutKeyOp::None, "already last");
        let mut s = sel(None, Some("x"), true);
        let op = loadout_key_transition(&[], &active, &mut s, LoadoutKey::ShiftUp);
        assert_eq!(op, LoadoutKeyOp::None, "already first");
        // Left list: shift acts as select, no reorder op.
        let mut s = sel(Some("a"), None, false);
        let op = loadout_key_transition(&["a", "b"], &active, &mut s, LoadoutKey::ShiftDown);
        assert_eq!(op, LoadoutKeyOp::None);
        assert_eq!(s.available_sel.as_deref(), Some("b"));
    }

    #[test]
    fn empty_and_unhighlighted_are_noops() {
        for key in [
            LoadoutKey::Add,
            LoadoutKey::Remove,
            LoadoutKey::Up,
            LoadoutKey::Down,
            LoadoutKey::ShiftUp,
            LoadoutKey::ShiftDown,
        ] {
            let mut s = sel(None, None, false);
            assert_eq!(
                loadout_key_transition(&[], &[], &mut s, key),
                LoadoutKeyOp::None
            );
            let mut s = sel(None, None, true);
            assert_eq!(
                loadout_key_transition(&[], &[], &mut s, key),
                LoadoutKeyOp::None
            );
            // Highlight not in the list (stale) also no-ops for
            // add/remove/move.
            let mut s = sel(Some("gone"), Some("gone"), key == LoadoutKey::Remove);
            let op = loadout_key_transition(&["a"], &["x"], &mut s, key);
            assert_eq!(op, LoadoutKeyOp::None);
        }
    }
}
