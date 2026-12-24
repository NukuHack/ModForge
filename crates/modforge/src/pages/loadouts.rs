//! loadouts page.

use super::{
    card, combo_value, invalid_mod_ids, list_column_ui, list_selectable, mods_dir, muted_label,
    page_header, primary_button, section_label, vscroll, write_mod_order, App, LoadoutSlot,
    ModData,
};

impl App {
    // ── Loadouts ──────────────────────────────────────────────────────────

    /// One loadout column (available/active): heading + selectable
    /// rows; returns the double-clicked mod id, if any.
    pub(super) fn loadout_list(
        ui: &mut egui::Ui,
        title: String,
        width: f32,
        height: f32,
        id_salt: &'static str,
        rows: &[(&str, &str)],
        selected: &mut Option<String>,
    ) -> Option<String> {
        let mut double_clicked = None;
        list_column_ui(ui, width, |ui| {
            section_label(ui, title);
            vscroll(id_salt, height).show(ui, |ui| {
                for (id, name) in rows {
                    let is_selected = selected.as_deref() == Some(*id);
                    let resp =
                        list_selectable(ui, is_selected, &format!("{name} ({id})"), width - 16.0);
                    if resp.clicked() {
                        *selected = Some((*id).to_owned());
                    }
                    if resp.double_clicked() {
                        double_clicked = Some((*id).to_owned());
                    }
                }
            });
        });
        double_clicked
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
            if ui.button(self.t("ui_loadout_save")).clicked() {
                let path = self.forge().config_dir.join("loadouts.properties");
                match self.loadouts.save(&path) {
                    Ok(()) => {
                        self.success_key("ui_loadout_saved", &[]);
                    }
                    Err(e) => {
                        self.error_key("ui_loadout_save_failed", &[&e.to_string()]);
                    }
                }
            }
            if primary_button(ui, &self.t("ui_loadout_apply")).clicked() {
                self.apply_loadout();
            }
            if ui.button(self.t("ui_loadout_clear")).clicked() {
                let slot = self.loadout_slot;
                self.loadouts.clear(slot);
            }
        });
        ui.add_space(10.0);
        let slot = self.loadout_slot;
        let active: Vec<String> = self.loadouts.get(slot).to_vec();
        // Field borrow (not forge()) so the closure below can still
        // mutably borrow the loadout selection fields.
        let forge_mods: &[ModData] = match &self.forge {
            Some(forge) => &forge.mods,
            None => &[],
        };
        let available: Vec<(&str, &str)> = forge_mods
            .iter()
            .filter(|m| !active.contains(&m.id))
            .map(|m| (m.id.as_str(), m.name.as_str()))
            .collect();
        let active_rows: Vec<(&str, &str)> = active
            .iter()
            .map(|id| {
                let name = forge_mods
                    .iter()
                    .find(|m| &m.id == id)
                    .map_or(id.as_str(), |m| m.name.as_str());
                (id.as_str(), name)
            })
            .collect();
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
        ui.horizontal_top(|ui| {
            if let Some(id) = Self::loadout_list(
                ui,
                avail_title,
                list_width,
                list_height,
                "loadout_avail",
                &available,
                &mut self.loadout_available_sel,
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
            ) {
                remove_id = Some(id);
            }
        });
        if let Some(id) = add_id {
            self.loadouts.add(slot, &id);
        }
        if let Some(id) = remove_id {
            self.loadouts.remove(slot, &id);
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
        // empty loadout applies as "delete mod_order.txt" (alphabetical)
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
            Ok(_) => {
                self.success_key("ui_loadout_applied", &[slot.name()]);
            }
            Err(e) => {
                self.error_key("ui_loadout_apply_failed", &[&e.to_string()]);
            }
        }
    }
}
